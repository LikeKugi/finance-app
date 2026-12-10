//! Проверка обновлений и всплывающее предложение загрузки.
//!
//! Автоматическая проверка выполняется по явно включённой настройке при запуске;
//! ручная проверка доступна независимо от неё.

use std::process::Command;
use std::time::Duration;

use finance_db::Database;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use semver::Version;

use super::selectable::{selectable_message, selectable_text};

pub(crate) const SETTINGS_KEY: &str = "check_updates";
const RELEASES_API_URL: &str = "https://api.github.com/repos/LikeKugi/finance-app/releases/latest";
pub(crate) const RELEASES_PAGE_URL: &str = "https://github.com/LikeKugi/finance-app/releases";
const USER_AGENT: &str = "FinanceApp";
const REQUEST_TIMEOUT: Duration = Duration::from_secs(10);

/// Сохранённая настройка автоматической проверки обновлений.
pub(crate) struct UpdateAvailabilityPreference {
    pub(crate) enabled: bool,
    pub(crate) error: Option<String>,
}

impl UpdateAvailabilityPreference {
    pub(crate) fn load(database: &Database) -> Self {
        match finance_db::get_app_setting(database, SETTINGS_KEY) {
            Ok(value) => Self::from_setting(value.as_deref()),
            Err(error) => Self {
                enabled: false,
                error: Some(format!(
                    "Не удалось прочитать настройку проверки обновлений: {error}"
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
                    "Некорректная настройка проверки обновлений («{value}»); проверка отключена"
                )),
            },
        }
    }

    #[cfg(test)]
    fn setting_value(self) -> &'static str {
        if self.enabled {
            "true"
        } else {
            "false"
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct UpdateInfo {
    pub(crate) version: String,
    pub(crate) download_url: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum UpdateCheck {
    Newer(UpdateInfo),
    Current,
    Unavailable(String),
}

/// Проверяет последний релиз в фоновом потоке; ошибки не меняют данные приложения.
pub(crate) fn check_for_update(current_version: &str) -> Result<UpdateCheck, String> {
    tracing::info!("Начата проверка обновлений");
    let client = reqwest::blocking::Client::builder()
        .timeout(REQUEST_TIMEOUT)
        .user_agent(USER_AGENT)
        .build()
        .map_err(|error| format!("Не удалось создать HTTP-клиент: {error}"))?;
    let body = client
        .get(RELEASES_API_URL)
        .header("Accept", "application/vnd.github+json")
        .header("X-GitHub-Api-Version", "2022-11-28")
        .send()
        .and_then(|response| response.error_for_status())
        .and_then(|response| response.text())
        .map_err(|error| format!("Не удалось получить данные о релизах: {error}"))?;
    let result = parse_release_payload(
        &body,
        current_version,
        std::env::consts::OS,
        std::env::consts::ARCH,
    );
    if let Ok(check) = &result {
        match check {
            UpdateCheck::Newer(info) => {
                tracing::info!(version = %info.version, "Доступно обновление")
            }
            UpdateCheck::Current => tracing::info!("Установлена актуальная версия"),
            UpdateCheck::Unavailable(reason) => {
                tracing::warn!("Проверка обновлений пропущена: {reason}")
            }
        }
    }
    result
}

fn parse_release_payload(
    body: &str,
    current_version: &str,
    os: &str,
    arch: &str,
) -> Result<UpdateCheck, String> {
    let value: serde_json::Value = serde_json::from_str(body)
        .map_err(|error| format!("Не удалось разобрать ответ GitHub: {error}"))?;
    let tag = value
        .get("tag_name")
        .and_then(serde_json::Value::as_str)
        .ok_or_else(|| "В ответе GitHub нет номера версии".to_owned())?;
    if value
        .get("draft")
        .and_then(serde_json::Value::as_bool)
        .unwrap_or(false)
        || value
            .get("prerelease")
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(false)
    {
        return Ok(UpdateCheck::Unavailable(
            "Последний релиз является черновиком или предварительной версией".to_owned(),
        ));
    }
    let latest = parse_version(tag)?;
    let current = parse_version(current_version)?;
    if latest <= current {
        return Ok(UpdateCheck::Current);
    }

    let html_url = value
        .get("html_url")
        .and_then(serde_json::Value::as_str)
        .filter(|url| is_supported_download_url(url))
        .unwrap_or(RELEASES_PAGE_URL);
    let expected_asset = match (os, arch) {
        ("windows", "x86_64") => Some("finance-app.exe"),
        ("macos", "aarch64") => Some("finance-app-macos-arm64.zip"),
        ("macos", "x86_64") => Some("finance-app-macos-x86_64.zip"),
        _ => None,
    };
    let download_url = value
        .get("assets")
        .and_then(serde_json::Value::as_array)
        .and_then(|assets| {
            assets.iter().find_map(|asset| {
                let name = asset.get("name").and_then(serde_json::Value::as_str)?;
                if !expected_asset.is_some_and(|expected| name.eq_ignore_ascii_case(expected)) {
                    return None;
                }
                asset
                    .get("browser_download_url")
                    .and_then(serde_json::Value::as_str)
                    .filter(|url| is_supported_download_url(url))
            })
        })
        .unwrap_or(html_url);

    Ok(UpdateCheck::Newer(UpdateInfo {
        version: latest.to_string(),
        download_url: download_url.to_owned(),
    }))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ManualUpdateState {
    Idle,
    Checking,
    Current,
    Newer(UpdateInfo),
    Error(String),
}

impl ManualUpdateState {
    pub(crate) fn from_result(result: Result<UpdateCheck, String>) -> Self {
        match result {
            Ok(UpdateCheck::Current) => Self::Current,
            Ok(UpdateCheck::Newer(info)) => Self::Newer(info),
            Ok(UpdateCheck::Unavailable(reason)) | Err(reason) => Self::Error(reason),
        }
    }
}

fn parse_version(input: &str) -> Result<Version, String> {
    let normalized = input.trim().trim_start_matches(['v', 'V']);
    Version::parse(normalized)
        .map_err(|error| format!("Некорректный номер версии «{input}»: {error}"))
}

fn is_supported_download_url(url: &str) -> bool {
    url.starts_with("https://github.com/")
        || url.starts_with("https://objects.githubusercontent.com/")
}

fn browser_command(url: &str) -> Result<(&'static str, Vec<String>), String> {
    if !is_supported_download_url(url) {
        return Err("Ссылка на загрузку не относится к GitHub".to_owned());
    }
    #[cfg(windows)]
    {
        Ok((
            "cmd",
            vec![
                "/C".to_owned(),
                "start".to_owned(),
                String::new(),
                url.to_owned(),
            ],
        ))
    }
    #[cfg(all(not(windows), target_os = "macos"))]
    {
        Ok(("open", vec![url.to_owned()]))
    }
    #[cfg(all(not(windows), not(target_os = "macos")))]
    {
        Ok(("xdg-open", vec![url.to_owned()]))
    }
}

pub(crate) fn open_download(url: &str) -> Result<(), String> {
    let (program, arguments) = browser_command(url)?;
    Command::new(program)
        .args(arguments)
        .spawn()
        .map(|_| ())
        .map_err(|error| format!("Не удалось открыть страницу загрузки: {error}"))
}

pub(crate) struct UpdatePrompt {
    info: Option<UpdateInfo>,
    error: Option<String>,
}

impl UpdatePrompt {
    pub(crate) fn new() -> Self {
        Self {
            info: None,
            error: None,
        }
    }

    pub(crate) fn show(&mut self, info: UpdateInfo, cx: &mut Context<Self>) {
        self.info = Some(info);
        self.error = None;
        cx.notify();
    }

    fn dismiss(&mut self, cx: &mut Context<Self>) {
        self.info = None;
        self.error = None;
        cx.notify();
    }

    fn download(&mut self, cx: &mut Context<Self>) {
        let Some(info) = self.info.clone() else {
            return;
        };
        if let Err(error) = open_download(&info.download_url) {
            self.error = Some(error);
            cx.notify();
        }
    }
}

impl Render for UpdatePrompt {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(info) = self.info.clone() else {
            return div().into_any_element();
        };
        div()
            .id("update-prompt")
            .absolute()
            .bottom(px(16.0))
            .right(px(16.0))
            .w(px(380.0))
            .flex()
            .flex_col()
            .gap_2()
            .p_3()
            .bg(cx.theme().background)
            .border_1()
            .border_color(cx.theme().border)
            .rounded_md()
            .child(
                div()
                    .font_weight(FontWeight::BOLD)
                    .child("Доступна новая версия"),
            )
            .child(selectable_text(
                "update-prompt-description",
                format!(
                "Версия {} новее установленной. Нажмите «Скачать», чтобы открыть загрузку или страницу релиза.",
                    info.version
                ),
            ))
            .when_some(self.error.clone(), |prompt, error| {
                prompt.child(selectable_message(
                    "update-prompt-error",
                    error,
                    cx.theme().danger,
                ))
            })
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap_2()
                    .child(
                        Button::new("update-prompt-later")
                            .secondary()
                            .label("Позже")
                            .on_click(cx.listener(|prompt, _, _, cx| prompt.dismiss(cx))),
                    )
                    .child(
                        Button::new("update-prompt-download")
                            .primary()
                            .label("Скачать")
                            .on_click(cx.listener(|prompt, _, _, cx| prompt.download(cx))),
                    ),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::{
        browser_command, is_supported_download_url, parse_release_payload, parse_version,
        ManualUpdateState, UpdateAvailabilityPreference, UpdateCheck, UpdateInfo,
        RELEASES_PAGE_URL, SETTINGS_KEY,
    };

    #[test]
    fn update_setting_defaults_to_disabled() {
        let preference = UpdateAvailabilityPreference::from_setting(None);
        assert!(!preference.enabled);
        assert!(preference.error.is_none());
    }

    #[test]
    fn update_setting_values_select_the_mode() {
        let enabled = UpdateAvailabilityPreference::from_setting(Some("true"));
        assert!(enabled.enabled);
        assert!(enabled.error.is_none());
        assert_eq!(
            UpdateAvailabilityPreference {
                enabled: true,
                error: None
            }
            .setting_value(),
            "true"
        );
        assert!(!UpdateAvailabilityPreference::from_setting(Some("false")).enabled);
        assert_eq!(SETTINGS_KEY, "check_updates");
    }

    #[test]
    fn invalid_update_setting_falls_back_to_disabled() {
        let preference = UpdateAvailabilityPreference::from_setting(Some("unknown"));
        assert!(!preference.enabled);
        let error = preference.error.expect("invalid value should be reported");
        assert!(
            error.contains("проверка отключена"),
            "unexpected error: {error}"
        );
    }

    #[test]
    fn version_tags_accept_a_leading_v() {
        assert_eq!(
            parse_version("v0.0.10").unwrap().to_string(),
            parse_version("0.0.10").unwrap().to_string()
        );
        assert!(parse_version("not-a-version").is_err());
    }

    #[test]
    fn newer_release_prefers_windows_installer() {
        let body = r#"{
            "tag_name": "v0.2.0",
            "html_url": "https://github.com/LikeKugi/finance-app/releases/tag/v0.2.0",
            "draft": false,
            "prerelease": false,
            "assets": [
                {"name": "source.zip", "browser_download_url": "https://github.com/source.zip"},
                {"name": "finance-app.exe", "browser_download_url": "https://github.com/LikeKugi/finance-app/releases/download/v0.2.0/FinanceApp.exe"}
            ]
        }"#;
        let check = parse_release_payload(body, "0.1.9", "windows", "x86_64")
            .expect("payload should parse");
        assert_eq!(
            check,
            UpdateCheck::Newer(super::UpdateInfo {
                version: "0.2.0".to_owned(),
                download_url: "https://github.com/LikeKugi/finance-app/releases/download/v0.2.0/FinanceApp.exe".to_owned(),
            })
        );
    }

    #[test]
    fn older_or_equal_release_does_not_offer_download() {
        let body = r#"{
            "tag_name": "v0.1.0",
            "html_url": "https://github.com/LikeKugi/finance-app/releases/tag/v0.1.0",
            "draft": false,
            "prerelease": false,
            "assets": []
        }"#;
        assert_eq!(
            parse_release_payload(body, "0.1.0", "windows", "x86_64").unwrap(),
            UpdateCheck::Current
        );
        assert_eq!(
            parse_release_payload(body, "0.2.0", "windows", "x86_64").unwrap(),
            UpdateCheck::Current
        );
    }

    #[test]
    fn broken_payload_is_an_error() {
        assert!(parse_release_payload("not json", "0.1.0", "macos", "aarch64").is_err());
        assert!(parse_release_payload(
            r#"{"html_url":"https://github.com/x"}"#,
            "0.1.0",
            "macos",
            "aarch64"
        )
        .is_err());
    }

    #[test]
    fn release_assets_match_operating_system_and_architecture() {
        let body = r#"{
          "tag_name":"v0.2.0", "draft":false, "prerelease":false,
          "html_url":"https://github.com/LikeKugi/finance-app/releases/tag/v0.2.0",
          "assets":[
            {"name":"finance-app.exe", "browser_download_url":"https://github.com/windows.exe"},
            {"name":"finance-app-macos-arm64.zip", "browser_download_url":"https://github.com/arm.zip"},
            {"name":"finance-app-macos-x86_64.zip", "browser_download_url":"https://github.com/intel.zip"}
          ]
        }"#;
        for (os, arch, url) in [
            ("windows", "x86_64", "https://github.com/windows.exe"),
            ("macos", "aarch64", "https://github.com/arm.zip"),
            ("macos", "x86_64", "https://github.com/intel.zip"),
            (
                "linux",
                "x86_64",
                "https://github.com/LikeKugi/finance-app/releases/tag/v0.2.0",
            ),
            (
                "windows",
                "aarch64",
                "https://github.com/LikeKugi/finance-app/releases/tag/v0.2.0",
            ),
        ] {
            assert_eq!(
                parse_release_payload(body, "0.1.0", os, arch).unwrap(),
                UpdateCheck::Newer(UpdateInfo {
                    version: "0.2.0".to_owned(),
                    download_url: url.to_owned(),
                }),
                "{os}/{arch}"
            );
        }
    }

    #[test]
    fn missing_or_untrusted_matching_asset_falls_back_to_release_page() {
        let body = r#"{"tag_name":"v0.2.0", "html_url":"https://github.com/project/releases/tag/v0.2.0", "assets":[
          {"name":"finance-app-macos-arm64.zip", "browser_download_url":"https://example.com/arm.zip"},
          {"name":"finance-app.exe", "browser_download_url":"https://github.com/windows.exe"}
        ]}"#;
        assert_eq!(
            parse_release_payload(body, "0.1.0", "macos", "aarch64").unwrap(),
            UpdateCheck::Newer(UpdateInfo {
                version: "0.2.0".to_owned(),
                download_url: "https://github.com/project/releases/tag/v0.2.0".to_owned(),
            })
        );
    }

    #[test]
    fn manual_check_maps_each_result_to_a_visible_state() {
        let info = UpdateInfo {
            version: "0.2.0".to_owned(),
            download_url: RELEASES_PAGE_URL.to_owned(),
        };
        assert_eq!(
            ManualUpdateState::from_result(Ok(UpdateCheck::Current)),
            ManualUpdateState::Current
        );
        assert_eq!(
            ManualUpdateState::from_result(Ok(UpdateCheck::Newer(info.clone()))),
            ManualUpdateState::Newer(info)
        );
        assert_eq!(
            ManualUpdateState::from_result(Err("нет сети".to_owned())),
            ManualUpdateState::Error("нет сети".to_owned())
        );
        assert_eq!(
            ManualUpdateState::from_result(Ok(UpdateCheck::Unavailable("ошибка".to_owned()))),
            ManualUpdateState::Error("ошибка".to_owned())
        );
    }

    #[test]
    fn prerelease_is_not_offered_as_a_stable_update() {
        let body = r#"{"tag_name":"v0.2.0-beta", "prerelease":true}"#;
        assert!(matches!(
            parse_release_payload(body, "0.1.0", "windows", "x86_64"),
            Ok(UpdateCheck::Unavailable(_))
        ));
    }

    #[test]
    fn browser_command_accepts_only_github_urls() {
        assert!(is_supported_download_url(RELEASES_PAGE_URL));
        assert!(!is_supported_download_url(
            "https://example.com/malware.exe"
        ));
        assert!(browser_command(RELEASES_PAGE_URL).is_ok());
        assert!(browser_command("https://example.com/malware.exe").is_err());
    }

    #[test]
    fn releases_page_browser_command_targets_project_releases() {
        let (_, arguments) = browser_command(RELEASES_PAGE_URL).expect("GitHub URL is supported");
        assert_eq!(
            arguments.last().map(String::as_str),
            Some("https://github.com/LikeKugi/finance-app/releases")
        );
    }
}
