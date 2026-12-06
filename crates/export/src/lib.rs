//! Экспорт данных FinanceApp в CSV и XLSX.
//!
//! Crate отвечает только за сериализацию уже выбранных наборов данных:
//! правила отбора и финансовые расчёты остаются в `finance-db` и
//! `finance-core`. Пользовательский текст всегда пишется как текст
//! (защита от формул в Excel), деньги — точными decimal-значениями.
//!
//! Правила форматов (AGENTS.md §11.5):
//! - CSV: UTF-8 с BOM, разделитель `;`, защита от formula injection;
//! - XLSX: один лист на таблицу, текст только через `write_string`,
//!   суммы числами только при точном представлении (≤ 15 значащих цифр),
//!   иначе текстом; даты — текст `YYYY-MM-DD`;
//! - запись через временный файл в целевом каталоге с атомарным
//!   завершением; существующий файл без подтверждения не перезаписывается.

mod tables;
mod writers;

pub use tables::{
    analysis_table, cards_table, savings_table, transactions_table, transfers_table, Cell, Table,
};
pub use writers::{write, ExportError, ExportFormat};
