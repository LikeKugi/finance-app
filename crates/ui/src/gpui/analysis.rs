//! Страница «Анализ» на `gpui-kit`: фильтры применяются явно, отчёт читается
//! в фоне отдельным соединением, а устаревшие результаты отбрасываются.
//! Денежные расчёты выполняются в `finance-core` и `finance-db`.

use std::path::PathBuf;
use std::rc::Rc;

use chrono::{Local, NaiveDate};
use finance_core::{
    summarize_analysis, summarize_transaction_balance, AnalysisSummary, Category, Currency,
    PaymentDocumentFilter, TransactionAmount, TransactionBalance, TransactionBalanceError,
    TransactionKind,
};
use finance_db::Database;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::calendar::Date;
use gpui_kit::component::date_picker::{DatePicker, DatePickerEvent, DatePickerState};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::select::{Select, SelectEvent, SelectItem, SelectState};
use gpui_kit::component::tab::{Tab, TabBar};
use gpui_kit::component::tooltip::Tooltip as ComponentTooltip;
use gpui_kit::component::{ActiveTheme as _, Disableable as _, IconName, IndexPath, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::prelude::StatefulInteractiveElement;
use gpui_kit::*;

use super::analysis_details::DetailedAnalysisPage;
use super::comparison::ComparisonPage;
use super::export::{
    render_export_notice, spawn_export, ExportFormState, ExportHost, ExportNotice,
};
use super::helpers::{format_currency, DATE_FORMAT};
use super::selectable::{selectable_message, selectable_text};
use super::support::collect_category_descendants;
use finance_export::{ExportFormat, Table};

const NONE_LABEL: &str = "Все";
const DASHBOARD_CATEGORY_LIMIT: usize = 5;

const FOOTER_NOTE: &str = "Обязательные расходы входят в общую сумму расходов и определяются текущим признаком категории. Доли рассчитаны внутри каждой валюты. В подробном анализе используются отдельные фильтры.";
const FOOTER_BALANCE_WARNING: &str = "Сальдо отражает только доходы и расходы, а не остатки на счетах. Переводы между своими счетами в него не входят. RUB и USD не пересчитываются.";

type Choice = Entity<SelectState<Vec<SharedString>>>;
type CategoryChoice = Entity<SelectState<Vec<CategoryFilterItem>>>;

const INCOME_CATEGORY_FILTER_ITEM_ID: &str = "analysis-income-category-filter-item";
const EXPENSE_CATEGORY_FILTER_ITEM_ID: &str = "analysis-expense-category-filter-item";

#[derive(Clone)]
struct CategoryFilterItem {
    id: usize,
    label: String,
    item_id: &'static str,
}

impl SelectItem for CategoryFilterItem {
    type Value = String;

    fn title(&self) -> SharedString {
        self.label.clone().into()
    }

    fn value(&self) -> &Self::Value {
        &self.label
    }

    fn render(&self, _window: &mut Window, _cx: &mut App) -> impl IntoElement {
        let tooltip = self.label.clone();
        div()
            .id((self.item_id, self.id))
            .w_full()
            .tooltip(move |window, cx| ComponentTooltip::new(tooltip.clone()).build(window, cx))
            .child(self.label.clone())
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum AnalysisSection {
    General,
    Income,
    Expense,
    Comparison,
}

impl AnalysisSection {
    const ALL: [Self; 4] = [Self::General, Self::Expense, Self::Income, Self::Comparison];

    const fn title(self) -> &'static str {
        match self {
            Self::General => "Общая аналитика",
            Self::Income => "Аналитика доходов",
            Self::Expense => "Аналитика расходов",
            Self::Comparison => "Сравнение",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct AnalysisFilters {
    from: Option<NaiveDate>,
    to: Option<NaiveDate>,
    income_category_id: Option<i64>,
    expense_category_id: Option<i64>,
}

#[derive(Debug, PartialEq, Eq)]
struct ParsedFilters {
    from: Option<NaiveDate>,
    to: Option<NaiveDate>,
    income_category_id: Option<i64>,
    expense_category_id: Option<i64>,
}

fn parse_filters(filters: &AnalysisFilters) -> Result<ParsedFilters, String> {
    let from = filters.from;
    let to = filters.to;
    if matches!((from, to), (Some(from), Some(to)) if from > to) {
        return Err("Начало периода не может быть позже его окончания".to_owned());
    }
    Ok(ParsedFilters {
        from,
        to,
        income_category_id: filters.income_category_id,
        expense_category_id: filters.expense_category_id,
    })
}

fn selected_date(state: &DatePickerState) -> Option<NaiveDate> {
    match state.date() {
        Date::Single(date) => date,
        Date::Range(_, _) => None,
    }
}

/// Состояние запросов: номер поколения защищает от записи устаревших результатов.
#[derive(Default)]
struct RequestTracker {
    generation: u64,
    applied: Option<AnalysisFilters>,
    loading: bool,
    report: Option<(AnalysisFilters, AnalysisSummary)>,
    error: Option<(AnalysisFilters, String)>,
}

impl RequestTracker {
    /// Начинает новый запрос и возвращает его поколение.
    fn start(&mut self, filters: AnalysisFilters) -> u64 {
        self.generation = self.generation.wrapping_add(1);
        self.applied = Some(filters);
        self.loading = true;
        self.error = None;
        self.generation
    }

    /// Принимает результат, только если он относится к актуальному запросу.
    fn accept(
        &mut self,
        generation: u64,
        filters: AnalysisFilters,
        result: Result<AnalysisSummary, String>,
    ) -> bool {
        if generation != self.generation || self.applied.as_ref() != Some(&filters) {
            return false;
        }
        self.loading = false;
        match result {
            Ok(summary) => self.report = Some((filters, summary)),
            Err(error) => self.error = Some((filters, error)),
        }
        true
    }

    fn current_error(&self) -> Option<&str> {
        let applied = self.applied.as_ref()?;
        self.error
            .as_ref()
            .filter(|(filters, _)| filters == applied)
            .map(|(_, message)| message.as_str())
    }

    fn current_report(&self) -> Option<&AnalysisSummary> {
        let applied = self.applied.as_ref()?;
        if self.current_error().is_some() {
            return None;
        }
        self.report
            .as_ref()
            .filter(|(filters, _)| filters == applied)
            .map(|(_, summary)| summary)
    }
}

/// Выбор категории с фиксированным списком «Все» + дерево категорий.
struct CategoryPicker {
    categories: Vec<Category>,
    ids: Vec<i64>,
    labels: Vec<String>,
    selected: Option<i64>,
    select: CategoryChoice,
}

impl CategoryPicker {
    fn labels_for(categories: &[Category]) -> (Vec<i64>, Vec<String>) {
        let tree = category_tree_labels(categories);
        let ids = tree.iter().map(|(id, _)| *id).collect();
        let labels = std::iter::once(NONE_LABEL.to_owned())
            .chain(tree.into_iter().map(|(_, label)| label))
            .collect();
        (ids, labels)
    }

    fn handle_confirm(&mut self, value: &Option<String>) {
        self.selected = value
            .as_ref()
            .and_then(|label| self.labels.iter().position(|item| item == label))
            .and_then(|position| position.checked_sub(1))
            .and_then(|position| self.ids.get(position).copied());
    }
}

pub(crate) struct AnalysisPage {
    database: Rc<Database>,
    database_path: Result<PathBuf, String>,
    section: AnalysisSection,
    income_details: Entity<DetailedAnalysisPage>,
    expense_details: Entity<DetailedAnalysisPage>,
    comparison: Entity<ComparisonPage>,
    from: Entity<DatePickerState>,
    to: Entity<DatePickerState>,
    period_select: Choice,
    income: CategoryPicker,
    expense: CategoryPicker,
    tracker: RequestTracker,
    message: Option<String>,
    export_form: Option<ExportFormState>,
    export_notice: Option<ExportNotice>,
    _subscriptions: Vec<Subscription>,
}

fn choice(items: Vec<String>, window: &mut Window, cx: &mut Context<AnalysisPage>) -> Choice {
    let items: Vec<SharedString> = items.into_iter().map(SharedString::from).collect();
    cx.new(|cx| SelectState::new(items, Some(IndexPath::default().row(0)), window, cx))
}

fn category_choice(
    items: Vec<String>,
    item_id: &'static str,
    window: &mut Window,
    cx: &mut Context<AnalysisPage>,
) -> CategoryChoice {
    let items: Vec<CategoryFilterItem> = items
        .into_iter()
        .enumerate()
        .map(|(id, label)| CategoryFilterItem { id, label, item_id })
        .collect();
    cx.new(|cx| SelectState::new(items, Some(IndexPath::default().row(0)), window, cx))
}

impl AnalysisPage {
    pub(crate) fn new(database: Rc<Database>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let database_path = match database.path() {
            Some(path) if !path.is_empty() => Ok(PathBuf::from(path)),
            _ => Err("Для анализа требуется путь к локальной базе данных.".to_owned()),
        };
        let from = cx.new(|cx| DatePickerState::new(window, cx).date_format(DATE_FORMAT));
        let to = cx.new(|cx| DatePickerState::new(window, cx).date_format(DATE_FORMAT));
        let period_labels = super::support::DatePeriod::ALL
            .into_iter()
            .map(|(_, name)| name.to_owned())
            .collect();
        let period_select = choice(period_labels, window, cx);
        let income_select = category_choice(
            vec![NONE_LABEL.to_owned()],
            INCOME_CATEGORY_FILTER_ITEM_ID,
            window,
            cx,
        );
        let expense_select = category_choice(
            vec![NONE_LABEL.to_owned()],
            EXPENSE_CATEGORY_FILTER_ITEM_ID,
            window,
            cx,
        );

        let mut subscriptions = Vec::new();
        for date_picker in [&from, &to] {
            subscriptions.push(cx.subscribe_in(
                date_picker,
                window,
                |_, _, _: &DatePickerEvent, _, cx| cx.notify(),
            ));
        }
        subscriptions.push(cx.subscribe_in(
            &period_select,
            window,
            |this: &mut Self, _, event: &SelectEvent<Vec<SharedString>>, window, cx| {
                let SelectEvent::Confirm(Some(label)) = event else {
                    return;
                };
                if let Some((period, _)) = super::support::DatePeriod::ALL
                    .into_iter()
                    .find(|(_, name)| *name == label.as_ref())
                {
                    this.set_period(period, window, cx);
                }
            },
        ));
        subscriptions.push(cx.subscribe_in(
            &income_select,
            window,
            |this: &mut Self, _, event: &SelectEvent<Vec<CategoryFilterItem>>, _, cx| {
                let SelectEvent::Confirm(value) = event;
                this.income.handle_confirm(value);
                cx.notify();
            },
        ));
        subscriptions.push(cx.subscribe_in(
            &expense_select,
            window,
            |this: &mut Self, _, event: &SelectEvent<Vec<CategoryFilterItem>>, _, cx| {
                let SelectEvent::Confirm(value) = event;
                this.expense.handle_confirm(value);
                cx.notify();
            },
        ));

        let picker = |select: CategoryChoice| CategoryPicker {
            categories: Vec::new(),
            ids: Vec::new(),
            labels: vec![NONE_LABEL.to_owned()],
            selected: None,
            select,
        };
        let income_details = cx.new(|cx| {
            DetailedAnalysisPage::new(TransactionKind::Income, database.clone(), window, cx)
        });
        let expense_details = cx.new(|cx| {
            DetailedAnalysisPage::new(TransactionKind::Expense, database.clone(), window, cx)
        });
        let comparison = cx.new(|cx| ComparisonPage::new(database.clone(), window, cx));
        let mut page = Self {
            database,
            database_path,
            section: AnalysisSection::Comparison,
            income_details,
            expense_details,
            comparison,
            from,
            to,
            period_select,
            income: picker(income_select),
            expense: picker(expense_select),
            tracker: RequestTracker::default(),
            message: None,
            export_form: None,
            export_notice: None,
            _subscriptions: subscriptions,
        };
        page.reload(window, cx);
        page
    }

    /// Обновляет списки категорий и перечитывает отчёт по текущим фильтрам.
    pub(crate) fn reload(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.message = None;
        for kind in [TransactionKind::Income, TransactionKind::Expense] {
            match finance_db::list_categories(&self.database, kind, true) {
                Ok(categories) => {
                    let item_id = match kind {
                        TransactionKind::Income => INCOME_CATEGORY_FILTER_ITEM_ID,
                        TransactionKind::Expense => EXPENSE_CATEGORY_FILTER_ITEM_ID,
                    };
                    let picker = match kind {
                        TransactionKind::Income => &mut self.income,
                        TransactionKind::Expense => &mut self.expense,
                    };
                    let (ids, labels) = CategoryPicker::labels_for(&categories);
                    // Удалённая категория сбрасывается на «Все».
                    if picker.selected.is_some_and(|id| !ids.contains(&id)) {
                        picker.selected = None;
                    }
                    let row = picker
                        .selected
                        .and_then(|id| ids.iter().position(|candidate| *candidate == id))
                        .map_or(0, |position| position + 1);
                    picker.categories = categories;
                    picker.ids = ids;
                    picker.labels = labels.clone();
                    let items: Vec<CategoryFilterItem> = labels
                        .into_iter()
                        .enumerate()
                        .map(|(id, label)| CategoryFilterItem { id, label, item_id })
                        .collect();
                    picker.select.update(cx, |state, cx| {
                        state.set_items(items, window, cx);
                        state.set_selected_index(Some(IndexPath::default().row(row)), window, cx);
                    });
                }
                Err(error) => {
                    self.message = Some(error.to_string());
                }
            }
        }
        self.income_details
            .update(cx, |page, cx| page.reload(window, cx));
        self.expense_details
            .update(cx, |page, cx| page.reload(window, cx));
        self.comparison
            .update(cx, |page, cx| page.reload(window, cx));
        self.apply_pending_filters(cx);
    }

    fn filters(&self, cx: &App) -> AnalysisFilters {
        AnalysisFilters {
            from: selected_date(self.from.read(cx)),
            to: selected_date(self.to.read(cx)),
            income_category_id: self.income.selected,
            expense_category_id: self.expense.selected,
        }
    }

    fn has_active_filters(&self, cx: &App) -> bool {
        let filters = self.filters(cx);
        filters.from.is_some()
            || filters.to.is_some()
            || filters.income_category_id.is_some()
            || filters.expense_category_id.is_some()
    }

    fn set_period(
        &mut self,
        period: super::support::DatePeriod,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(range) = super::support::date_period_range(period, Local::now().date_naive())
        else {
            return;
        };
        let (from, to) = match range {
            super::support::DatePeriodRange::Unbounded => (None, None),
            super::support::DatePeriodRange::Bounded(from, to) => (Some(from), Some(to)),
        };
        self.from.update(cx, |state, cx| {
            state.set_date(Date::Single(from), window, cx)
        });
        self.to
            .update(cx, |state, cx| state.set_date(Date::Single(to), window, cx));
        cx.notify();
    }

    fn apply_pending_filters(&mut self, cx: &mut Context<Self>) {
        let filters = self.filters(cx);
        let generation = self.tracker.start(filters.clone());
        cx.notify();

        let parsed = match parse_filters(&filters) {
            Ok(parsed) => parsed,
            Err(error) => {
                self.tracker.accept(generation, filters, Err(error));
                return;
            }
        };
        let path = match &self.database_path {
            Ok(path) => path.clone(),
            Err(error) => {
                let error = error.clone();
                self.tracker.accept(generation, filters, Err(error));
                return;
            }
        };
        let task = cx.background_executor().spawn(async move {
            let ParsedFilters {
                from,
                to,
                income_category_id,
                expense_category_id,
            } = parsed;
            finance_db::load_analysis_transactions_by_category(
                &path,
                from,
                to,
                income_category_id,
                expense_category_id,
            )
            .map_err(|error| error.to_string())
            .and_then(|transactions| {
                summarize_analysis(&transactions)
                    .map(prepare_dashboard)
                    .map_err(|error| error.to_string())
            })
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |page, cx| {
                if page.tracker.accept(generation, filters, result) {
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn reset_filters(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        for date_picker in [&self.from, &self.to] {
            date_picker.update(cx, |state, cx| {
                state.set_date(Date::Single(None), window, cx)
            });
        }
        self.period_select.update(cx, |state, cx| {
            state.set_selected_index(Some(IndexPath::default().row(0)), window, cx)
        });
        for picker in [&mut self.income, &mut self.expense] {
            picker.selected = None;
            picker.select.update(cx, |state, cx| {
                state.set_selected_index(Some(IndexPath::default().row(0)), window, cx)
            });
        }
        self.apply_pending_filters(cx);
    }

    fn clear_date(&mut self, to: bool, window: &mut Window, cx: &mut Context<Self>) {
        let date_picker = if to { &self.to } else { &self.from };
        date_picker.update(cx, |state, cx| {
            state.set_date(Date::Single(None), window, cx)
        });
        self.apply_pending_filters(cx);
    }

    fn clear_category(&mut self, income: bool, window: &mut Window, cx: &mut Context<Self>) {
        let picker = if income {
            &mut self.income
        } else {
            &mut self.expense
        };
        picker.selected = None;
        picker.select.update(cx, |state, cx| {
            state.set_selected_index(Some(IndexPath::default().row(0)), window, cx)
        });
        self.apply_pending_filters(cx);
    }

    // ---- отрисовка ----

    fn clear_button(
        id: &'static str,
        tooltip: &'static str,
        cx: &mut Context<Self>,
        on_click: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) -> Button {
        Button::new(id)
            .compact()
            .small()
            .label("×")
            .tooltip(tooltip)
            .on_click(cx.listener(move |page, _, window, cx| on_click(page, window, cx)))
    }

    fn render_filters(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let active = self.has_active_filters(cx);
        let from_set = selected_date(self.from.read(cx)).is_some();
        let to_set = selected_date(self.to.read(cx)).is_some();
        let income_set = self.income.selected.is_some();
        let expense_set = self.expense.selected.is_some();
        // Подпись над полем; кнопка «×» справа от подписи, если фильтр задан.
        let filter =
            |label: &'static str, width: f32, clear: Option<AnyElement>, control: AnyElement| {
                div()
                    .w(px(width))
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .h(px(18.0))
                            .child(div().text_size(px(12.0)).child(label))
                            .children(clear),
                    )
                    .child(control)
            };
        let clear = |element: Button| element.into_any_element();
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_start()
                    .gap_2()
                    .child(filter(
                        "Период (шаблон)",
                        140.0,
                        None,
                        Select::new(&self.period_select)
                            .placeholder("Период")
                            .small()
                            .into_any_element(),
                    ))
                    .child(filter(
                        "С",
                        150.0,
                        from_set.then(|| {
                            clear(Self::clear_button(
                                "analysis-clear-from",
                                "Очистить начальную дату",
                                cx,
                                |page, window, cx| page.clear_date(false, window, cx),
                            ))
                        }),
                        DatePicker::new(&self.from)
                            .placeholder("Выбрать дату")
                            .small()
                            .into_any_element(),
                    ))
                    .child(filter(
                        "По",
                        150.0,
                        to_set.then(|| {
                            clear(Self::clear_button(
                                "analysis-clear-to",
                                "Очистить конечную дату",
                                cx,
                                |page, window, cx| page.clear_date(true, window, cx),
                            ))
                        }),
                        DatePicker::new(&self.to)
                            .placeholder("Выбрать дату")
                            .small()
                            .into_any_element(),
                    ))
                    .child(filter(
                        "Категория расходов",
                        260.0,
                        expense_set.then(|| {
                            clear(Self::clear_button(
                                "analysis-clear-expense",
                                "Очистить категорию расходов",
                                cx,
                                |page, window, cx| page.clear_category(false, window, cx),
                            ))
                        }),
                        div()
                            .id("expense-category-select")
                            .child(
                                Select::new(&self.expense.select)
                                    .placeholder(NONE_LABEL)
                                    .small(),
                            )
                            .when_some(
                                self.expense
                                    .select
                                    .read(cx)
                                    .selected_index(cx)
                                    .map(|ix| ix.row)
                                    .and_then(|row| self.expense.labels.get(row).cloned())
                                    .filter(|label| label != NONE_LABEL),
                                |el, tooltip| {
                                    el.tooltip(move |window, cx| {
                                        ComponentTooltip::new(tooltip.clone()).build(window, cx)
                                    })
                                },
                            )
                            .into_any_element(),
                    ))
                    .child(filter(
                        "Категория доходов",
                        260.0,
                        income_set.then(|| {
                            clear(Self::clear_button(
                                "analysis-clear-income",
                                "Очистить категорию доходов",
                                cx,
                                |page, window, cx| page.clear_category(true, window, cx),
                            ))
                        }),
                        div()
                            .id("income-category-select")
                            .child(
                                Select::new(&self.income.select)
                                    .placeholder(NONE_LABEL)
                                    .small(),
                            )
                            .when_some(
                                self.income
                                    .select
                                    .read(cx)
                                    .selected_index(cx)
                                    .map(|ix| ix.row)
                                    .and_then(|row| self.income.labels.get(row).cloned())
                                    .filter(|label| label != NONE_LABEL),
                                |el, tooltip| {
                                    el.tooltip(move |window, cx| {
                                        ComponentTooltip::new(tooltip.clone()).build(window, cx)
                                    })
                                },
                            )
                            .into_any_element(),
                    )),
            )
            .child(
                div()
                    .text_size(px(12.0))
                    .child("Выбранная категория и все её подкатегории учитываются в итогах."),
            )
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap_2()
                    .child(
                        Button::new("analysis-apply")
                            .primary()
                            .small()
                            .label("Применить")
                            .on_click(cx.listener(|page, _, _, cx| page.apply_pending_filters(cx))),
                    )
                    .child(
                        Button::new("analysis-reset")
                            .small()
                            .label("Сбросить фильтры")
                            .disabled(!active)
                            .on_click(
                                cx.listener(|page, _, window, cx| page.reset_filters(window, cx)),
                            ),
                    ),
            )
    }

    fn render_dashboard(&self, summary: &AnalysisSummary, cx: &mut Context<Self>) -> Div {
        let border = cx.theme().border;
        let muted = cx.theme().muted_foreground;
        let danger = cx.theme().danger;
        let success = cx.theme().success;
        let mut dashboard = div().flex().flex_col().gap_4();
        if summary.totals.is_empty() {
            return dashboard.child(selectable_text(
                "analysis-empty-period",
                "За выбранный период операций нет.",
            ));
        }
        match dashboard_balances(summary) {
            Err(error) => {
                return dashboard.child(selectable_message(
                    "analysis-balance-error",
                    format!("Не удалось рассчитать сальдо: {error}"),
                    danger,
                ))
            }
            Ok(balances) => {
                for balance in balances {
                    let currency = balance.currency;
                    let expense = summary.totals.iter().find(|total| {
                        total.kind == TransactionKind::Expense && total.currency == currency
                    });
                    let income = summary.totals.iter().find(|total| {
                        total.kind == TransactionKind::Income && total.currency == currency
                    });
                    let regular = expense.and_then(|total| total.regular.as_ref());
                    let card = |card_id: usize,
                                title: &'static str,
                                amount: rust_decimal::Decimal,
                                detail: String,
                                color: Hsla| {
                        div()
                            .flex_1()
                            .min_w_0()
                            .rounded_md()
                            .border_1()
                            .border_color(border)
                            .p_3()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(div().text_sm().text_color(muted).child(title))
                            .child(
                                div()
                                    .text_xl()
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(color)
                                    .child(selectable_text(
                                        (
                                            "dashboard-card",
                                            card_id + if currency == Currency::Usd { 4 } else { 0 },
                                        ),
                                        format!(
                                            "{} {}",
                                            format_currency(&amount, 2),
                                            currency.code()
                                        ),
                                    )),
                            )
                            .child(div().text_sm().text_color(muted).child(detail))
                    };
                    let cards = div()
                        .flex()
                        .gap_3()
                        .child(card(
                            0,
                            "Расходы",
                            balance.expenses,
                            format!(
                                "Операций: {}",
                                expense.map_or(0, |total| total.transaction_count)
                            ),
                            danger,
                        ))
                        .child(card(
                            1,
                            "Обязательные расходы",
                            regular.map_or(rust_decimal::Decimal::ZERO, |value| value.amount),
                            regular.map_or_else(
                                || "Операций: 0".to_owned(),
                                |value| {
                                    format!(
                                        "Операций: {} · {}% расходов",
                                        value.transaction_count,
                                        value.share_percent.round_dp(2)
                                    )
                                },
                            ),
                            danger,
                        ))
                        .child(card(
                            2,
                            "Доходы",
                            balance.income,
                            format!(
                                "Операций: {}",
                                income.map_or(0, |total| total.transaction_count)
                            ),
                            success,
                        ))
                        .child(card(
                            3,
                            "Сальдо",
                            balance.balance,
                            "Доходы минус расходы".to_owned(),
                            if balance.balance.is_sign_negative() {
                                danger
                            } else {
                                success
                            },
                        ));
                    let mut groups = div().flex().gap_3();
                    for kind in [TransactionKind::Expense, TransactionKind::Income] {
                        let section = if kind == TransactionKind::Expense {
                            AnalysisSection::Expense
                        } else {
                            AnalysisSection::Income
                        };
                        let label = if kind == TransactionKind::Expense {
                            "Расходы по категориям"
                        } else {
                            "Доходы по категориям"
                        };
                        let rows: Vec<_> = summary
                            .categories
                            .iter()
                            .filter(|row| row.kind == kind && row.currency == currency)
                            .collect();
                        let mut group = div()
                            .flex_1()
                            .min_w_0()
                            .rounded_md()
                            .border_1()
                            .border_color(border)
                            .p_3()
                            .flex()
                            .flex_col()
                            .gap_2()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .gap_2()
                                    .child(div().font_weight(FontWeight::BOLD).child(label))
                                    .child(
                                        Button::new((
                                            "dashboard-details",
                                            (currency == Currency::Usd) as usize * 2
                                                + (kind == TransactionKind::Income) as usize,
                                        ))
                                        .small()
                                        .label("Подробнее")
                                        .tooltip("Подробный анализ использует отдельные фильтры")
                                        .on_click(
                                            cx.listener(move |page, _, _, cx| {
                                                page.section = section;
                                                cx.notify();
                                            }),
                                        ),
                                    ),
                            );
                        if rows.is_empty() {
                            group = group
                                .child(div().text_sm().text_color(muted).child("Операций нет"));
                        } else {
                            group = group.child(
                                div()
                                    .text_sm()
                                    .text_color(muted)
                                    .child("Крупнейшие категории за период"),
                            );
                            for row in rows {
                                let label = if kind == TransactionKind::Expense && row.is_regular {
                                    format!("{} · регулярная", row.category_name)
                                } else {
                                    row.category_name.clone()
                                };
                                let amount = format!(
                                    "{} {} · {}%",
                                    format_currency(&row.amount, 2),
                                    currency.code(),
                                    row.share_percent.round_dp(2)
                                );
                                group = group.child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .justify_between()
                                        .gap_2()
                                        .child(div().flex_1().min_w_0().child(selectable_text(
                                            format!(
                                                "dashboard-category-{:?}-{:?}-{}",
                                                kind, currency, row.category_id
                                            ),
                                            label,
                                        )))
                                        .child(div().flex_none().child(selectable_text(
                                            format!(
                                                "dashboard-category-amount-{:?}-{:?}-{}",
                                                kind, currency, row.category_id
                                            ),
                                            amount,
                                        ))),
                                );
                            }
                        }
                        groups = groups.child(group);
                    }
                    dashboard = dashboard.child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_3()
                            .child(
                                div()
                                    .text_lg()
                                    .font_weight(FontWeight::BOLD)
                                    .child(currency.code()),
                            )
                            .child(cards)
                            .child(groups),
                    );
                }
            }
        }
        dashboard
    }
}

impl ExportHost for AnalysisPage {
    fn export_form(&mut self) -> &mut Option<ExportFormState> {
        &mut self.export_form
    }

    fn export_notice_mut(&mut self) -> &mut Option<ExportNotice> {
        &mut self.export_notice
    }

    fn export_adjacent_label(&self) -> Option<&'static str> {
        Some("Экспорт доходов и расходов за тот же период на соседние листы этого же файла")
    }

    fn run_export(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        let Some(form) = self.export_form.take() else {
            return;
        };
        let format = if form.format_xlsx {
            ExportFormat::Xlsx
        } else {
            ExportFormat::Csv
        };
        let Some(summary) = self.tracker.current_report().cloned() else {
            self.set_export_notice(
                ExportNotice::failure(
                    "Нет данных для экспорта: дождитесь загрузки отчёта «Общая аналитика».",
                ),
                cx,
            );
            return;
        };
        let mut tables: Vec<Table> = vec![finance_export::analysis_table(&summary)];
        if form.format_xlsx && form.adjacent {
            let from = selected_date(self.from.read(cx));
            let to = selected_date(self.to.read(cx));
            let income_categories = self
                .income
                .selected
                .map(|id| collect_category_descendants(&self.income.categories, id));
            let expense_categories = self
                .expense
                .selected
                .map(|id| collect_category_descendants(&self.expense.categories, id));
            for (kind, category_ids) in [
                (TransactionKind::Income, income_categories),
                (TransactionKind::Expense, expense_categories),
            ] {
                match finance_db::list_transactions_filtered(
                    &self.database,
                    kind,
                    from,
                    to,
                    category_ids,
                    None,
                    "",
                    None,
                    PaymentDocumentFilter::All,
                ) {
                    Ok(rows) => tables.push(finance_export::transactions_table(
                        kind.title(),
                        kind,
                        &rows,
                    )),
                    Err(error) => {
                        self.set_export_notice(ExportNotice::failure(error.to_string()), cx);
                        return;
                    }
                }
            }
        }
        spawn_export(cx, "анализ", format, tables);
    }
}

impl AnalysisPage {
    fn open_export_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        super::export::open_export_dialog(self, window, cx);
    }
}

impl Render for AnalysisPage {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let danger = cx.theme().danger;
        let warning = cx.theme().warning;
        let muted = cx.theme().muted_foreground;
        let mut root = div().size_full().flex().flex_col().gap_2().p_3();
        let header = div()
            .flex()
            .w_full()
            .items_center()
            .justify_between()
            .child(
                div()
                    .text_size(px(24.0))
                    .font_weight(FontWeight::BOLD)
                    .child("Анализ"),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        Button::new("export-analysis")
                            .secondary()
                            .large()
                            .label("Экспорт")
                            .on_click(cx.listener(|page, _, window, cx| {
                                page.open_export_dialog(window, cx)
                            })),
                    )
                    .child(
                        Button::new("refresh-analysis")
                            .secondary()
                            .large()
                            .label("Обновить")
                            .icon(IconName::Replace)
                            .on_click(cx.listener(|page, _, window, cx| page.reload(window, cx))),
                    ),
            );
        root = root.child(header);
        let selected = AnalysisSection::ALL
            .iter()
            .position(|section| *section == self.section)
            .unwrap_or(0);
        root = root.child(
            TabBar::new("analysis-sections")
                .selected_index(selected)
                .on_click(cx.listener(|page: &mut Self, index: &usize, _, cx| {
                    if let Some(section) = AnalysisSection::ALL.get(*index) {
                        page.section = *section;
                        page.dismiss_export_notice(cx);
                        cx.notify();
                    }
                }))
                .children(
                    AnalysisSection::ALL
                        .iter()
                        .map(|section| Tab::new().label(section.title())),
                ),
        );
        match self.section {
            AnalysisSection::Income => root.child(self.income_details.clone()),
            AnalysisSection::Expense => root.child(self.expense_details.clone()),
            AnalysisSection::Comparison => root.child(self.comparison.clone()),
            AnalysisSection::General => {
                root = root.child(self.render_filters(cx));
                if let Some(message) = &self.message {
                    root = root.child(selectable_message(
                        "analysis-page-error",
                        message.clone(),
                        danger,
                    ));
                }
                if let Some(notice) = &self.export_notice {
                    root = root.child(render_export_notice("analysis", notice, cx));
                }
                let body = if self.tracker.loading {
                    div()
                        .flex_1()
                        .child("Загружаем операции…")
                        .into_any_element()
                } else if let Some(error) = self.tracker.current_error() {
                    div()
                        .flex_1()
                        .text_color(danger)
                        .child(selectable_text("analysis-load-error", error.to_owned()))
                        .into_any_element()
                } else if let Some(summary) = self.tracker.current_report().cloned() {
                    div()
                        .id("analysis-dashboard-scroll")
                        .flex_1()
                        .min_h_0()
                        .overflow_y_scrollbar()
                        .child(self.render_dashboard(&summary, cx))
                        .into_any_element()
                } else {
                    div().flex_1().into_any_element()
                };
                root = root.child(body);
                root.child(selectable_message(
                    "analysis-footer-note",
                    FOOTER_NOTE,
                    muted,
                ))
                .child(selectable_message(
                    "analysis-footer-balance-warning",
                    FOOTER_BALANCE_WARNING,
                    warning,
                ))
            }
        }
    }
}

fn category_tree_labels(categories: &[Category]) -> Vec<(i64, String)> {
    super::support::category_tree_labels(categories)
}

fn prepare_dashboard(mut summary: AnalysisSummary) -> AnalysisSummary {
    summary.categories.sort_by(|a, b| {
        a.kind
            .cmp(&b.kind)
            .then(a.currency.cmp(&b.currency))
            .then_with(|| b.amount.cmp(&a.amount))
            .then_with(|| a.category_name.cmp(&b.category_name))
            .then(a.category_id.cmp(&b.category_id))
    });
    let mut previous = None;
    let mut count = 0;
    summary.categories.retain(|row| {
        let group = (row.kind, row.currency);
        if previous != Some(group) {
            previous = Some(group);
            count = 0;
        }
        count += 1;
        count <= DASHBOARD_CATEGORY_LIMIT
    });
    summary
}

fn dashboard_balances(
    summary: &AnalysisSummary,
) -> Result<Vec<TransactionBalance>, TransactionBalanceError> {
    let amounts: Vec<_> = summary
        .totals
        .iter()
        .map(|total| TransactionAmount {
            kind: total.kind,
            amount: total.amount,
            currency: total.currency,
        })
        .collect();
    Ok(summarize_transaction_balance(&amounts)?
        .into_iter()
        .filter(|balance| {
            summary
                .totals
                .iter()
                .any(|total| total.currency == balance.currency)
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::{
        dashboard_balances, parse_filters, prepare_dashboard, AnalysisFilters, CategoryFilterItem,
        CategoryPicker, RequestTracker, EXPENSE_CATEGORY_FILTER_ITEM_ID,
        INCOME_CATEGORY_FILTER_ITEM_ID,
    };
    use chrono::NaiveDate;
    use finance_core::{
        summarize_analysis, AnalysisSummary, AnalysisTransaction, Category, Currency,
        TransactionKind,
    };
    use gpui_kit::component::select::SelectItem as _;
    use rust_decimal::Decimal;

    fn filters(from: &str, to: &str, income: Option<i64>, expense: Option<i64>) -> AnalysisFilters {
        AnalysisFilters {
            from: (!from.is_empty())
                .then(|| NaiveDate::parse_from_str(from, super::DATE_FORMAT).unwrap()),
            to: (!to.is_empty())
                .then(|| NaiveDate::parse_from_str(to, super::DATE_FORMAT).unwrap()),
            income_category_id: income,
            expense_category_id: expense,
        }
    }
    fn empty_summary() -> AnalysisSummary {
        AnalysisSummary {
            categories: Vec::new(),
            totals: Vec::new(),
        }
    }

    #[test]
    fn dashboard_keeps_regular_expenses_inside_expense_total_per_currency() {
        let tx = |kind, category_id, amount, currency, is_regular| AnalysisTransaction {
            kind,
            category_id,
            category_name: format!("Категория {category_id}"),
            amount: Decimal::from(amount),
            currency,
            is_regular,
        };
        let summary = prepare_dashboard(
            summarize_analysis(&[
                tx(TransactionKind::Expense, 1, 25, Currency::Rub, true),
                tx(TransactionKind::Expense, 2, 75, Currency::Rub, false),
                tx(TransactionKind::Income, 3, 80, Currency::Rub, false),
                tx(TransactionKind::Expense, 1, 5, Currency::Usd, true),
            ])
            .unwrap(),
        );
        let rub = summary
            .totals
            .iter()
            .find(|total| total.kind == TransactionKind::Expense && total.currency == Currency::Rub)
            .unwrap();
        let regular = rub.regular.as_ref().unwrap();
        assert_eq!(
            (
                rub.amount,
                regular.amount,
                regular.transaction_count,
                regular.share_percent
            ),
            (Decimal::from(100), Decimal::from(25), 1, Decimal::from(25))
        );
        let balances = dashboard_balances(&summary).unwrap();
        assert_eq!(
            (
                balances[0].income,
                balances[0].expenses,
                balances[0].balance
            ),
            (Decimal::from(80), Decimal::from(100), Decimal::from(-20))
        );
        assert_eq!(
            (
                balances[1].currency,
                balances[1].expenses,
                balances[1].balance
            ),
            (Currency::Usd, Decimal::from(5), Decimal::from(-5))
        );
    }

    #[test]
    fn dashboard_limits_categories_per_kind_and_currency_without_changing_totals() {
        let mut transactions: Vec<_> = (1..=7)
            .map(|id| AnalysisTransaction {
                kind: TransactionKind::Expense,
                category_id: id,
                category_name: id.to_string(),
                amount: Decimal::from(id),
                currency: Currency::Rub,
                is_regular: id == 1,
            })
            .collect();
        transactions.push(AnalysisTransaction {
            kind: TransactionKind::Income,
            category_id: 1,
            category_name: "Доход".into(),
            amount: Decimal::ONE,
            currency: Currency::Usd,
            is_regular: false,
        });
        let summary = prepare_dashboard(summarize_analysis(&transactions).unwrap());
        let ids: Vec<_> = summary
            .categories
            .iter()
            .filter(|row| row.currency == Currency::Rub)
            .map(|row| row.category_id)
            .collect();
        assert_eq!(ids, [7, 6, 5, 4, 3]);
        let expense = summary
            .totals
            .iter()
            .find(|total| total.kind == TransactionKind::Expense)
            .unwrap();
        assert_eq!(expense.amount, Decimal::from(28));
        assert_eq!(expense.regular.as_ref().unwrap().amount, Decimal::ONE);
        assert!(summary
            .categories
            .iter()
            .any(|row| row.currency == Currency::Usd));
    }

    #[test]
    fn stale_analysis_result_does_not_replace_current_filter_result() {
        let mut tracker = RequestTracker::default();
        let previous = filters("", "", None, None);
        let previous_generation = tracker.start(previous.clone());
        let current = filters("01.01.2027", "", Some(2), Some(1));
        tracker.start(current);

        let accepted = tracker.accept(previous_generation, previous, Ok(empty_summary()));

        assert!(!accepted);
        assert!(tracker.report.is_none());
        assert!(tracker.loading);
    }

    #[test]
    fn current_result_is_accepted_and_failed_reports_are_hidden() {
        let mut tracker = RequestTracker::default();
        let applied = filters("", "", None, None);
        let generation = tracker.start(applied.clone());
        assert!(tracker.accept(generation, applied.clone(), Ok(empty_summary())));
        assert!(tracker.current_report().is_some());

        let generation = tracker.start(applied.clone());
        assert!(tracker.accept(generation, applied, Err("сбой".to_owned())));
        assert_eq!(tracker.current_error(), Some("сбой"));
        assert!(tracker.current_report().is_none());
    }

    #[test]
    fn report_for_other_filters_is_not_current() {
        let mut tracker = RequestTracker::default();
        let first = filters("", "", None, None);
        let generation = tracker.start(first.clone());
        tracker.accept(generation, first, Ok(empty_summary()));

        tracker.start(filters("01.01.2027", "", None, None));

        assert!(tracker.current_report().is_none());
    }

    #[test]
    fn analysis_filter_rejects_reversed_period_boundaries() {
        assert_eq!(
            parse_filters(&filters("01.02.2027", "31.01.2027", None, None)),
            Err("Начало периода не может быть позже его окончания".to_owned())
        );
    }

    #[test]
    fn analysis_filter_parses_dates_and_categories() {
        let parsed = parse_filters(&filters("01.01.2027", "", Some(3), None))
            .expect("valid filters should parse");
        assert_eq!(parsed.from, NaiveDate::from_ymd_opt(2027, 1, 1));
        assert_eq!(parsed.to, None);
        assert_eq!(parsed.income_category_id, Some(3));
        assert_eq!(parsed.expense_category_id, None);
    }

    #[test]
    fn category_picker_maps_confirmed_label_to_category_id() {
        let categories = vec![
            Category {
                id: 7,
                name: "Зарплата".to_owned(),
                parent_id: None,
                is_active: true,
                is_regular: None,
            },
            Category {
                id: 9,
                name: "Премия".to_owned(),
                parent_id: Some(7),
                is_active: true,
                is_regular: None,
            },
        ];
        let (ids, labels) = CategoryPicker::labels_for(&categories);
        assert_eq!(ids, [7, 9]);
        assert_eq!(labels, ["Все", "Зарплата", "Зарплата > Премия"]);
    }

    #[test]
    fn analysis_category_filter_items_keep_full_labels_for_tooltips() {
        let income = CategoryFilterItem {
            id: 1,
            label: "Зарплата > Премия".to_owned(),
            item_id: INCOME_CATEGORY_FILTER_ITEM_ID,
        };
        let expense = CategoryFilterItem {
            id: 2,
            label: "Транспорт > Разное > История".to_owned(),
            item_id: EXPENSE_CATEGORY_FILTER_ITEM_ID,
        };

        assert_eq!(income.title().to_string(), "Зарплата > Премия");
        assert_eq!(income.value(), "Зарплата > Премия");
        assert_eq!(expense.title().to_string(), "Транспорт > Разное > История");
        assert_eq!(expense.value(), "Транспорт > Разное > История");
        assert_ne!(income.item_id, expense.item_id);
    }
}
