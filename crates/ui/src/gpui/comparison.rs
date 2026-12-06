//! Вкладка «Сравнение» страницы «Анализ».
//!
//! Фильтры применяются явно. Оба периода читаются в фоне через отдельное
//! read-only соединение; устаревшие результаты отбрасываются generations-
//! счётчиком. Все деньги и проценты считаются в `finance-core` точным `Decimal`.

use std::path::{Path, PathBuf};
use std::rc::Rc;

use chrono::{Days, Local, Months, NaiveDate};
use finance_core::{
    bucket_transactions, compare_periods, dynamics_rows, forecast_monthly, Category,
    ComparisonError, ComparisonGranularity, ComparisonRow, Currency, DynamicsRow, ForecastRow,
    PeriodComparisonReport, TransactionKind,
};
use finance_db::Database;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::calendar::Date;
use gpui_kit::component::chart::{BarChart, LineChart};
use gpui_kit::component::date_picker::{DatePicker, DatePickerEvent, DatePickerState};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::select::{Select, SelectEvent, SelectItem, SelectState};
use gpui_kit::component::tooltip::Tooltip as ComponentTooltip;
use gpui_kit::component::{ActiveTheme as _, Disableable as _, IndexPath, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use rust_decimal::prelude::ToPrimitive;
use rust_decimal::Decimal;

use super::helpers::{format_currency, DATE_FORMAT};
use super::selectable::{selectable_message, selectable_table_cell, selectable_text};
use super::support::{category_tree_labels, date_period_range, DatePeriod, DatePeriodRange};

const NONE_LABEL: &str = "Все";
const APPLY_LABEL: &str = "Применить";
const RESET_LABEL: &str = "Сбросить фильтры";
const PRESET_LABELS: [&str; 5] = ["Произвольный", "Неделя", "Месяц", "Квартал", "Год"];
const PRESET_PERIODS: [Option<DatePeriod>; 5] = [
    None,
    Some(DatePeriod::Week),
    Some(DatePeriod::Month),
    Some(DatePeriod::Quarter),
    Some(DatePeriod::Year),
];
const MODE_LABELS: [&str; 3] = ["Период к периоду", "Динамика во времени", "Прогноз"];
const HORIZON_LABELS: [&str; 4] = ["1 месяц", "3 месяца", "6 месяцев", "12 месяцев"];
const HORIZONS: [u32; 4] = [1, 3, 6, 12];
const TABLE_ID: &str = "comparison";

type Choice = Entity<SelectState<Vec<SharedString>>>;
type CategoryChoice = Entity<SelectState<Vec<CategoryFilterItem>>>;

#[derive(Clone)]
struct CategoryFilterItem {
    id: usize,
    label: String,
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
            .id(("comparison-category-item", self.id))
            .w_full()
            .tooltip(move |window, cx| ComponentTooltip::new(tooltip.clone()).build(window, cx))
            .child(self.label.clone())
    }
}

use super::comparison_filters::{
    parse_filters, ComparisonFilters, ComparisonMode, ComparisonResult, ParsedComparisonFilters,
    RequestTracker,
};

fn selected_date(state: &DatePickerState) -> Option<NaiveDate> {
    match state.date() {
        Date::Single(date) => date,
        Date::Range(_, _) => None,
    }
}

fn category_choice(window: &mut Window, cx: &mut App) -> CategoryChoice {
    let items = vec![CategoryFilterItem {
        id: 0,
        label: NONE_LABEL.to_owned(),
    }];
    cx.new(|cx| SelectState::new(items, Some(IndexPath::default().row(0)), window, cx))
}

fn format_percent(value: Option<Decimal>) -> String {
    value.map_or_else(
        || "нет данных".to_owned(),
        |value| format!("{}%", value.round_dp(2)),
    )
}

fn format_signed_amount(value: Decimal, currency: Currency) -> String {
    let sign = if value.is_sign_negative() { "-" } else { "+" };
    format!(
        "{sign}{} {}",
        format_currency(&value.abs(), 2),
        currency.code()
    )
}

pub(crate) fn delta_is_favorable(kind: TransactionKind, delta: Decimal) -> bool {
    match kind {
        TransactionKind::Income => !delta.is_sign_negative(),
        TransactionKind::Expense => delta.is_sign_negative(),
    }
}

pub(crate) fn delta_summary(
    kind: TransactionKind,
    total: &finance_core::ComparisonTotal,
) -> String {
    match total.delta_percent {
        Some(percent) => format!(
            "{}: {} к прошлому периоду (Δ {})",
            kind.title(),
            format_percent(Some(percent)),
            total.delta.round_dp(2)
        ),
        None => format!(
            "{}: изменение к прошлому периоду — нет данных для процента (Δ {})",
            kind.title(),
            total.delta.round_dp(2)
        ),
    }
}

pub(crate) struct ComparisonPage {
    database: Rc<Database>,
    database_path: Result<PathBuf, String>,
    kind: Choice,
    mode: Choice,
    period_a: Choice,
    period_b: Choice,
    from: Entity<DatePickerState>,
    to: Entity<DatePickerState>,
    b_from: Entity<DatePickerState>,
    b_to: Entity<DatePickerState>,
    category: ComparisonCategoryPicker,
    currency: Choice,
    granularity: Choice,
    horizon: Choice,
    tracker: RequestTracker,
    kind_value: TransactionKind,
    mode_value: ComparisonMode,
    currency_value: Currency,
    granularity_value: ComparisonGranularity,
    horizon_value: u32,
    message: Option<String>,
    sort_column: usize,
    sort_desc: bool,
    _subscriptions: Vec<Subscription>,
}

struct ComparisonCategoryPicker {
    categories: Vec<Category>,
    ids: Vec<i64>,
    labels: Vec<String>,
    selected: Option<i64>,
    select: CategoryChoice,
}

impl ComparisonCategoryPicker {
    fn handle_confirm(&mut self, value: &Option<String>) {
        self.selected = value
            .as_ref()
            .and_then(|label| self.labels.iter().position(|item| item == label))
            .and_then(|position| position.checked_sub(1))
            .and_then(|position| self.ids.get(position).copied());
    }
}

fn build_result(
    path: &Path,
    filters: &ParsedComparisonFilters,
    today: NaiveDate,
) -> Result<ComparisonResult, String> {
    let category_id = filters.category_id;
    let (income_id, expense_id) = match filters.kind {
        TransactionKind::Income => (category_id, None),
        TransactionKind::Expense => (None, category_id),
    };
    let a = finance_db::load_dated_analysis_transactions_by_category(
        path,
        Some(filters.from),
        Some(filters.to),
        income_id,
        expense_id,
    )
    .map_err(|error| error.to_string())?;
    let b = match filters.b {
        Some((from, to)) => finance_db::load_dated_analysis_transactions_by_category(
            path,
            Some(from),
            Some(to),
            income_id,
            expense_id,
        )
        .map_err(|error| error.to_string())?,
        None => Vec::new(),
    };

    let mut currencies = std::collections::BTreeSet::from([filters.currency]);
    for entry in a.iter().chain(b.iter()) {
        if entry.transaction.kind == filters.kind {
            currencies.insert(entry.transaction.currency);
        }
    }

    let period = filters
        .b
        .map(|_| {
            compare_periods(&a, &b, filters.kind, filters.currency)
                .map_err(|error| error.to_string())
        })
        .transpose()?;
    let buckets = bucket_transactions(
        &a,
        filters.kind,
        filters.currency,
        filters.from,
        filters.to,
        filters.granularity,
    )
    .map_err(|error| error.to_string())?;
    let dynamics = dynamics_rows(&buckets).map_err(|error| error.to_string())?;
    let forecast = forecast_monthly(
        &a,
        filters.kind,
        filters.currency,
        filters.from,
        filters.to,
        filters.horizon,
        today,
    )
    .map_err(|error: ComparisonError| error.to_string());

    Ok(ComparisonResult {
        period,
        dynamics,
        forecast,
        currencies: currencies.into_iter().collect(),
    })
}

impl ComparisonPage {
    pub(crate) fn new(database: Rc<Database>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let database_path = match database.path() {
            Some(path) if !path.is_empty() => Ok(PathBuf::from(path)),
            _ => Err("Для сравнения требуется путь к локальной базе данных.".to_owned()),
        };
        let choice = |items: Vec<String>, window: &mut Window, cx: &mut Context<Self>| {
            let items: Vec<SharedString> = items.into_iter().map(SharedString::from).collect();
            cx.new(|cx| SelectState::new(items, Some(IndexPath::default().row(0)), window, cx))
        };
        let kind = choice(
            vec![
                TransactionKind::Income.title().to_owned(),
                TransactionKind::Expense.title().to_owned(),
            ],
            window,
            cx,
        );
        let mode = choice(
            MODE_LABELS
                .iter()
                .map(|label| (*label).to_owned())
                .collect(),
            window,
            cx,
        );
        let period_a = choice(
            PRESET_LABELS
                .iter()
                .map(|label| (*label).to_owned())
                .collect(),
            window,
            cx,
        );
        let period_b = choice(
            PRESET_LABELS
                .iter()
                .map(|label| (*label).to_owned())
                .collect(),
            window,
            cx,
        );
        let currency = choice(
            Currency::ALL
                .iter()
                .map(|item| item.code().to_owned())
                .collect(),
            window,
            cx,
        );
        let granularity = choice(
            ComparisonGranularity::ALL
                .iter()
                .map(|item| item.title().to_owned())
                .collect(),
            window,
            cx,
        );
        let horizon = choice(
            HORIZON_LABELS
                .iter()
                .map(|label| (*label).to_owned())
                .collect(),
            window,
            cx,
        );
        let mut date = |cx: &mut Context<Self>| {
            cx.new(|cx| DatePickerState::new(window, cx).date_format(DATE_FORMAT))
        };
        let (from, to, b_from, b_to) = (date(cx), date(cx), date(cx), date(cx));
        let mut subscriptions = Vec::new();
        for picker in [&from, &to, &b_from, &b_to] {
            subscriptions.push(cx.subscribe_in(
                picker,
                window,
                |_, _, _: &DatePickerEvent, _, cx| cx.notify(),
            ));
        }
        for (select, b) in [(&period_a, false), (&period_b, true)] {
            subscriptions.push(cx.subscribe_in(
                select,
                window,
                move |this: &mut Self, _, event: &SelectEvent<Vec<SharedString>>, window, cx| {
                    let SelectEvent::Confirm(Some(label)) = event else {
                        return;
                    };
                    if let Some(position) = PRESET_LABELS
                        .iter()
                        .position(|item| *item == label.as_ref())
                    {
                        this.set_preset(b, PRESET_PERIODS[position], window, cx);
                    }
                },
            ));
        }

        subscriptions.push(cx.subscribe_in(
            &kind,
            window,
            |this: &mut Self, _, event: &SelectEvent<Vec<SharedString>>, window, cx| {
                let SelectEvent::Confirm(Some(label)) = event else {
                    return;
                };
                this.kind_value = if label.as_ref() == TransactionKind::Expense.title() {
                    TransactionKind::Expense
                } else {
                    TransactionKind::Income
                };
                this.reload_categories(window, cx);
                cx.notify();
            },
        ));
        subscriptions.push(cx.subscribe_in(
            &mode,
            window,
            |this: &mut Self, _, event: &SelectEvent<Vec<SharedString>>, _, cx| {
                let SelectEvent::Confirm(Some(label)) = event else {
                    return;
                };
                if let Some(position) = MODE_LABELS.iter().position(|item| *item == label.as_ref())
                {
                    this.mode_value = match position {
                        1 => ComparisonMode::Dynamics,
                        2 => ComparisonMode::Forecast,
                        _ => ComparisonMode::Periods,
                    };
                }
                cx.notify();
            },
        ));
        subscriptions.push(cx.subscribe_in(
            &currency,
            window,
            |this: &mut Self, _, event: &SelectEvent<Vec<SharedString>>, _, cx| {
                let SelectEvent::Confirm(Some(label)) = event else {
                    return;
                };
                if let Ok(value) = label.as_ref().parse::<Currency>() {
                    this.currency_value = value;
                }
                cx.notify();
            },
        ));
        subscriptions.push(cx.subscribe_in(
            &granularity,
            window,
            |this: &mut Self, _, event: &SelectEvent<Vec<SharedString>>, _, cx| {
                let SelectEvent::Confirm(Some(label)) = event else {
                    return;
                };
                if let Some(position) = ComparisonGranularity::ALL
                    .iter()
                    .position(|item| item.title() == label.as_ref())
                {
                    this.granularity_value = ComparisonGranularity::ALL[position];
                }
                cx.notify();
            },
        ));
        subscriptions.push(cx.subscribe_in(
            &horizon,
            window,
            |this: &mut Self, _, event: &SelectEvent<Vec<SharedString>>, _, cx| {
                let SelectEvent::Confirm(Some(label)) = event else {
                    return;
                };
                if let Some(position) = HORIZON_LABELS
                    .iter()
                    .position(|item| *item == label.as_ref())
                {
                    this.horizon_value = HORIZONS[position];
                }
                cx.notify();
            },
        ));
        let category_select = category_choice(window, cx);
        subscriptions.push(cx.subscribe_in(
            &category_select,
            window,
            |this: &mut Self, _, event: &SelectEvent<Vec<CategoryFilterItem>>, _, cx| {
                let SelectEvent::Confirm(value) = event;
                this.category.handle_confirm(value);
                cx.notify();
            },
        ));

        let mut page = Self {
            database,
            database_path,
            kind,
            mode,
            period_a,
            period_b,
            from,
            to,
            b_from,
            b_to,
            category: ComparisonCategoryPicker {
                categories: Vec::new(),
                ids: Vec::new(),
                labels: vec![NONE_LABEL.to_owned()],
                selected: None,
                select: category_select,
            },
            currency,
            granularity,
            horizon,
            kind_value: TransactionKind::Income,
            mode_value: ComparisonMode::Periods,
            currency_value: Currency::Rub,
            granularity_value: ComparisonGranularity::Week,
            horizon_value: HORIZONS[0],
            tracker: RequestTracker::default(),
            message: None,
            sort_column: 0,
            sort_desc: true,
            _subscriptions: subscriptions,
        };
        page.reload(window, cx);
        page
    }
}

impl ComparisonPage {
    pub(crate) fn reload(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.message = None;
        self.reload_categories(window, cx);
        self.apply_pending_filters(window, cx);
    }

    fn reload_categories(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match finance_db::list_categories(&self.database, self.kind_value, true) {
            Ok(categories) => {
                let tree = category_tree_labels(&categories);
                self.category.ids = tree.iter().map(|(id, _)| *id).collect();
                self.category.labels = std::iter::once(NONE_LABEL.to_owned())
                    .chain(tree.into_iter().map(|(_, label)| label))
                    .collect();
                if self
                    .category
                    .selected
                    .is_some_and(|id| !self.category.ids.contains(&id))
                {
                    self.category.selected = None;
                }
                let row = self
                    .category
                    .selected
                    .and_then(|id| self.category.ids.iter().position(|item| *item == id))
                    .map_or(0, |position| position + 1);
                self.category.categories = categories;
                let items: Vec<_> = self
                    .category
                    .labels
                    .iter()
                    .enumerate()
                    .map(|(id, label)| CategoryFilterItem {
                        id,
                        label: label.clone(),
                    })
                    .collect();
                self.category.select.update(cx, |state, cx| {
                    state.set_items(items, window, cx);
                    state.set_selected_index(Some(IndexPath::default().row(row)), window, cx);
                });
            }
            Err(error) => self.message = Some(error.to_string()),
        }
    }

    fn filters(&self, cx: &App) -> ComparisonFilters {
        ComparisonFilters {
            from: selected_date(self.from.read(cx)),
            to: selected_date(self.to.read(cx)),
            b_from: selected_date(self.b_from.read(cx)),
            b_to: selected_date(self.b_to.read(cx)),
            kind: self.kind_value,
            mode: self.mode_value,
            category_id: self.category.selected,
            currency: self.currency_value,
            granularity: self.granularity_value,
            horizon: self.horizon_value,
        }
    }

    fn has_active_filters(&self, cx: &App) -> bool {
        let filters = self.filters(cx);
        filters.from.is_some()
            || filters.to.is_some()
            || filters.b_from.is_some()
            || filters.b_to.is_some()
            || filters.category_id.is_some()
    }

    fn set_preset(
        &mut self,
        b: bool,
        preset: Option<DatePeriod>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(preset) = preset else {
            return;
        };
        let Some(DatePeriodRange::Bounded(from, to)) =
            date_period_range(preset, Local::now().date_naive())
        else {
            return;
        };
        let (first, second) = if b {
            (&self.b_from, &self.b_to)
        } else {
            (&self.from, &self.to)
        };
        first.update(cx, |state, cx| {
            state.set_date(Date::Single(Some(from)), window, cx)
        });
        second.update(cx, |state, cx| {
            state.set_date(Date::Single(Some(to)), window, cx)
        });
        cx.notify();
    }

    fn shift_previous_period(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(from), Some(to)) = (
            selected_date(self.from.read(cx)),
            selected_date(self.to.read(cx)),
        ) else {
            self.message = Some("Сначала укажите период A".to_owned());
            cx.notify();
            return;
        };
        let Some(b_to) = from.checked_sub_days(Days::new(1)) else {
            return;
        };
        let length = (to - from).num_days().unsigned_abs() + 1;
        let Some(b_from) = b_to.checked_sub_days(Days::new(length - 1)) else {
            return;
        };
        self.b_from.update(cx, |state, cx| {
            state.set_date(Date::Single(Some(b_from)), window, cx)
        });
        self.b_to.update(cx, |state, cx| {
            state.set_date(Date::Single(Some(b_to)), window, cx)
        });
        cx.notify();
    }

    fn shift_year_back(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(from), Some(to)) = (
            selected_date(self.from.read(cx)),
            selected_date(self.to.read(cx)),
        ) else {
            self.message = Some("Сначала укажите период A".to_owned());
            cx.notify();
            return;
        };
        let (Some(b_from), Some(b_to)) = (
            from.checked_sub_months(Months::new(12)),
            to.checked_sub_months(Months::new(12)),
        ) else {
            return;
        };
        self.b_from.update(cx, |state, cx| {
            state.set_date(Date::Single(Some(b_from)), window, cx)
        });
        self.b_to.update(cx, |state, cx| {
            state.set_date(Date::Single(Some(b_to)), window, cx)
        });
        cx.notify();
    }

    fn clear_date(&mut self, b: bool, window: &mut Window, cx: &mut Context<Self>) {
        let picker = if b { &self.b_to } else { &self.to };
        picker.update(cx, |state, cx| {
            state.set_date(Date::Single(None), window, cx)
        });
    }

    fn clear_start_date(&mut self, b: bool, window: &mut Window, cx: &mut Context<Self>) {
        let picker = if b { &self.b_from } else { &self.from };
        picker.update(cx, |state, cx| {
            state.set_date(Date::Single(None), window, cx)
        });
    }

    fn clear_category(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.category.selected = None;
        self.category.select.update(cx, |state, cx| {
            state.set_selected_index(Some(IndexPath::default().row(0)), window, cx)
        });
    }

    fn reset_filters(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        for picker in [&self.from, &self.to, &self.b_from, &self.b_to] {
            picker.update(cx, |state, cx| {
                state.set_date(Date::Single(None), window, cx)
            });
        }
        for select in [
            &self.kind,
            &self.mode,
            &self.currency,
            &self.granularity,
            &self.horizon,
        ] {
            select.update(cx, |state, cx| {
                state.set_selected_index(Some(IndexPath::default().row(0)), window, cx)
            });
        }
        for select in [&self.period_a, &self.period_b] {
            select.update(cx, |state, cx| {
                state.set_selected_index(Some(IndexPath::default().row(0)), window, cx)
            });
        }
        self.kind_value = TransactionKind::Income;
        self.mode_value = ComparisonMode::Periods;
        self.currency_value = Currency::Rub;
        self.granularity_value = ComparisonGranularity::Week;
        self.horizon_value = HORIZONS[0];
        self.clear_category(window, cx);
        self.reload(window, cx);
    }

    fn apply_pending_filters(&mut self, window: &mut Window, cx: &mut Context<Self>) {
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
        let window_handle = window.window_handle();
        let task = cx
            .background_executor()
            .spawn(async move { build_result(&path, &parsed, Local::now().date_naive()) });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = window_handle.update(cx, |_, window, cx| {
                let _ = this.update(cx, |page, cx| {
                    if page.tracker.accept(generation, filters, result) {
                        page.update_currency_options(window, cx);
                        cx.notify();
                    }
                });
            });
        })
        .detach();
    }

    fn update_currency_options(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((_, result)) = self.tracker.result.as_ref() else {
            return;
        };
        let items: Vec<SharedString> = result
            .currencies
            .iter()
            .map(|currency| SharedString::from(currency.code()))
            .collect();
        let selected = items
            .iter()
            .position(|item| item.as_ref() == self.currency_value.code())
            .unwrap_or(0);
        self.currency.update(cx, |state, cx| {
            state.set_items(items, window, cx);
            state.set_selected_index(Some(IndexPath::default().row(selected)), window, cx);
        });
    }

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

    fn render_filters(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let active = self.has_active_filters(cx);
        let filter =
            |label: &'static str, width: f32, clear: Option<Button>, control: AnyElement| {
                div()
                    .w(px(width))
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(
                        div()
                            .flex()
                            .h(px(18.0))
                            .items_center()
                            .justify_between()
                            .child(div().text_size(px(12.0)).child(label))
                            .children(clear.map(Button::into_any_element)),
                    )
                    .child(control)
            };
        let clear = |button: Button| Some(button);
        let date_control = |state: &Entity<DatePickerState>, id: &'static str| {
            div()
                .id(id)
                .child(DatePicker::new(state).placeholder("Выбрать дату").small())
                .into_any_element()
        };
        let category_tooltip = self
            .category
            .select
            .read(cx)
            .selected_index(cx)
            .map(|index| index.row)
            .and_then(|row| self.category.labels.get(row).cloned())
            .filter(|label| label != NONE_LABEL);
        let mut row = div().flex().flex_wrap().items_start().gap_2();
        row = row.child(filter(
            "Вид операций",
            120.0,
            None,
            Select::new(&self.kind).small().into_any_element(),
        ));
        row = row.child(filter(
            "Тип сравнения",
            180.0,
            None,
            Select::new(&self.mode).small().into_any_element(),
        ));
        row = row.child(filter(
            "Валюта",
            100.0,
            None,
            Select::new(&self.currency).small().into_any_element(),
        ));
        row = row.child(filter(
            "Шаблон периода A",
            140.0,
            None,
            Select::new(&self.period_a).small().into_any_element(),
        ));
        row = row.child(filter(
            "Период A: с",
            140.0,
            clear(Self::clear_button(
                "comparison-clear-a-from",
                "Очистить начало периода A",
                cx,
                |page, window, cx| page.clear_start_date(false, window, cx),
            )),
            date_control(&self.from, "comparison-from"),
        ));
        row = row.child(filter(
            "Период A: по",
            140.0,
            clear(Self::clear_button(
                "comparison-clear-a-to",
                "Очистить конец периода A",
                cx,
                |page, window, cx| page.clear_date(false, window, cx),
            )),
            date_control(&self.to, "comparison-to"),
        ));
        row = row.child(filter(
            "Шаблон периода B",
            140.0,
            None,
            Select::new(&self.period_b).small().into_any_element(),
        ));
        row = row.child(filter(
            "Период B: с",
            140.0,
            clear(Self::clear_button(
                "comparison-clear-b-from",
                "Очистить начало периода B",
                cx,
                |page, window, cx| page.clear_start_date(true, window, cx),
            )),
            date_control(&self.b_from, "comparison-b-from"),
        ));
        row = row.child(filter(
            "Период B: по",
            140.0,
            clear(Self::clear_button(
                "comparison-clear-b-to",
                "Очистить конец периода B",
                cx,
                |page, window, cx| page.clear_date(true, window, cx),
            )),
            date_control(&self.b_to, "comparison-b-to"),
        ));
        row = row.child(filter(
            "Категория",
            230.0,
            clear(Self::clear_button(
                "comparison-clear-category",
                "Сбросить категорию",
                cx,
                |page, window, cx| page.clear_category(window, cx),
            )),
            div()
                .id("comparison-category-select")
                .child(Select::new(&self.category.select).small())
                .when_some(category_tooltip, |element, tooltip| {
                    element.tooltip(move |window, cx| {
                        ComponentTooltip::new(tooltip.clone()).build(window, cx)
                    })
                })
                .into_any_element(),
        ));
        row = row.child(filter(
            "Группировка",
            120.0,
            None,
            Select::new(&self.granularity).small().into_any_element(),
        ));
        row = row.child(filter(
            "Горизонт",
            120.0,
            None,
            Select::new(&self.horizon).small().into_any_element(),
        ));

        let mut quick = div().flex().flex_wrap().gap_2();
        quick = quick.child(
            Button::new("comparison-previous-period")
                .small()
                .label("Прошлый период")
                .tooltip("Сдвинуть период A назад на его длительность")
                .on_click(
                    cx.listener(|page, _, window, cx| page.shift_previous_period(window, cx)),
                ),
        );
        quick = quick.child(
            Button::new("comparison-year-back")
                .small()
                .label("Год назад")
                .tooltip("Тот же период предыдущего года")
                .on_click(cx.listener(|page, _, window, cx| page.shift_year_back(window, cx))),
        );

        let mut actions = div().flex().justify_end().gap_2();
        actions = actions.child(
            Button::new("comparison-apply")
                .primary()
                .small()
                .label(APPLY_LABEL)
                .on_click(
                    cx.listener(|page, _, window, cx| page.apply_pending_filters(window, cx)),
                ),
        );
        actions = actions.child(
            Button::new("comparison-reset")
                .small()
                .label(RESET_LABEL)
                .disabled(!active)
                .on_click(cx.listener(|page, _, window, cx| page.reset_filters(window, cx))),
        );

        div().flex().flex_col().gap_2()
            .child(row)
            .child(quick)
            .child(div().text_size(px(12.0)).child(
                "Периоды A и B конечные, границы включительные. Валюта выбирается из данных; конвертация RUB/USD не выполняется."))
            .child(actions)
    }

    fn set_sort(&mut self, column: usize) {
        if self.sort_column == column {
            self.sort_desc = !self.sort_desc;
        } else {
            self.sort_column = column;
            self.sort_desc = true;
        }
    }

    fn render_period_table(&self, report: &PeriodComparisonReport, cx: &mut Context<Self>) -> Div {
        let currency = self.currency_value;
        let rows = sorted_comparison_rows(report.rows.clone(), self.sort_column, self.sort_desc);
        let rows: Vec<_> = rows
            .into_iter()
            .map(|row| {
                (
                    format!("{}-{}", currency.code(), row.category_id),
                    vec![
                        row.category_name,
                        format_currency(&row.amount_a, 2),
                        format_currency(&row.amount_b, 2),
                        format_signed_amount(row.delta, currency),
                        format_percent(row.delta_percent),
                        format_percent(Some(row.share_a_percent)),
                        format_percent(Some(row.share_b_percent)),
                    ],
                )
            })
            .collect();
        let total = vec![
            "Итого".to_owned(),
            format_currency(&report.total.amount_a, 2),
            format_currency(&report.total.amount_b, 2),
            format_signed_amount(report.total.delta, currency),
            format_percent(report.total.delta_percent),
            String::new(),
            String::new(),
        ];
        let mut table = render_grid_table(TABLE_ID, &comparison_columns(), rows, Some(total));
        let sort = self.sort_column;
        table = table.child(
            div().flex().flex_wrap().gap_2().pt_2().children(
                comparison_columns()
                    .iter()
                    .enumerate()
                    .map(|(index, (title, _))| {
                        Button::new(("comparison-sort", index))
                            .small()
                            .label(format!(
                                "{title}{}",
                                if sort == index {
                                    if self.sort_desc {
                                        " ↓"
                                    } else {
                                        " ↑"
                                    }
                                } else {
                                    ""
                                }
                            ))
                            .on_click(
                                cx.listener(move |page: &mut Self, _, _, _cx| page.set_sort(index)),
                            )
                    }),
            ),
        );
        table
    }

    fn render_dynamics_table(&self, rows: &[DynamicsRow]) -> Div {
        let currency = self.currency_value;
        let cells: Vec<_> = rows
            .iter()
            .map(|row| {
                (
                    row.bucket.label.clone(),
                    vec![
                        row.bucket.label.clone(),
                        row.bucket.transaction_count.to_string(),
                        format_currency(&row.bucket.amount, 2),
                        row.delta.map_or_else(
                            || "—".to_owned(),
                            |delta| format_signed_amount(delta, currency),
                        ),
                        format_percent(row.delta_percent),
                    ],
                )
            })
            .collect();
        render_grid_table(
            "comparison-dynamics",
            &[
                ("Период", 130.0),
                ("Операций", 100.0),
                ("Сумма", 140.0),
                ("Δ", 140.0),
                ("Δ %", 120.0),
            ],
            cells,
            None,
        )
    }

    fn render_forecast_table(&self, rows: &[ForecastRow]) -> Div {
        let currency = self.currency_value;
        let cells: Vec<_> = rows
            .iter()
            .map(|row| {
                (
                    row.label.clone(),
                    vec![
                        row.label.clone(),
                        format_currency(&row.estimate, 2),
                        format!(
                            "{}; взвешенное среднее за {} полн. мес., веса 1..{}",
                            currency.code(),
                            row.base_bucket_count,
                            row.base_weight_sum
                        ),
                    ],
                )
            })
            .collect();
        render_grid_table(
            "comparison-forecast",
            &[
                ("Период", 130.0),
                ("Оценка", 140.0),
                ("База расчёта", 320.0),
            ],
            cells,
            None,
        )
    }

    fn render_period_chart(&self, report: &PeriodComparisonReport, cx: &mut Context<Self>) -> Div {
        let currency = self.currency_value;
        let colors = [cx.theme().info, cx.theme().warning];
        let mut data = Vec::new();
        for row in &report.rows {
            for (series, amount) in [(0usize, row.amount_a), (1usize, row.amount_b)] {
                let short = row.category_name.chars().take(16).collect::<String>();
                data.push(BarDatum {
                    band: format!("{} · {}", short, if series == 0 { "A" } else { "B" }).into(),
                    series,
                    value: render_value(&amount),
                    tooltip: format!(
                        "{} · период {} — {} {}",
                        row.category_name,
                        if series == 0 { "A" } else { "B" },
                        format_currency(&amount, 2),
                        currency.code()
                    )
                    .into(),
                });
            }
        }
        if data.is_empty() {
            return div().child("За выбранный период операций нет.");
        }
        div().h(px(260.0)).w_full().child(
            BarChart::new(data)
                .id("comparison-period-bars")
                .band(|item: &BarDatum| item.band.clone())
                .value(|item: &BarDatum| item.value)
                .fill(move |item, _, _, _| colors[item.series])
                .label(|item: &BarDatum| item.band.clone())
                .tooltip_title(|item: &BarDatum| item.tooltip.clone())
                .tooltip_value(|_, _| SharedString::from(""))
                .value_axis(true)
                .grid(true)
                .appear_key((report.total.amount_a, report.total.amount_b)),
        )
    }

    fn render_line_chart(id: &'static str, data: Vec<LineDatum>, color: Hsla) -> Div {
        div().h(px(230.0)).w_full().child(
            LineChart::new(data)
                .id(id)
                .x(|item: &LineDatum| item.x.clone())
                .y(|item: &LineDatum| item.value)
                .stroke(color)
                .dot()
                .tooltip_title(|item: &LineDatum| item.x.clone())
                .tooltip_value(|item: &LineDatum, _| item.tooltip.clone())
                .y_axis(true)
                .grid(true),
        )
    }

    fn render_body(&self, result: &ComparisonResult, cx: &mut Context<Self>) -> Div {
        let danger = cx.theme().danger;
        let warning = cx.theme().warning;
        let success = cx.theme().success;
        let currency = self.currency_value;
        let mut body = div().flex().flex_col().gap_3().min_h_0();
        match self.mode_value {
            ComparisonMode::Periods => {
                let Some(report) = result.period.as_ref() else {
                    return body.child(selectable_message(
                        "comparison-empty",
                        "Выберите конечный период B, чтобы сравнить периоды.",
                        warning,
                    ));
                };
                if report.rows.is_empty() {
                    return body.child(selectable_message(
                        "comparison-empty",
                        "За выбранные периоды операций нет.",
                        warning,
                    ));
                }
                let favorable = delta_is_favorable(self.kind_value, report.total.delta);
                body = body.child(selectable_message(
                    "comparison-summary",
                    delta_summary(self.kind_value, &report.total),
                    if favorable { success } else { danger },
                ));
                body = body.child(self.render_period_chart(report, cx));
                body = body.child(
                    div()
                        .id("comparison-period-scroll")
                        .w_full()
                        .overflow_x_scrollbar()
                        .child(self.render_period_table(report, cx)),
                );
            }
            ComparisonMode::Dynamics => {
                if result.dynamics.is_empty() {
                    return body.child(selectable_message(
                        "comparison-empty",
                        "За выбранный период операций нет.",
                        warning,
                    ));
                }
                let data: Vec<_> = result
                    .dynamics
                    .iter()
                    .map(|row| LineDatum {
                        x: row.bucket.label.clone().into(),
                        value: render_value(&row.bucket.amount),
                        tooltip: format!(
                            "{} — {} {}",
                            row.bucket.label,
                            format_currency(&row.bucket.amount, 2),
                            currency.code()
                        )
                        .into(),
                    })
                    .collect();
                body = body.child(Self::render_line_chart(
                    "comparison-dynamics-line",
                    data,
                    cx.theme().info,
                ));
                body = body.child(
                    div()
                        .id("comparison-dynamics-scroll")
                        .w_full()
                        .overflow_x_scrollbar()
                        .child(self.render_dynamics_table(&result.dynamics)),
                );
            }
            ComparisonMode::Forecast => {
                let rows = match &result.forecast {
                    Ok(rows) => rows,
                    Err(error) => {
                        return body.child(selectable_message(
                            "comparison-forecast-empty",
                            format!("{error} Прогноз не показан."),
                            warning,
                        ));
                    }
                };
                let fact: Vec<_> = result
                    .dynamics
                    .iter()
                    .map(|row| LineDatum {
                        x: row.bucket.label.clone().into(),
                        value: render_value(&row.bucket.amount),
                        tooltip: format!(
                            "Факт {} — {} {}",
                            row.bucket.label,
                            format_currency(&row.bucket.amount, 2),
                            currency.code()
                        )
                        .into(),
                    })
                    .collect();
                let forecast: Vec<_> = rows
                    .iter()
                    .map(|row| LineDatum {
                        x: row.label.clone().into(),
                        value: render_value(&row.estimate),
                        tooltip: format!(
                            "Оценка {} — {} {}",
                            row.label,
                            format_currency(&row.estimate, 2),
                            currency.code()
                        )
                        .into(),
                    })
                    .collect();
                body = body.child(selectable_message(
                    "comparison-forecast-note",
                    "Сплошная линия — факты; линия другого цвета — оценка. Прогноз не является фактической суммой и не создаёт операций.",
                    warning,
                ));
                body = body.child(Self::render_line_chart(
                    "comparison-forecast-fact",
                    fact,
                    cx.theme().info,
                ));
                body = body.child(Self::render_line_chart(
                    "comparison-forecast-estimate",
                    forecast,
                    cx.theme().warning,
                ));
                body = body.child(
                    div()
                        .id("comparison-forecast-scroll")
                        .w_full()
                        .overflow_x_scrollbar()
                        .child(self.render_forecast_table(rows)),
                );
            }
        }
        body
    }
}

#[derive(Clone)]
struct BarDatum {
    band: SharedString,
    series: usize,
    value: f64,
    tooltip: SharedString,
}

#[derive(Clone)]
struct LineDatum {
    x: SharedString,
    value: f64,
    tooltip: SharedString,
}

fn render_value(amount: &Decimal) -> f64 {
    // Граница отрисовки: точные деньги остаются Decimal во всех расчётах.
    amount.to_f64().unwrap_or(0.0)
}

pub(crate) fn sorted_comparison_rows(
    mut rows: Vec<ComparisonRow>,
    column: usize,
    descending: bool,
) -> Vec<ComparisonRow> {
    let compare = |left: &ComparisonRow, right: &ComparisonRow| -> std::cmp::Ordering {
        match column {
            0 => left.category_name.cmp(&right.category_name),
            1 => left.amount_a.cmp(&right.amount_a),
            2 => left.amount_b.cmp(&right.amount_b),
            3 => left.delta.cmp(&right.delta),
            4 => left.delta_percent.cmp(&right.delta_percent),
            5 => left.share_a_percent.cmp(&right.share_a_percent),
            6 => left.share_b_percent.cmp(&right.share_b_percent),
            _ => std::cmp::Ordering::Equal,
        }
    };
    rows.sort_by(|left, right| {
        let order = compare(left, right);
        if descending {
            order.reverse()
        } else {
            order
        }
    });
    rows
}

fn comparison_columns() -> [(&'static str, f32); 7] {
    [
        ("Категория", 230.0),
        ("Период A", 120.0),
        ("Период B", 120.0),
        ("Δ", 120.0),
        ("Δ %", 110.0),
        ("Доля A", 90.0),
        ("Доля B", 90.0),
    ]
}

fn render_grid_table(
    id: &'static str,
    columns: &[(&'static str, f32)],
    rows: Vec<(String, Vec<String>)>,
    total: Option<Vec<String>>,
) -> Div {
    let mut table = div().flex().flex_col().gap_0().min_w_0();
    for (index, (title, width)) in columns.iter().enumerate() {
        table = table.child(
            div()
                .flex()
                .w(px(*width))
                .flex_none()
                .px_2()
                .py_1()
                .font_weight(FontWeight::BOLD)
                .child(selectable_text(format!("{id}-header-{index}"), *title)),
        );
    }
    for (row_id, cells) in rows {
        let mut row = div().flex().w_full();
        for (index, cell) in cells.into_iter().enumerate() {
            row = row.child(
                div()
                    .w(px(columns.get(index).map_or(100.0, |(_, width)| *width)))
                    .flex_none()
                    .px_2()
                    .py_1()
                    .child(selectable_table_cell(id, row_id.clone(), index, cell)),
            );
        }
        table = table.child(row);
    }
    if let Some(cells) = total {
        let mut row = div().flex().w_full().font_weight(FontWeight::BOLD);
        for (index, cell) in cells.into_iter().enumerate() {
            row = row.child(
                div()
                    .w(px(columns.get(index).map_or(100.0, |(_, width)| *width)))
                    .flex_none()
                    .px_2()
                    .py_1()
                    .child(selectable_text(format!("{id}-total-{index}"), cell)),
            );
        }
        table = table.child(row);
    }
    table
}

impl Render for ComparisonPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let danger = cx.theme().danger;
        let muted = cx.theme().muted_foreground;
        let mut root = div().size_full().flex().flex_col().gap_2().min_h_0();
        root = root.child(self.render_filters(window, cx));
        if let Some(message) = &self.message {
            root = root.child(selectable_message(
                "comparison-page-error",
                message.clone(),
                danger,
            ));
        }
        if let Some(error) = self.tracker.current_error() {
            root = root.child(selectable_message(
                "comparison-load-error",
                error.to_owned(),
                danger,
            ));
        }
        let body = if self.tracker.loading {
            div()
                .flex_1()
                .child("Загружаем операции…")
                .into_any_element()
        } else if let Some(result) = self.tracker.current_result().cloned() {
            self.render_body(&result, cx).into_any_element()
        } else {
            div().flex_1().into_any_element()
        };
        root.child(
            div()
                .id("comparison-body-scroll")
                .flex_1()
                .min_h_0()
                .overflow_y_scrollbar()
                .child(body),
        )
        .child(selectable_message(
            "comparison-footer",
            "Сравнение использует конечные периоды и выбранную валюту; RUB и USD не конвертируются. Оценка прогноза не является фактом.",
            muted,
        ))
    }
}
