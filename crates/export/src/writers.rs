//! Запись таблиц экспорта в CSV и XLSX.
//!
//! Общие правила ([AGENTS.md](../../../AGENTS.md) §11):
//! - существующий файл не перезаписывается;
//! - запись идёт через временный файл в целевом каталоге и завершается
//!   атомарной связью; при ошибке частичный файл удаляется;
//! - успех объявляется только после полного закрытия файла.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use rust_xlsxwriter::{Format, Workbook};

use crate::tables::{Cell, Table};

/// Формат файла экспорта.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExportFormat {
    Csv,
    Xlsx,
}

impl ExportFormat {
    pub const fn extension(self) -> &'static str {
        match self {
            Self::Csv => "csv",
            Self::Xlsx => "xlsx",
        }
    }

    pub const fn filter_label(self) -> &'static str {
        match self {
            Self::Csv => "Значения, разделённые запятой/точкой с запятой (CSV)",
            Self::Xlsx => "Книга Excel (XLSX)",
        }
    }
}

/// Ошибки экспорта; каждый вариант не оставляет частичный файл.
#[derive(Debug, thiserror::Error)]
pub enum ExportError {
    #[error("каталог назначения недоступен: {0}")]
    DestinationDirectory(String),
    #[error("файл уже существует: {0}")]
    DestinationExists(PathBuf),
    #[error("ошибка чтения каталога: {0}")]
    DirectoryRead(io::Error),
    #[error("ошибка файловой системы: {0}")]
    Io(io::Error),
    #[error("ошибка записи CSV: {0}")]
    Csv(#[from] csv::Error),
    #[error("ошибка записи XLSX: {0}")]
    Xlsx(#[from] rust_xlsxwriter::XlsxError),
    #[error("для CSV требуется ровно одна таблица, получено: {0}")]
    CsvSingleTable(usize),
    #[error("в экспорте нет ни одной таблицы")]
    EmptyExport,
    #[error("таблица «{table}», строка {row}: ожидалось {expected} полей, получено {actual}")]
    TableRowWidth {
        table: String,
        row: usize,
        expected: usize,
        actual: usize,
    },
}

const CSV_BOM: [u8; 3] = [0xEF, 0xBB, 0xBF];

/// Записывает `tables` в `path` указанном формате.
///
/// Для CSV допустима ровно одна таблица (CSV — один «лист»); для XLSX
/// каждая таблица становится отдельным листом. Существующий файл
/// не перезаписывается: возвращается [`ExportError::DestinationExists`].
pub fn write(path: &Path, format: ExportFormat, tables: &[Table]) -> Result<(), ExportError> {
    if tables.is_empty() {
        return Err(ExportError::EmptyExport);
    }
    if format == ExportFormat::Csv && tables.len() != 1 {
        return Err(ExportError::CsvSingleTable(tables.len()));
    }
    for table in tables {
        for (index, row) in table.rows.iter().enumerate() {
            if row.len() != table.headers.len() {
                return Err(ExportError::TableRowWidth {
                    table: table.title.clone(),
                    row: index + 1,
                    expected: table.headers.len(),
                    actual: row.len(),
                });
            }
        }
    }
    let parent = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    if !parent.is_dir() {
        return Err(ExportError::DestinationDirectory(
            parent.display().to_string(),
        ));
    }
    if path.exists() {
        return Err(ExportError::DestinationExists(path.to_path_buf()));
    }

    let stem = path
        .file_stem()
        .and_then(|stem| stem.to_str())
        .unwrap_or("export");
    let extension = format.extension();
    let mut temporary = None;
    let result = (|| {
        let temporary_path = create_temporary_path(parent, stem, extension)?;
        temporary = Some(temporary_path.clone());
        match format {
            ExportFormat::Csv => write_csv(&temporary_path, &tables[0])?,
            ExportFormat::Xlsx => write_xlsx(&temporary_path, tables)?,
        }
        match fs::hard_link(&temporary_path, path) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                Err(ExportError::DestinationExists(path.to_path_buf()))
            }
            Err(error) => Err(ExportError::Io(error)),
        }
    })();
    if let Some(temporary_path) = temporary {
        let _ = fs::remove_file(temporary_path);
    }
    result
}

fn create_temporary_path(
    directory: &Path,
    stem: &str,
    extension: &str,
) -> Result<PathBuf, ExportError> {
    // Цикл защищает от коллизий с уже существующими временными файлами.
    for attempt in 0..1000 {
        let name = if attempt == 0 {
            format!(".{stem}.{}.tmp", std::process::id())
        } else {
            format!(".{stem}.{extension}.{attempt}.tmp")
        };
        let path = directory.join(name);
        match OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(file) => {
                drop(file);
                return Ok(path);
            }
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(ExportError::Io(error)),
        }
    }
    Err(ExportError::DestinationDirectory(
        directory.display().to_string(),
    ))
}

fn write_csv(path: &Path, table: &Table) -> Result<(), ExportError> {
    let file = File::create(path).map_err(ExportError::Io)?;
    let mut file = io::BufWriter::new(file);
    file.write_all(&CSV_BOM).map_err(ExportError::Io)?;
    let mut writer = csv::WriterBuilder::new().delimiter(b';').from_writer(file);
    writer
        .write_record(&table.headers)
        .map_err(ExportError::Csv)?;
    for row in &table.rows {
        let record: Vec<String> = row.iter().map(csv_safe).collect();
        writer.write_record(record).map_err(ExportError::Csv)?;
    }
    writer.flush().map_err(ExportError::Io)?;
    let mut file = writer
        .into_inner()
        .map_err(|error| ExportError::Io(io::Error::other(error.to_string())))?;
    file.flush().map_err(ExportError::Io)?;
    file.get_ref().sync_all().map_err(ExportError::Io)?;
    Ok(())
}

/// Защита от formula injection: поле, начинающееся с `=`, `+`, `-`, `@`,
/// табуляции или CR, пишется с префиксующей одинарной кавычкой.
/// Защита действует только на экспорт и не изменяет данные в БД.
fn csv_safe(cell: &Cell) -> String {
    let value = cell.display();
    let dangerous = value
        .chars()
        .next()
        .is_some_and(|first| matches!(first, '=' | '+' | '-' | '@' | '\t' | '\r'));
    if dangerous {
        format!("'{value}")
    } else {
        value
    }
}

const SHEET_NAME_INVALID: &[char] = &[':', '\\', '/', '?', '*', '[', ']'];

/// Приводит имя листа к ограничениям Excel: допустимые символы, не более
/// 31 символа, непустое и уникальное среди уже занятых имён.
fn sheet_name(requested: &str, used: &mut Vec<String>) -> String {
    let cleaned: String = requested
        .chars()
        .map(|symbol| {
            if SHEET_NAME_INVALID.contains(&symbol) || symbol.is_control() {
                '_'
            } else {
                symbol
            }
        })
        .collect();
    let mut name: String = cleaned.trim().chars().take(31).collect();
    if name.is_empty() {
        name = "Лист".to_owned();
    }
    if !used.contains(&name) {
        used.push(name.clone());
        return name;
    }
    for suffix in 2..1000 {
        let candidate = format!("{name} ({suffix})");
        let candidate: String = candidate.chars().take(31).collect();
        if !used.contains(&candidate) {
            used.push(candidate.clone());
            return candidate;
        }
    }
    name
}

fn write_xlsx(path: &Path, tables: &[Table]) -> Result<(), ExportError> {
    let mut workbook = Workbook::new();
    let mut used_names = Vec::with_capacity(tables.len());
    for table in tables {
        let name = sheet_name(&table.title, &mut used_names);
        let sheet = workbook.add_worksheet();
        sheet.set_name(&name)?;
        let header = Format::new().set_bold();
        for (column, heading) in table.headers.iter().enumerate() {
            let column = u16::try_from(column)
                .map_err(|_| ExportError::Io(io::Error::other("слишком много колонок для XLSX")))?;
            sheet.write_string_with_format(0, column, heading, &header)?;
        }
        for (row_index, row) in table.rows.iter().enumerate() {
            let row_ix = u32::try_from(row_index + 1)
                .map_err(|_| ExportError::Io(io::Error::other("слишком много строк для XLSX")))?;
            for (column, cell) in row.iter().enumerate() {
                let column_ix = u16::try_from(column).map_err(|_| {
                    ExportError::Io(io::Error::other("слишком много колонок для XLSX"))
                })?;
                match cell {
                    Cell::Empty => {}
                    Cell::Text(value) => {
                        sheet.write_string(row_ix, column_ix, value)?;
                    }
                    Cell::Date(_) | Cell::Amount(_) => {
                        if let Some(number) = cell.number() {
                            sheet.write_number(row_ix, column_ix, number)?;
                        } else {
                            sheet.write_string(row_ix, column_ix, cell.display())?;
                        }
                    }
                }
            }
        }
    }
    workbook.save(path)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use rust_decimal::Decimal;
    use std::io::Read;
    use tempfile::TempDir;

    fn table(title: &str) -> Table {
        Table {
            title: title.to_owned(),
            headers: vec!["Дата".to_owned(), "Сумма".to_owned(), "Текст".to_owned()],
            rows: vec![vec![
                Cell::Date("2026-01-15".parse().unwrap()),
                Cell::Amount(Decimal::from_str_exact("1500.50").unwrap()),
                Cell::Text("обычный".to_owned()),
            ]],
        }
    }

    fn read_bytes(path: &Path) -> Vec<u8> {
        let mut bytes = Vec::new();
        File::open(path).unwrap().read_to_end(&mut bytes).unwrap();
        bytes
    }

    #[test]
    fn csv_has_bom_semicolon_and_exact_amount() {
        let directory = TempDir::new().unwrap();
        let path = directory.path().join("export.csv");
        write(&path, ExportFormat::Csv, &[table("Расходы")]).unwrap();
        let bytes = read_bytes(&path);
        assert_eq!(&bytes[..3], &CSV_BOM);
        let text = String::from_utf8(bytes[3..].to_vec()).unwrap();
        assert!(text.contains("Дата;Сумма;Текст"));
        assert!(text.contains("2026-01-15;1500.50;обычный"));
    }

    #[test]
    fn csv_guards_formula_injection() {
        let directory = TempDir::new().unwrap();
        let path = directory.path().join("guarded.csv");
        let mut table = table("Расходы");
        table.rows[0][2] = Cell::Text("=SUM(A1:A2)".to_owned());
        table.rows.push(vec![
            Cell::Empty,
            Cell::Empty,
            Cell::Text("-5 долларов".to_owned()),
        ]);
        write(&path, ExportFormat::Csv, &[table]).unwrap();
        let text = String::from_utf8(read_bytes(&path)[3..].to_vec()).unwrap();
        assert!(text.contains("'=SUM(A1:A2)"));
        assert!(text.contains("'-5 долларов"));
        assert!(!text.contains(";=SUM"));
    }

    #[test]
    fn xlsx_writes_one_sheet_per_table() {
        let directory = TempDir::new().unwrap();
        let path = directory.path().join("export.xlsx");
        let second = Table {
            title: "Доходы".to_owned(),
            headers: vec!["Дата".to_owned()],
            rows: Vec::new(),
        };
        write(&path, ExportFormat::Xlsx, &[table("Расходы"), second]).unwrap();
        let archive = zip::ZipArchive::new(File::open(&path).unwrap()).unwrap();
        let names: Vec<String> = archive.file_names().map(|name| name.to_owned()).collect();
        assert!(names.iter().any(|name| name == "xl/workbook.xml"));
        assert!(names.iter().any(|name| name.starts_with("xl/worksheets/")));
    }

    #[test]
    fn existing_file_is_not_overwritten_and_no_temporary_remains() {
        let directory = TempDir::new().unwrap();
        let path = directory.path().join("exists.csv");
        fs::write(&path, "старое содержимое").unwrap();
        let error = write(&path, ExportFormat::Csv, &[table("Расходы")]).unwrap_err();
        assert!(matches!(error, ExportError::DestinationExists(_)));
        assert_eq!(fs::read_to_string(&path).unwrap(), "старое содержимое");
        let leftovers: Vec<_> = fs::read_dir(directory.path())
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect();
        assert_eq!(leftovers, vec![std::ffi::OsString::from("exists.csv")]);
    }

    #[test]
    fn mismatched_row_is_rejected_before_writing() {
        let directory = TempDir::new().unwrap();
        let path = directory.path().join("bad.csv");
        let mut bad = table("Расходы");
        bad.rows.push(vec![Cell::Empty]);
        let error = write(&path, ExportFormat::Csv, &[bad]).unwrap_err();
        assert!(matches!(
            error,
            ExportError::TableRowWidth {
                expected: 3,
                actual: 1,
                ..
            }
        ));
        assert!(!path.exists());
    }

    #[test]
    fn csv_requires_single_table() {
        let directory = TempDir::new().unwrap();
        let path = directory.path().join("multi.csv");
        let error = write(&path, ExportFormat::Csv, &[table("Один"), table("Два")]).unwrap_err();
        assert!(matches!(error, ExportError::CsvSingleTable(2)));
        assert!(!path.exists());
    }

    #[test]
    fn empty_export_is_rejected() {
        let directory = TempDir::new().unwrap();
        let path = directory.path().join("empty.csv");
        let error = write(&path, ExportFormat::Csv, &[]).unwrap_err();
        assert!(matches!(error, ExportError::EmptyExport));
    }

    #[test]
    fn sheet_names_are_sanitized_and_unique() {
        let mut used = Vec::new();
        assert_eq!(sheet_name("Расходы [итог]", &mut used), "Расходы _итог_");
        assert_eq!(sheet_name("", &mut used), "Лист");
        assert_eq!(
            sheet_name("Оченьдлинноеимялистапревышающее31символ", &mut used)
                .chars()
                .count(),
            31
        );
        assert_eq!(sheet_name("Расходы", &mut used), "Расходы");
        assert_eq!(sheet_name("Расходы", &mut used), "Расходы (2)");
    }

    #[test]
    fn missing_directory_is_reported() {
        let directory = TempDir::new().unwrap();
        let path = directory.path().join("нет-такого").join("export.csv");
        let error = write(&path, ExportFormat::Csv, &[table("Расходы")]).unwrap_err();
        assert!(matches!(error, ExportError::DestinationDirectory(_)));
    }
}
