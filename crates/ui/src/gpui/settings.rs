//! Страница «Настройки» на `gpui-kit`: тема и резервное копирование всей базы SQLite.
//! Экспорт и подготовка
//! импорта выполняются в фоне через существующие функции `finance-db`.

use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::{Arc, Mutex};

use finance_db::Database;
use gpui_kit::component::button::Button;
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::clipboard::Clipboard;
use gpui_kit::component::dialog::{AlertDialog, Dialog, DialogClose, DialogFooter};
use gpui_kit::component::input::{Input, InputState, Textarea, TextareaState};
use gpui_kit::component::radio::{Radio, RadioGroup};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Theme, ThemeMode, ThemeRegistry, WindowExt as _,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use rfd::AsyncFileDialog;

use super::selectable::{selectable_message, selectable_text};
use super::update::{
    check_for_update, open_download, ManualUpdateState, UpdateAvailabilityPreference, SETTINGS_KEY,
};

const LIGHT_THEME_NAME: &str = "FinanceApp Light";
const DARK_THEME_NAME: &str = "FinanceApp Dark";
const LIGHT_THEME_CONFIG: &str = include_str!("../../../../assets/themes/financeapp-light.json");
const DARK_THEME_CONFIG: &str = include_str!("../../../../assets/themes/financeapp-dark.json");

pub(crate) fn register_project_themes(cx: &mut App) {
    if let Err(error) = ThemeRegistry::global_mut(cx).load_themes_from_str(LIGHT_THEME_CONFIG) {
        tracing::error!("Не удалось загрузить палитру светлой темы FinanceApp: {error}");
    }
    if let Err(error) = ThemeRegistry::global_mut(cx).load_themes_from_str(DARK_THEME_CONFIG) {
        tracing::error!("Не удалось загрузить палитру тёмной темы FinanceApp: {error}");
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum ThemePreference {
    #[default]
    System,
    Light,
    Dark,
}

impl ThemePreference {
    const ALL: [(Self, &'static str); 3] = [
        (Self::System, "Системная"),
        (Self::Light, "Светлая"),
        (Self::Dark, "Тёмная"),
    ];

    fn from_setting(value: &str) -> Option<Self> {
        match value {
            "system" => Some(Self::System),
            "light" => Some(Self::Light),
            "dark" => Some(Self::Dark),
            _ => None,
        }
    }

    const fn setting_value(self) -> &'static str {
        match self {
            Self::System => "system",
            Self::Light => "light",
            Self::Dark => "dark",
        }
    }

    fn apply(self, window: &mut Window, cx: &mut App) {
        let (light_theme, dark_theme) = {
            let themes = ThemeRegistry::global(cx).themes();
            (
                themes.get(LIGHT_THEME_NAME).cloned(),
                themes.get(DARK_THEME_NAME).cloned(),
            )
        };
        let theme = Theme::global_mut(cx);
        if let Some(light_theme) = light_theme {
            theme.light_theme = light_theme;
        }
        if let Some(dark_theme) = dark_theme {
            theme.dark_theme = dark_theme;
        }

        match self {
            Self::System => Theme::sync_system_appearance(Some(window), cx),
            Self::Light => Theme::change(ThemeMode::Light, Some(window), cx),
            Self::Dark => Theme::change(ThemeMode::Dark, Some(window), cx),
        }
    }
}

/// Сохранённый выбор полноэкранного запуска и причина безопасного отката к оконному режиму.
pub(crate) struct StartFullscreenPreference {
    pub(crate) enabled: bool,
    pub(crate) error: Option<String>,
}

impl StartFullscreenPreference {
    const SETTING_KEY: &'static str = "start_fullscreen";

    pub(crate) fn load(database: &Database) -> Self {
        match finance_db::get_app_setting(database, Self::SETTING_KEY) {
            Ok(value) => Self::from_setting(value.as_deref()),
            Err(error) => Self {
                enabled: false,
                error: Some(format!(
                    "Не удалось прочитать настройку полноэкранного запуска: {error}"
                )),
            },
        }
    }

    fn from_setting(value: Option<&str>) -> Self {
        match value {
            None => Self {
                enabled: false,
                error: None,
            },
            Some("true") => Self {
                enabled: true,
                error: None,
            },
            Some("false") => Self {
                enabled: false,
                error: None,
            },
            Some(value) => Self {
                enabled: false,
                error: Some(format!(
                    "Некорректная настройка полноэкранного запуска («{value}»); используется оконный режим"
                )),
            },
        }
    }
}

enum OperationOutcome {
    BackupExported(PathBuf),
    ImportPrepared,
}

pub(crate) struct SettingsPage {
    database: Rc<Database>,
    database_path: PathBuf,
    app_version: &'static str,
    theme: ThemePreference,
    start_fullscreen: bool,
    start_fullscreen_error: Option<String>,
    check_updates: bool,
    check_updates_error: Option<String>,
    manual_update: ManualUpdateState,
    manual_update_open_error: Option<String>,
    message: Option<(String, bool)>,
    operation_message: Option<String>,
    busy: bool,
    mcp: Result<Arc<Mutex<finance_mcp::Controller>>, String>,
    mcp_address: Entity<InputState>,
    mcp_keys: Vec<finance_mcp::KeyInfo>,
    mcp_message: Option<String>,
}

impl SettingsPage {
    #[expect(
        clippy::too_many_arguments,
        reason = "Settings need the existing startup preferences and MCP controller"
    )]
    pub(crate) fn new(
        database: Rc<Database>,
        database_path: PathBuf,
        app_version: &'static str,
        start_fullscreen: StartFullscreenPreference,
        update_check: UpdateAvailabilityPreference,
        mcp: Result<Arc<Mutex<finance_mcp::Controller>>, String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let address = mcp
            .as_ref()
            .ok()
            .and_then(|c| c.lock().ok())
            .and_then(|c| c.store().settings().ok())
            .map(|s| s.address)
            .unwrap_or_else(|| finance_mcp::DEFAULT_ADDRESS.to_owned());
        let mcp_address = cx.new(|cx| {
            let mut input = InputState::new(window, cx).placeholder(finance_mcp::DEFAULT_ADDRESS);
            input.set_value(address, window, cx);
            input
        });
        let mut page = Self {
            database,
            database_path,
            app_version,
            theme: ThemePreference::System,
            start_fullscreen: start_fullscreen.enabled,
            start_fullscreen_error: start_fullscreen.error,
            check_updates: update_check.enabled,
            check_updates_error: update_check.error,
            manual_update: ManualUpdateState::Idle,
            manual_update_open_error: None,
            message: None,
            operation_message: None,
            busy: false,
            mcp,
            mcp_address,
            mcp_keys: Vec::new(),
            mcp_message: None,
        };
        page.reload_mcp_keys();
        match finance_db::get_app_setting(&page.database, "theme") {
            Ok(Some(value)) => match ThemePreference::from_setting(&value) {
                Some(theme) => page.theme = theme,
                None => {
                    page.message = Some((
                        "Не удалось прочитать сохранённую тему; используется системная тема".into(),
                        true,
                    ));
                }
            },
            Ok(None) => {}
            Err(error) => page.message = Some((error.to_string(), true)),
        }
        page.theme.apply(window, cx);
        page
    }

    fn reload_mcp_keys(&mut self) {
        let result = self
            .mcp
            .as_ref()
            .map_err(Clone::clone)
            .and_then(|controller| {
                controller
                    .lock()
                    .map_err(|_| "Не удалось открыть хранилище MCP".to_owned())?
                    .store()
                    .keys()
                    .map_err(|e| e.to_string())
            });
        match result {
            Ok(keys) => self.mcp_keys = keys,
            Err(error) => self.mcp_message = Some(error),
        }
    }

    fn configure_mcp(&mut self, enabled: bool, apply_address: bool, cx: &mut Context<Self>) {
        let address = self.mcp_address.read(cx).value().to_string();
        let result = self
            .mcp
            .as_ref()
            .map_err(Clone::clone)
            .and_then(|controller| {
                let mut controller = controller
                    .lock()
                    .map_err(|_| "Не удалось управлять MCP-сервером".to_owned())?;
                let current = if enabled || apply_address {
                    address
                } else {
                    controller
                        .store()
                        .settings()
                        .map_err(|e| e.to_string())?
                        .address
                };
                controller
                    .configure(enabled, &current)
                    .map_err(|e| e.to_string())
            });
        self.mcp_message = result.err();
        cx.notify();
    }

    fn generate_mcp_key(
        &mut self,
        permission: finance_mcp::Permission,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let result = self
            .mcp
            .as_ref()
            .map_err(Clone::clone)
            .and_then(|controller| {
                controller
                    .lock()
                    .map_err(|_| "Не удалось открыть хранилище MCP".to_owned())?
                    .store()
                    .create_key(permission)
                    .map_err(|e| e.to_string())
            });
        match result {
            Ok(key) => {
                self.mcp_message = None;
                self.reload_mcp_keys();
                self.open_generated_key_dialog(key, window, cx);
            }
            Err(error) => self.mcp_message = Some(error),
        }
        cx.notify();
    }

    /// Показывает созданный ключ один раз в модальном окне с копированием.
    fn open_generated_key_dialog(&self, key: String, window: &mut Window, cx: &mut Context<Self>) {
        let key_input = cx.new(|cx| {
            let mut input = InputState::new(window, cx);
            input.set_value(key.clone(), window, cx);
            input
        });
        let copy_value = key.clone();
        window.open_dialog(cx, move |dialog: Dialog, _, _| {
            dialog
                .title("Новый ключ доступа")
                .width(px(560.0))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_2()
                        .child(selectable_text(
                            "mcp-generated-key-warning",
                            "Скопируйте ключ сейчас: повторно показать его нельзя.",
                        ))
                        .child(Input::new(&key_input).readonly(true).w_full()),
                )
                .footer(
                    DialogFooter::new()
                        .child(
                            Clipboard::new("mcp-generated-key-copy")
                                .label("Копировать ключ")
                                .value(copy_value.clone())
                                .tooltip("Скопировать ключ в буфер обмена")
                                .accessibility_label("Копировать ключ"),
                        )
                        .child(DialogClose::new().trigger(|button| button.label("Закрыть"))),
                )
        });
    }

    /// Показывает готовый JSON для настройки MCP-клиента.
    fn open_mcp_client_json_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let address = self.mcp_address.read(cx).value().to_string();
        let json = match mcp_client_json(&mcp_endpoint_url(&address)) {
            Ok(json) => json,
            Err(error) => {
                self.mcp_message = Some(error);
                cx.notify();
                return;
            }
        };
        let json_input = cx.new(|cx| {
            let mut state = TextareaState::new(window, cx).rows(12);
            state.set_value(json.clone(), window, cx);
            state
        });
        let copy_value = json;
        window.open_dialog(cx, move |dialog: Dialog, _, _| {
            dialog
                .title("Настройки MCP-сервера (JSON)")
                .width(px(560.0))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_2()
                        .child(selectable_text(
                            "mcp-client-json-note",
                            "Скопируйте этот JSON в настройки MCP-клиента и замените <token> на созданный ключ.",
                        ))
                        .child(Textarea::new(&json_input).readonly(true).h(px(260.0))),
                )
                .footer(
                    DialogFooter::new()
                        .child(
                            Clipboard::new("mcp-client-json-copy")
                                .label("Копировать JSON")
                                .value(copy_value.clone())
                                .tooltip("Скопировать JSON в буфер обмена")
                                .accessibility_label("Копировать JSON"),
                        )
                        .child(DialogClose::new().trigger(|button| button.label("Закрыть"))),
                )
        });
    }

    fn revoke_mcp_key(&mut self, id: i64, window: &mut Window, cx: &mut Context<Self>) {
        let this = cx.entity();
        window.open_alert_dialog(cx, move |alert: AlertDialog, _, _| {
            let this = this.clone();
            alert
                .title("Отозвать ключ?")
                .description("Подключения с этим ключом потеряют доступ.")
                .ok_text("Отозвать")
                .cancel_text("Отмена")
                .show_cancel(true)
                .on_ok(move |_, _, cx| {
                    this.update(cx, |page, cx| {
                        let result =
                            page.mcp
                                .as_ref()
                                .map_err(Clone::clone)
                                .and_then(|controller| {
                                    controller
                                        .lock()
                                        .map_err(|_| "Не удалось открыть хранилище MCP".to_owned())?
                                        .store()
                                        .revoke(id)
                                        .map_err(|e| e.to_string())
                                });
                        page.mcp_message = result.err();
                        if page.mcp_message.is_none() {
                            page.reload_mcp_keys();
                        }
                        cx.notify();
                    });
                    true
                })
        });
    }

    fn select_theme(
        &mut self,
        theme: ThemePreference,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if theme == self.theme {
            return;
        }
        match finance_db::set_app_setting(&self.database, "theme", theme.setting_value()) {
            Ok(()) => {
                self.theme = theme;
                theme.apply(window, cx);
            }
            Err(error) => self.message = Some((error.to_string(), true)),
        }
        cx.notify();
    }

    fn select_start_fullscreen(&mut self, enabled: bool, cx: &mut Context<Self>) {
        if enabled == self.start_fullscreen {
            return;
        }
        let value = if enabled { "true" } else { "false" };
        match finance_db::set_app_setting(
            &self.database,
            StartFullscreenPreference::SETTING_KEY,
            value,
        ) {
            Ok(()) => {
                self.start_fullscreen = enabled;
                self.start_fullscreen_error = None;
            }
            Err(error) => self.message = Some((error.to_string(), true)),
        }
        cx.notify();
    }

    fn select_check_updates(&mut self, enabled: bool, cx: &mut Context<Self>) {
        if enabled == self.check_updates {
            return;
        }
        let value = if enabled { "true" } else { "false" };
        match finance_db::set_app_setting(&self.database, SETTINGS_KEY, value) {
            Ok(()) => {
                self.check_updates = enabled;
                self.check_updates_error = None;
            }
            Err(error) => self.message = Some((error.to_string(), true)),
        }
        cx.notify();
    }

    fn check_updates_manually(&mut self, cx: &mut Context<Self>) {
        if self.manual_update == ManualUpdateState::Checking {
            return;
        }
        self.manual_update = ManualUpdateState::Checking;
        self.manual_update_open_error = None;
        let version = self.app_version;
        let task = cx
            .background_executor()
            .spawn(async move { check_for_update(version) });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            if let Err(error) = &result {
                tracing::warn!("Не удалось проверить обновления: {error}");
            }
            let _ = this.update(cx, |page, cx| {
                page.manual_update = ManualUpdateState::from_result(result);
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn open_update_download(&mut self, cx: &mut Context<Self>) {
        if let ManualUpdateState::Newer(info) = &self.manual_update {
            self.manual_update_open_error = open_download(&info.download_url).err();
        }
        cx.notify();
    }

    fn start_export(&mut self, cx: &mut Context<Self>) {
        let database_path = self.database_path.clone();
        cx.spawn(async move |this, cx| {
            let Some(destination) = AsyncFileDialog::new()
                .set_title("Экспорт данных FinanceApp")
                .set_file_name("financeapp-backup.db")
                .add_filter("База данных SQLite", &["db"])
                .save_file()
                .await
                .map(|file| file.path().to_path_buf())
            else {
                return;
            };
            let _ = this.update(cx, |page, cx| {
                page.begin(
                    "Создаётся снимок базы данных…",
                    cx,
                    move || {
                        finance_db::export_database_backup_from_path(&database_path, &destination)
                            .map(|()| OperationOutcome::BackupExported(destination))
                            .map_err(|error| error.to_string())
                    },
                );
            });
        })
        .detach();
    }

    fn choose_import_file(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let handle = window.window_handle();
        cx.spawn(async move |this, cx| {
            let Some(source) = AsyncFileDialog::new()
                .set_title("Выберите резервную копию FinanceApp")
                .add_filter("База данных SQLite", &["db", "sqlite"])
                .pick_file()
                .await
                .map(|file| file.path().to_path_buf())
            else {
                return;
            };
            let description = format!(
                "Импорт заменит все текущие данные резервной копией «{}». Перед заменой будет создана резервная копия текущей базы. Приложение закроется и запустится с импортированными данными.",
                file_name(&source)
            );
            let _ = cx.update_window(handle, |_, window, cx| {
                let this = this.clone();
                let source = source.clone();
                window.open_alert_dialog(cx, move |alert: AlertDialog, _, _| {
                    let this = this.clone();
                    let source = source.clone();
                    alert
                        .title("Подтверждение импорта")
                        .description(description.clone())
                        .ok_text("Импортировать и перезапустить")
                        .cancel_text("Отмена")
                        .show_cancel(true)
                        .on_ok(move |_, _, cx| {
                            let _ = this.update(cx, |page, cx| page.start_import(source.clone(), cx));
                            true
                        })
                });
            });
        })
        .detach();
    }

    fn start_import(&mut self, source: PathBuf, cx: &mut Context<Self>) {
        if let Ok(controller) = &self.mcp {
            match controller.lock() {
                Ok(mut controller) => controller.stop(),
                Err(_) => {
                    self.message = Some(("Не удалось остановить MCP перед импортом".into(), true));
                    cx.notify();
                    return;
                }
            }
        }
        let database_path = self.database_path.clone();
        self.begin(
            "Проверяется и подготавливается база для импорта…",
            cx,
            move || {
                finance_db::stage_database_import(&source, &database_path)
                    .map(|()| OperationOutcome::ImportPrepared)
                    .map_err(|error| error.to_string())
            },
        );
    }

    /// Запускает фоновую операцию; интерфейс остаётся отзывчивым, повторный запуск заблокирован.
    fn begin(
        &mut self,
        text: &str,
        cx: &mut Context<Self>,
        job: impl FnOnce() -> Result<OperationOutcome, String> + Send + 'static,
    ) {
        self.busy = true;
        self.operation_message = Some(text.to_owned());
        self.message = None;
        let task = cx.background_executor().spawn(async move { job() });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |page, cx| page.finish(result, cx));
        })
        .detach();
        cx.notify();
    }

    fn finish(&mut self, result: Result<OperationOutcome, String>, cx: &mut Context<Self>) {
        self.busy = false;
        self.operation_message = None;
        match result {
            Ok(OperationOutcome::BackupExported(path)) => {
                self.message = Some((
                    format!("Резервная копия сохранена: {}", file_name(&path)),
                    false,
                ));
            }
            Ok(OperationOutcome::ImportPrepared) => {
                self.message = Some((
                    "Импорт подготовлен; приложение перезапускается".into(),
                    false,
                ));
                // Окно закрывается, `finance_ui::run` возвращается, а `app` применяет импорт.
                cx.quit();
            }
            Err(error) => {
                if let Ok(controller) = &self.mcp {
                    if let Ok(mut controller) = controller.lock() {
                        if let Err(resume_error) = controller.resume() {
                            self.mcp_message = Some(resume_error.to_string());
                        }
                    }
                }
                self.message = Some((error, true));
            }
        }
        cx.notify();
    }
}

fn file_name(path: &Path) -> String {
    path.file_name()
        .unwrap_or_else(|| std::ffi::OsStr::new("файл"))
        .to_string_lossy()
        .into_owned()
}

/// Приводит адрес из формы к endpoint Streamable HTTP.
fn mcp_endpoint_url(address: &str) -> String {
    let trimmed = address.trim().trim_end_matches('/');
    let address = if trimmed.is_empty() {
        finance_mcp::DEFAULT_ADDRESS
    } else {
        trimmed
    };
    let with_scheme = if address.starts_with("http://") || address.starts_with("https://") {
        address.to_owned()
    } else {
        format!("http://{address}")
    };
    if with_scheme.ends_with("/mcp") {
        with_scheme
    } else {
        format!("{with_scheme}/mcp")
    }
}

/// Готовит JSON для MCP-клиента; токен остаётся заполнителем, который заменяет пользователь.
fn mcp_client_json(url: &str) -> Result<String, String> {
    let escaped_url = serde_json::to_string(url)
        .map_err(|error| format!("Не удалось подготовить JSON настройки MCP-клиента: {error}"))?;
    Ok(format!(
        r#"{{
  "mcpServers": {{
    "finance-app": {{
      "url": {escaped_url},
      "headers": {{
        "Authorization": "Bearer <token>"
      }}
    }}
  }}
}}"#
    ))
}

impl Render for SettingsPage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let selected = ThemePreference::ALL
            .iter()
            .position(|(theme, _)| *theme == self.theme);
        let border = cx.theme().border;
        let panel = || {
            div()
                .flex()
                .flex_col()
                .flex_shrink_0()
                .gap_2()
                .p_3()
                .border_1()
                .border_color(border)
                .rounded_md()
        };
        let heading = |text: &'static str| div().font_weight(FontWeight::BOLD).child(text);
        let (mcp_running, mcp_status) = match &self.mcp {
            Ok(controller) => match controller.lock() {
                Ok(controller) => (controller.running(), controller.status_error()),
                Err(_) => (false, Some("Не удалось получить состояние MCP".to_owned())),
            },
            Err(error) => (false, Some(error.clone())),
        };

        div()
            .id("settings-page")
            .size_full()
            .flex()
            .flex_col()
            .gap_4()
            .p_3()
            .overflow_y_scrollbar()
            .child(
                panel().child(heading("Тема приложения")).child(
                    RadioGroup::horizontal("theme")
                        .selected_index(selected)
                        .children(
                            ThemePreference::ALL
                                .iter()
                                .enumerate()
                                .map(|(index, (_, label))| Radio::new(("theme", index)).label(*label)),
                        )
                        .on_change(cx.listener(|page, index: &usize, window, cx| {
                            if let Some((theme, _)) = ThemePreference::ALL.get(*index) {
                                page.select_theme(*theme, window, cx);
                            }
                        })),
                ),
            )
            .child(
                panel()
                    .child(heading("Запуск приложения"))
                    .child(
                        Checkbox::new("start-fullscreen")
                            .label("Открывать приложение в полноэкранном режиме")
                            .checked(self.start_fullscreen)
                            .on_click(cx.listener(|page, checked: &bool, _, cx| {
                                page.select_start_fullscreen(*checked, cx);
                            })),
                    )
                    .child(selectable_text(
                        "settings-start-fullscreen-note",
                        "Новый режим окна будет применён при следующем запуске приложения.",
                    ))
                    .when_some(self.start_fullscreen_error.clone(), |p, text| {
                        p.child(selectable_message(
                            "settings-start-fullscreen-error",
                            text,
                            cx.theme().danger,
                        ))
                    }),
            )
            .child(
                panel()
                    .child(heading("Обновления"))
                    .child(
                        Checkbox::new("check-updates")
                            .label("Проверять обновления при запуске приложения")
                            .checked(self.check_updates)
                            .on_click(cx.listener(|page, checked: &bool, _, cx| {
                                page.select_check_updates(*checked, cx);
                            })),
                    )
                    .child(selectable_text(
                        "settings-update-check-note",
                        "Автоматическая проверка выполняется при запуске через GitHub Releases; изменение настройки действует со следующего запуска. Ручная проверка доступна в любое время. Без сети приложение работает обычным образом.",
                    ))
                    .child(
                        div().flex().child(
                            Button::new("check-updates-manually")
                                .label("Проверить вручную")
                                .disabled(self.manual_update == ManualUpdateState::Checking)
                                .on_click(cx.listener(|page, _, _, cx| page.check_updates_manually(cx))),
                        ),
                    )
                    .when(self.manual_update == ManualUpdateState::Checking, |p| {
                        p.child(selectable_text("settings-update-checking", "Проверяем обновления…"))
                    })
                    .when(self.manual_update == ManualUpdateState::Current, |p| {
                        p.child(selectable_text("settings-update-current", "Установлена актуальная версия приложения."))
                    })
                    .when_some(match &self.manual_update {
                        ManualUpdateState::Newer(info) => Some(info.version.clone()),
                        _ => None,
                    }, |p, version| {
                        p.child(selectable_text("settings-update-newer", format!("Доступна новая версия: {version}.")))
                            .child(div().flex().child(Button::new("settings-update-download")
                                .label("Скачать")
                                .on_click(cx.listener(|page, _, _, cx| page.open_update_download(cx)))))
                    })
                    .when_some(match &self.manual_update {
                        ManualUpdateState::Error(error) => Some(error.clone()),
                        _ => None,
                    }, |p, error| {
                        p.child(selectable_message("settings-manual-update-error", format!("Не удалось проверить обновления: {error}"), cx.theme().danger))
                    })
                    .when_some(self.check_updates_error.clone(), |p, text| {
                        p.child(selectable_message(
                            "settings-update-check-error",
                            text,
                            cx.theme().danger,
                        ))
                    })
                    .when_some(self.manual_update_open_error.clone(), |p, text| {
                        p.child(selectable_message(
                            "settings-update-open-error",
                            text,
                            cx.theme().danger,
                        ))
                    }),
            )
            .child(
                panel()
                    .child(heading("AI-помощник"))
                    .child(Checkbox::new("mcp-enabled").label("Включить MCP-сервер").checked(mcp_running)
                        .disabled(self.mcp.is_err() || self.busy)
                        .on_click(cx.listener(|page, enabled: &bool, _, cx| page.configure_mcp(*enabled, false, cx))))
                    .child(div().flex().gap_2().items_center()
                        .child(div().w(px(260.0)).child(Input::new(&self.mcp_address)))
                        .child(Button::new("mcp-apply-address").label("Применить адрес")
                            .disabled(self.mcp.is_err() || self.busy)
                            .on_click(cx.listener(move |page, _, _, cx| page.configure_mcp(mcp_running, true, cx)))))
                    .child(selectable_text("mcp-network-note", "Адрес подключения: http://<адрес>:<порт>/mcp. При сетевом доступе HTTP передаёт ключи и данные без шифрования; для HTTPS используйте обратный прокси."))
                    .child(div().flex().gap_2()
                        .child(Button::new("mcp-create-read").label("Сгенерировать ключ: чтение").disabled(self.mcp.is_err())
                            .on_click(cx.listener(|page, _, window, cx| page.generate_mcp_key(finance_mcp::Permission::Read, window, cx))))
                        .child(Button::new("mcp-create-write").label("Сгенерировать ключ: чтение и запись").disabled(self.mcp.is_err())
                            .on_click(cx.listener(|page, _, window, cx| page.generate_mcp_key(finance_mcp::Permission::Write, window, cx))))
                        .child(Button::new("mcp-client-json").label("Настройки MCP-клиента (JSON)…")
                            .on_click(cx.listener(|page, _, window, cx| page.open_mcp_client_json_dialog(window, cx)))))
                    .children(self.mcp_keys.clone().into_iter().map(|key| {
                        let label = format!("…{} — {}", key.suffix, if key.permission == finance_mcp::Permission::Read { "только чтение" } else { "чтение и запись" });
                        let id = key.id;
                        div().flex().gap_2().items_center().child(label).child(Button::new(("mcp-revoke", id as usize)).label("Отозвать")
                            .on_click(cx.listener(move |page, _, window, cx| page.revoke_mcp_key(id, window, cx))))
                    }))
                    .when_some(self.mcp_message.clone().or(mcp_status), |panel, error| panel.child(selectable_message("mcp-error", error, cx.theme().danger)))
            )
            .child(
                panel()
                    .child(heading("Резервная копия данных"))
                    .child(
                        selectable_text(
                            "settings-backup-description",
                            "Экспорт и импорт выполняются для всей базы FinanceApp в формате SQLite (.db).",
                        ),
                    )
                    .child(
                        div()
                            .flex()
                            .gap_2()
                            .child(
                                Button::new("export")
                                    .label("Экспортировать данные…")
                                    .disabled(self.busy)
                                    .on_click(cx.listener(|page, _, _, cx| page.start_export(cx))),
                            )
                            .child(
                                Button::new("import")
                                    .label("Импортировать данные…")
                                    .disabled(self.busy)
                                    .on_click(cx.listener(|page, _, window, cx| {
                                        page.choose_import_file(window, cx)
                                    })),
                            ),
                    )
                    .when_some(self.operation_message.clone(), |p, text| {
                        p.child(selectable_text("settings-operation-message", text))
                    }),
            )
            .when_some(self.message.clone(), |root, (text, is_error)| {
                root.child(selectable_message(
                    "settings-message",
                    text,
                    if is_error {
                        cx.theme().danger
                    } else {
                        cx.theme().success
                    },
                ))
            })
            .child(div().flex_1().min_h_0())
            .child(
                div()
                    .pt_2()
                    .border_t_1()
                    .border_color(cx.theme().border)
                    .child(selectable_text(
                        "settings-version",
                        format!("Версия приложения: {}", self.app_version),
                    )),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::{mcp_client_json, mcp_endpoint_url, StartFullscreenPreference, ThemePreference};
    use gpui_kit::component::{ThemeMode, ThemeSet};

    const DARK_THEME_CONFIG: &str = include_str!("../../../../assets/themes/financeapp-dark.json");
    const LIGHT_THEME_CONFIG: &str =
        include_str!("../../../../assets/themes/financeapp-light.json");

    #[test]
    fn theme_setting_values_map_to_supported_preferences() {
        assert_eq!(
            ThemePreference::from_setting("system"),
            Some(ThemePreference::System)
        );
        assert_eq!(
            ThemePreference::from_setting("light"),
            Some(ThemePreference::Light)
        );
        assert_eq!(
            ThemePreference::from_setting("dark"),
            Some(ThemePreference::Dark)
        );
        assert_eq!(ThemePreference::from_setting("unknown"), None);
    }

    #[test]
    fn theme_setting_values_round_trip() {
        for (theme, _) in ThemePreference::ALL {
            assert_eq!(
                ThemePreference::from_setting(theme.setting_value()),
                Some(theme)
            );
        }
    }

    #[test]
    fn mcp_endpoint_url_uses_address_from_input() {
        assert_eq!(
            mcp_endpoint_url("127.0.0.1:53242"),
            "http://127.0.0.1:53242/mcp"
        );
        assert_eq!(
            mcp_endpoint_url(" 127.0.0.1:53242/ "),
            "http://127.0.0.1:53242/mcp"
        );
        assert_eq!(
            mcp_endpoint_url("http://127.0.0.1:53242"),
            "http://127.0.0.1:53242/mcp"
        );
        assert_eq!(
            mcp_endpoint_url("https://mcp.example.com/mcp"),
            "https://mcp.example.com/mcp"
        );
    }

    #[test]
    fn mcp_client_json_uses_address_and_token_placeholder() {
        let json = mcp_client_json("http://127.0.0.1:53242/mcp")
            .expect("MCP client template should be valid JSON");
        let value: serde_json::Value =
            serde_json::from_str(&json).expect("MCP client template should be valid JSON");
        let server = &value["mcpServers"]["finance-app"];

        assert_eq!(server["url"].as_str(), Some("http://127.0.0.1:53242/mcp"));
        assert_eq!(
            server["headers"]["Authorization"].as_str(),
            Some("Bearer <token>")
        );
        assert!(server.get("type").is_none());
        assert!(server.get("oauth").is_none());
    }

    #[test]
    fn project_dark_theme_config_contains_palette_and_editor_colors() {
        let value = serde_json::from_str::<serde_json::Value>(DARK_THEME_CONFIG)
            .expect("project dark theme config should be valid JSON");
        let themes = serde_json::from_value::<ThemeSet>(value.clone())
            .expect("project dark theme config should parse");
        let theme = themes
            .themes
            .first()
            .expect("project dark theme config should define a theme");

        assert_eq!(theme.name.as_ref(), "FinanceApp Dark");
        assert_eq!(theme.mode, ThemeMode::Dark);
        assert_eq!(theme.colors.background.as_deref(), Some("#1e1e1e"));
        assert_eq!(theme.colors.foreground.as_deref(), Some("#dcdcee"));
        assert_eq!(
            theme.colors.description_list_label.as_deref(),
            Some("#282829")
        );
        assert_eq!(theme.colors.link.as_deref(), Some("#dcdcee"));
        assert_eq!(theme.colors.drag_border.as_deref(), Some("#457deb"));
        assert_eq!(theme.colors.progress_bar.as_deref(), Some("#d8d8ea"));
        assert_eq!(theme.colors.slider_bar.as_deref(), Some("#dcdcee"));
        assert_eq!(theme.colors.scrollbar.as_deref(), Some("#28282900"));
        assert_eq!(theme.colors.table_row_border.as_deref(), Some("#343436b3"));
        assert!(theme.highlight.is_some());

        let highlight = &value["themes"][0]["highlight"];
        assert_eq!(highlight["editor.foreground"].as_str(), Some("#b6b8c4"));
        assert_eq!(highlight["editor.invisible"].as_str(), Some("#71717966"));
        assert_eq!(
            highlight["syntax"]["string"]["color"].as_str(),
            Some("#97c79f")
        );
    }

    #[test]
    fn project_light_theme_config_contains_palette_and_editor_colors() {
        let value = serde_json::from_str::<serde_json::Value>(LIGHT_THEME_CONFIG)
            .expect("project light theme config should be valid JSON");
        let themes = serde_json::from_value::<ThemeSet>(value.clone())
            .expect("project light theme config should parse");
        let theme = themes
            .themes
            .first()
            .expect("project light theme config should define a theme");

        assert_eq!(theme.name.as_ref(), "FinanceApp Light");
        assert_eq!(theme.mode, ThemeMode::Light);
        assert_eq!(theme.colors.background.as_deref(), Some("#f7f7fa"));
        assert_eq!(theme.colors.foreground.as_deref(), Some("#1e1e1e"));
        assert_eq!(
            theme.colors.description_list_label.as_deref(),
            Some("#eeeef4")
        );
        assert_eq!(theme.colors.link.as_deref(), Some("#2659a0"));
        assert_eq!(theme.colors.drag_border.as_deref(), Some("#3867ba"));
        assert_eq!(theme.colors.progress_bar.as_deref(), Some("#45456a"));
        assert_eq!(theme.colors.slider_bar.as_deref(), Some("#45456a"));
        assert_eq!(theme.colors.scrollbar.as_deref(), Some("#efeff500"));
        assert_eq!(theme.colors.table_row_border.as_deref(), Some("#cbcbdbb3"));
        assert!(theme.highlight.is_some());

        let highlight = &value["themes"][0]["highlight"];
        assert_eq!(highlight["editor.foreground"].as_str(), Some("#1e1e1e"));
        assert_eq!(highlight["editor.invisible"].as_str(), Some("#66667a66"));
        assert_eq!(
            highlight["syntax"]["string"]["color"].as_str(),
            Some("#2b663d")
        );
    }

    #[test]
    fn start_fullscreen_setting_defaults_to_windowed_mode() {
        let preference = StartFullscreenPreference::from_setting(None);
        assert!(!preference.enabled);
        assert!(preference.error.is_none());
    }

    #[test]
    fn start_fullscreen_setting_values_select_the_window_mode() {
        let enabled = StartFullscreenPreference::from_setting(Some("true"));
        assert!(enabled.enabled);
        assert!(enabled.error.is_none());

        let disabled = StartFullscreenPreference::from_setting(Some("false"));
        assert!(!disabled.enabled);
        assert!(disabled.error.is_none());
    }

    #[test]
    fn invalid_start_fullscreen_setting_falls_back_to_windowed_mode() {
        let preference = StartFullscreenPreference::from_setting(Some("unknown"));
        assert!(!preference.enabled);
        let error = preference.error.expect("invalid value should be reported");
        assert!(error.contains("оконный режим"), "unexpected error: {error}");
    }
}
