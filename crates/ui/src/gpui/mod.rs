//! Интерфейс на `gpui-kit`: оболочка с вкладками и страницы.

mod analysis;
mod analysis_details;
mod comparison;
mod comparison_filters;
mod directories;
mod export;
mod helpers;
mod home;
mod payment_documents;
mod prices;
mod quick_forms;
mod savings;
mod selectable;
mod settings;
mod shell;
mod support;
mod templates;
mod transactions;
mod transfers;
mod update;

pub use shell::run;
