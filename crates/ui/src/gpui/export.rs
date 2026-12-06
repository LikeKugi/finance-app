//! Общий модуль экспорта страниц в CSV/XLSX.
//!
//! Каждая страница предоставляет состояние диалога ([`ExportFormState`]),
//! подпись соседнего листа (если применимо) и запуск записи; тело диалога,
//! выбор формата и фоновая запись переиспользуются отсюда. Данные для
//! экспорта страница собирает из уже отфильтрованных наборов, поэтому
//! экспорт совпадает с тем, что видно в таблицах (AGENTS.md §10).

use std::path::PathBuf;

use chrono::Local;
use finance_export::{ExportError, ExportFormat, Table};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::dialog::Dialog;
use gpui_kit::component::{ActiveTheme as _, Selectable as _, WindowExt as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::selectable::{selectable_message, selectable_text};

/// Состояние диалога экспорта; живёт на странице, пока диалог открыт.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct ExportFormState {
    /// `false` — CSV, `true` — XLSX.
    pub format_xlsx: bool,
    /// Галочка соседнего листа; осмысленна только для XLSX.
    pub adjacent: bool,
}

/// Результат фоновой записи, показанный на странице.
///
/// Хранится отдельно от обычных сообщений страницы: пользователь может скрыть
/// его вручную, а оболочка очищает уведомления при смене вкладки.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ExportNotice {
    pub text: String,
    pub error: bool,
}

impl ExportNotice {
    pub(crate) fn success(path: PathBuf) -> Self {
        Self {
            text: format!(
                "Файл экспорта сохранён: {}",
                path.file_name()
                    .and_then(|name| name.to_str())
                    .unwrap_or("export")
            ),
            error: false,
        }
    }

    pub(crate) fn failure(message: impl Into<String>) -> Self {
        Self {
            text: message.into(),
            error: true,
        }
    }

    fn from_result(result: Result<PathBuf, ExportError>) -> Self {
        match result {
            Ok(path) => Self::success(path),
            Err(error) => Self::failure(error.to_string()),
        }
    }
}

/// Контракт страницы с модулем экспорта.
pub(crate) trait ExportHost {
    /// Состояние диалога; `None`, когда диалог закрыт.
    fn export_form(&mut self) -> &mut Option<ExportFormState>;

    /// Результат последнего экспорта; `None`, когда уведомление скрыто.
    fn export_notice_mut(&mut self) -> &mut Option<ExportNotice>;

    /// Подпись галочки «соседний лист»; `None` страница не поддерживает.
    fn export_adjacent_label(&self) -> Option<&'static str>;

    /// Запуск экспорта после подтверждения; забирает [`ExportFormState`].
    fn run_export(&mut self, window: &mut Window, cx: &mut Context<Self>)
    where
        Self: Sized;

    /// Показ результата фоновой записи в уведомлении страницы.
    fn finish_export(&mut self, result: Result<PathBuf, ExportError>, cx: &mut Context<Self>)
    where
        Self: Sized + 'static,
    {
        self.set_export_notice(ExportNotice::from_result(result), cx);
    }

    /// Запоминает результат экспорта для показа на странице.
    fn set_export_notice(&mut self, notice: ExportNotice, cx: &mut Context<Self>)
    where
        Self: Sized + 'static,
    {
        *self.export_notice_mut() = Some(notice);
        cx.notify();
    }

    /// Скрывает уведомление об экспорте (кнопкой или при смене вкладки).
    fn dismiss_export_notice(&mut self, cx: &mut Context<Self>)
    where
        Self: Sized + 'static,
    {
        if self.export_notice_mut().take().is_some() {
            cx.notify();
        }
    }
}

/// Уведомление об экспорте с кнопкой «Скрыть».
///
/// `id` должен быть стабильным префиксом страницы: ElementId кнопки и текста
/// не должен меняться при повторных экспортах и обновлениях таблицы.
pub(crate) fn render_export_notice<P>(
    id: &'static str,
    notice: &ExportNotice,
    cx: &mut Context<P>,
) -> AnyElement
where
    P: ExportHost + 'static,
{
    let color = if notice.error {
        cx.theme().danger
    } else {
        cx.theme().success
    };
    div()
        .id(format!("{id}-export-notice"))
        .flex()
        .flex_row()
        .items_center()
        .gap_2()
        .child(selectable_message(
            format!("{id}-export-message"),
            notice.text.clone(),
            color,
        ))
        .child(
            Button::new(format!("{id}-export-dismiss"))
                .ghost()
                .label(DISMISS_EXPORT_LABEL)
                .on_click(cx.listener(|page: &mut P, _, _, cx| {
                    page.dismiss_export_notice(cx);
                })),
        )
        .into_any_element()
}

const DISMISS_EXPORT_LABEL: &str = "Скрыть";

/// Открывает диалог экспорта из обработчика страницы.
///
/// Обработчик GPUI вызывается внутри активного обновления entity, поэтому
/// диалог открывается на следующем кадре: к этому моменту обновление страницы
/// завершено. Билдер диалога обновляет страницу обычным для проекта способом,
/// уже вне обработчика (`cannot update ... while it is already being updated`).
pub(crate) fn open_export_dialog<P>(host: &mut P, window: &mut Window, cx: &mut Context<P>)
where
    P: ExportHost + 'static,
{
    if host.export_form().is_some() {
        return;
    }
    *host.export_form() = Some(ExportFormState::default());
    cx.on_next_frame(window, |_, window, cx| {
        let this = cx.entity().downgrade();
        window.open_dialog(cx, move |dialog: Dialog, _, cx| {
            let Some(this) = this.upgrade() else {
                return dialog;
            };
            let body = this.update(cx, |page, cx| dialog_body(page, cx));
            dialog
                .title("Экспорт данных")
                .centered()
                .w(px(620.0))
                .child(body)
        });
    });
}

fn dialog_body<P>(host: &mut P, cx: &mut Context<P>) -> AnyElement
where
    P: ExportHost + 'static,
{
    let Some(form) = host.export_form().as_mut() else {
        return div().into_any_element();
    };
    let format_xlsx = form.format_xlsx;
    let adjacent = form.adjacent;
    let adjacent_label = host.export_adjacent_label();
    let muted = cx.theme().muted_foreground;
    div()
        .flex()
        .flex_col()
        .gap_4()
        .p_4()
        .child(selectable_text(
            "export-filters-hint",
            "Экспорт выполняется с учётом фильтров, установленных на странице.",
        ))
        .child(
            div()
                .flex()
                .flex_col()
                .gap_2()
                .child(selectable_text("export-format-label", "Формат экспорта"))
                .child(
                    div()
                        .flex()
                        .gap_2()
                        .child(
                            format_button("export-format-csv", "CSV", !format_xlsx, cx).on_click(
                                cx.listener(|page: &mut P, _, _, cx| {
                                    if let Some(form) = page.export_form().as_mut() {
                                        form.format_xlsx = false;
                                        form.adjacent = false;
                                    }
                                    cx.notify();
                                }),
                            ),
                        )
                        .child(
                            format_button("export-format-xlsx", "XLSX", format_xlsx, cx).on_click(
                                cx.listener(|page: &mut P, _, _, cx| {
                                    if let Some(form) = page.export_form().as_mut() {
                                        form.format_xlsx = true;
                                    }
                                    cx.notify();
                                }),
                            ),
                        ),
                ),
        )
        .when(format_xlsx && adjacent_label.is_some(), |element| {
            let label = adjacent_label.unwrap_or_default();
            element.child(
                Checkbox::new("export-adjacent-sheet")
                    .label(label)
                    .checked(adjacent)
                    .on_click(cx.listener(|page: &mut P, checked: &bool, _, cx| {
                        if let Some(form) = page.export_form().as_mut() {
                            form.adjacent = *checked;
                        }
                        cx.notify();
                    })),
            )
        })
        .child(
            div()
                .flex()
                .justify_end()
                .gap_2()
                .child(
                    Button::new("export-cancel")
                        .label("Отмена")
                        .on_click(cx.listener(|page: &mut P, _, window, cx| {
                            *page.export_form() = None;
                            window.close_dialog(cx);
                        })),
                )
                .child(
                    Button::new("export-confirm")
                        .primary()
                        .label("Экспортировать")
                        .on_click(cx.listener(|page: &mut P, _, window, cx| {
                            window.close_dialog(cx);
                            page.run_export(window, cx);
                        })),
                ),
        )
        .child(selectable_text(
            "export-adjacent-hint",
            "CSV сохраняется в один файл без дополнительных листов.",
        ))
        .text_color(muted)
        .into_any_element()
}

/// Выделенная кнопка формата получает нейтральный фон и рамку из темы.
fn format_button(id: &'static str, label: &'static str, selected: bool, cx: &App) -> Button {
    let button = Button::new(id).label(label).selected(selected);
    if selected {
        button
            .bg(cx.theme().secondary)
            .border_color(cx.theme().ring)
            .text_color(cx.theme().foreground)
    } else {
        button.ghost()
    }
}

/// Предложение имени файла: `<страница>_<дата-время>.<расширение>`.
pub(crate) fn suggested_file_name(page: &str, format: ExportFormat) -> String {
    format!(
        "{page}_{}.{}",
        Local::now().format("%Y-%m-%d_%H-%M"),
        format.extension()
    )
}

/// Асинхронно выбирает файл, записывает его в фоне и показывает результат
/// через [`ExportHost::finish_export`].
///
/// Системный диалог нельзя открывать синхронно из обработчика GPUI: на macOS
/// `FileDialog::save_file()` запускает вложенный event loop, во время которого
/// системные колбэки (в том числе смена языка/раскладки) пытаются повторно
/// взять `&mut App`. `AsyncFileDialog` показывает sheet без вложенного loop,
/// а `cx.spawn` отделяет диалог от текущего обновления страницы.
pub(crate) fn spawn_export<P>(
    cx: &mut Context<P>,
    page: impl Into<String>,
    format: ExportFormat,
    tables: Vec<Table>,
) where
    P: ExportHost + 'static,
{
    let page = page.into();
    cx.spawn(async move |this, cx| {
        let destination = rfd::AsyncFileDialog::new()
            .set_title("Экспорт данных")
            .set_file_name(suggested_file_name(&page, format))
            .add_filter(format.filter_label(), &[format.extension()])
            .save_file()
            .await
            .map(|file| file.path().to_path_buf());
        let Some(destination) = destination else {
            return;
        };
        let write = cx.background_executor().spawn(async move {
            finance_export::write(&destination, format, &tables).map(|()| destination.clone())
        });
        let result = write.await;
        let _ = this.update(cx, |page, cx| page.finish_export(result, cx));
    })
    .detach();
}

#[cfg(test)]
mod tests {
    use super::{ExportNotice, DISMISS_EXPORT_LABEL};
    use std::path::PathBuf;

    #[test]
    fn export_notice_success_shows_file_name() {
        let notice = ExportNotice::from_result(Ok(PathBuf::from("/tmp/доходы_2026.csv")));
        assert_eq!(notice.text, "Файл экспорта сохранён: доходы_2026.csv");
        assert!(!notice.error);
    }

    #[test]
    fn export_notice_failure_keeps_error_text() {
        let notice = ExportNotice::failure("Не удалось записать файл");
        assert_eq!(notice.text, "Не удалось записать файл");
        assert!(notice.error);
    }

    #[test]
    fn dismiss_button_has_russian_label() {
        assert_eq!(DISMISS_EXPORT_LABEL, "Скрыть");
    }
}
