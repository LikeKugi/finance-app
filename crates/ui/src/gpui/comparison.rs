//! Вкладка «Сравнение». Черновик не меняет подписи и данные готового отчёта.

use std::{
    cmp::Ordering,
    collections::HashMap,
    path::{Path, PathBuf},
    rc::Rc,
};

use chrono::{Datelike, Local, NaiveDate, Weekday};
use finance_core::{
    bucket_transactions, compare_periods, dynamics_rows, forecast_monthly, ComparisonGranularity,
    Currency, DynamicsRow, ForecastRow, PeriodComparisonReport, TransactionKind,
};
use finance_db::Database;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::calendar::Date;
use gpui_kit::component::date_picker::{DatePicker, DatePickerEvent, DatePickerState};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::select::{Select, SelectEvent, SelectItem, SelectState};
use gpui_kit::component::table::{
    Column, ColumnSort, DataTable, TableDelegate, TableEvent, TableState,
};
use gpui_kit::component::tooltip::Tooltip as ComponentTooltip;
use gpui_kit::component::{ActiveTheme as _, Disableable as _, IndexPath, Sizable as _};
use gpui_kit::*;
use rust_decimal::Decimal;

use super::comparison_filters::{
    completed_months, parse_filters, previous_period, year_back, ComparisonFilters, ComparisonMode,
    ComparisonResult, FilterIssue, ParsedComparisonFilters, Period, Request, RequestTracker, Scope,
    HORIZONS,
};
use super::helpers::{format_currency, DATE_FORMAT};
use super::selectable::{
    selectable_message, selectable_right_aligned_table_cell, selectable_table_cell, selectable_text,
};
use super::support::{category_tree_labels, date_period_range, DatePeriod, DatePeriodRange};

#[path = "comparison_chart.rs"]
mod comparison_chart;
use self::comparison_chart::{Chart, Pair, Point};

const ALL_CATEGORIES: &str = "Все категории";
const MODE_LABELS: [&str; 3] = ["Период к периоду", "Динамика во времени", "Прогноз"];
const HORIZON_LABELS: [&str; 4] = ["1 месяц", "3 месяца", "6 месяцев", "12 месяцев"];
const PRESET_LABELS: [&str; 5] = [
    "Выбрать шаблон",
    "Текущая неделя",
    "Текущий месяц",
    "Текущий квартал",
    "Текущий год",
];
const PRESETS: [Option<DatePeriod>; 5] = [
    None,
    Some(DatePeriod::Week),
    Some(DatePeriod::Month),
    Some(DatePeriod::Quarter),
    Some(DatePeriod::Year),
];
const FORECAST_HISTORY_PREVIEW: usize = 4;
pub(crate) const VISIBLE_TABLE_ROWS: usize = 10;
pub(crate) const TABLE_ROW_HEIGHT: f32 = 32.0;
pub(crate) const TABLE_HEIGHT: f32 = TABLE_ROW_HEIGHT * (VISIBLE_TABLE_ROWS as f32 + 1.0);

type Choice = Entity<SelectState<Vec<SharedString>>>;
type CategoryChoice = Entity<SelectState<Vec<CategoryItem>>>;
type ComparisonTableState = Entity<TableState<ComparisonTable>>;

#[derive(Clone)]
struct CategoryItem {
    id: Option<i64>,
    label: String,
}

impl SelectItem for CategoryItem {
    type Value = Option<i64>;

    fn title(&self) -> SharedString {
        self.label.clone().into()
    }

    fn value(&self) -> &Self::Value {
        &self.id
    }

    fn render(&self, _: &mut Window, _: &mut App) -> impl IntoElement {
        let tooltip = self.label.clone();
        let id = self
            .id
            .map_or_else(|| "all".to_owned(), |id| id.to_string());
        div()
            .id(format!("comparison-category-{id}"))
            .w_full()
            .tooltip(move |window, cx| ComponentTooltip::new(tooltip.clone()).build(window, cx))
            .child(self.label.clone())
    }
}

#[derive(Clone, Copy)]
enum TableKind {
    Periods,
    Dynamics,
    Forecast,
}

struct TableSpec {
    headers: &'static [&'static str],
    widths: &'static [f32],
    minimums: &'static [f32],
    key: &'static str,
}

fn table_spec(kind: TableKind) -> TableSpec {
    match kind {
        TableKind::Periods => TableSpec {
            headers: &[
                "Категория",
                "Период A",
                "Период B",
                "Δ A − B",
                "Δ % к B",
                "Доля A",
                "Доля B",
            ],
            widths: &[230.0, 130.0, 130.0, 130.0, 100.0, 90.0, 90.0],
            minimums: &[130.0, 100.0, 100.0, 100.0, 80.0, 70.0, 70.0],
            key: "table_columns.comparison.periods.v1",
        },
        TableKind::Dynamics => TableSpec {
            headers: &["Период", "Операций", "Сумма", "Δ", "Δ %"],
            widths: &[160.0, 100.0, 140.0, 140.0, 100.0],
            minimums: &[100.0, 80.0, 100.0, 100.0, 80.0],
            key: "table_columns.comparison.dynamics.v1",
        },
        TableKind::Forecast => TableSpec {
            headers: &["Месяц", "Данные", "Сумма", "Основание"],
            widths: &[155.0, 115.0, 140.0, 380.0],
            minimums: &[100.0, 85.0, 100.0, 180.0],
            key: "table_columns.comparison.forecast.v2",
        },
    }
}

fn valid_widths(widths: &[f32], spec: &TableSpec) -> bool {
    widths.len() == spec.headers.len()
        && widths
            .iter()
            .zip(spec.minimums)
            .all(|(width, minimum)| width.is_finite() && (*minimum..=600.0).contains(width))
}

fn load_widths(database: &Database, kind: TableKind) -> Vec<f32> {
    let spec = table_spec(kind);
    if let Ok(Some(value)) = finance_db::get_app_setting(database, spec.key) {
        let parsed = value
            .split(',')
            .map(|part| part.trim().parse::<f32>())
            .collect::<Result<Vec<_>, _>>();
        if let Ok(widths) = parsed {
            if valid_widths(&widths, &spec) {
                return widths;
            }
        }
    }
    spec.widths.to_vec()
}

enum SortValue {
    Text(String),
    Index(usize),
    Count(usize),
    Amount(Decimal),
    OptionalAmount(Option<Decimal>),
}

struct TableRow {
    id: String,
    cells: Vec<String>,
    values: Vec<SortValue>,
    total: bool,
}

impl TableRow {
    fn new(id: String, cells: Vec<String>, values: Vec<SortValue>) -> Self {
        Self {
            id,
            cells,
            values,
            total: false,
        }
    }
}

struct ComparisonTable {
    kind: TableKind,
    rows: Vec<TableRow>,
    sort: Option<(usize, ColumnSort)>,
    widths: Vec<f32>,
}

fn sort_rows(rows: &mut [TableRow], sort: Option<(usize, ColumnSort)>) {
    let (column, direction) = sort.unwrap_or((0, ColumnSort::Ascending));
    rows.sort_by(|left, right| {
        let total_order = left.total.cmp(&right.total);
        if total_order != Ordering::Equal {
            return total_order;
        }
        let cmp = match (left.values.get(column), right.values.get(column)) {
            (Some(SortValue::Text(a)), Some(SortValue::Text(b))) => {
                a.to_lowercase().cmp(&b.to_lowercase())
            }
            (Some(SortValue::Index(a)), Some(SortValue::Index(b)))
            | (Some(SortValue::Count(a)), Some(SortValue::Count(b))) => a.cmp(b),
            (Some(SortValue::Amount(a)), Some(SortValue::Amount(b))) => a.cmp(b),
            (Some(SortValue::OptionalAmount(a)), Some(SortValue::OptionalAmount(b))) => {
                match (a, b) {
                    (None, Some(_)) => return Ordering::Greater,
                    (Some(_), None) => return Ordering::Less,
                    _ => a.cmp(b),
                }
            }
            _ => Ordering::Equal,
        };
        let cmp = if direction == ColumnSort::Descending {
            cmp.reverse()
        } else {
            cmp
        };
        cmp.then_with(|| left.id.cmp(&right.id))
    });
}

impl TableDelegate for ComparisonTable {
    fn columns_count(&self, _: &App) -> usize {
        table_spec(self.kind).headers.len()
    }

    fn rows_count(&self, _: &App) -> usize {
        self.rows.len()
    }

    fn column(&self, ix: usize, _: &App) -> Column {
        let spec = table_spec(self.kind);
        let direction = self
            .sort
            .filter(|(column, _)| *column == ix)
            .map_or(ColumnSort::Default, |(_, direction)| direction);
        Column::new(spec.headers[ix], spec.headers[ix])
            .width(px(self.widths[ix]))
            .min_width(px(spec.minimums[ix]))
            .resizable(true)
            .movable(false)
            .sort(direction)
    }

    fn perform_sort(
        &mut self,
        column: usize,
        sort: ColumnSort,
        _: &mut Window,
        _: &mut Context<TableState<Self>>,
    ) {
        self.sort = (sort != ColumnSort::Default).then_some((column, sort));
        sort_rows(&mut self.rows, self.sort);
    }

    fn render_tr(
        &mut self,
        row: usize,
        _: &mut Window,
        _: &mut Context<TableState<Self>>,
    ) -> Stateful<Div> {
        if let Some(row) = self.rows.get(row) {
            let element = div().id(format!("comparison-row-{}", row.id));
            if row.total {
                element.font_weight(FontWeight::BOLD)
            } else {
                element
            }
        } else {
            div().id(format!("comparison-filler-{row}"))
        }
    }

    fn render_td(
        &mut self,
        row: usize,
        col: usize,
        _: &mut Window,
        _: &mut Context<TableState<Self>>,
    ) -> impl IntoElement {
        let Some(row) = self.rows.get(row) else {
            return div().into_any_element();
        };
        let Some(value) = row.cells.get(col).cloned() else {
            return div().into_any_element();
        };

        if col == 0 || (matches!(self.kind, TableKind::Forecast) && (col == 1 || col == 3)) {
            selectable_table_cell("comparison", &row.id, col, value).into_any_element()
        } else {
            selectable_right_aligned_table_cell("comparison", &row.id, col, value)
                .into_any_element()
        }
    }

    fn cell_label(&self, row: usize, col: usize, _: &App) -> Option<SharedString> {
        self.rows
            .get(row)?
            .cells
            .get(col)
            .map(|value| value.clone().into())
    }

    fn render_empty(
        &mut self,
        _: &mut Window,
        _: &mut Context<TableState<Self>>,
    ) -> impl IntoElement {
        div()
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .child(selectable_text("comparison-table-empty", "Операций нет."))
    }
}

fn decimal_text(value: Decimal) -> String {
    let value = value.normalize();
    if value.scale() <= 2 {
        format_currency(&value, 2)
    } else {
        value.to_string()
    }
}

fn money(value: Decimal, currency: Currency) -> String {
    format!("{} {}", decimal_text(value), currency.code())
}

fn signed_money(value: Decimal, currency: Currency) -> String {
    let sign = if value > Decimal::ZERO { "+" } else { "" };
    format!("{sign}{}", money(value, currency))
}

fn percentage(value: Option<Decimal>, signed: bool) -> String {
    value.map_or_else(
        || "—".to_owned(),
        |value| {
            let sign = if signed && value > Decimal::ZERO {
                "+"
            } else {
                ""
            };
            format!("{sign}{} %", value.round_dp(2).normalize())
        },
    )
}

fn denominator(value: Decimal, count: usize, percent: Option<Decimal>) -> Option<Decimal> {
    if count == 0 || value.is_zero() {
        None
    } else {
        percent
    }
}

fn amount_cell(value: Decimal, count: usize) -> String {
    if count == 0 {
        "—".to_owned()
    } else {
        decimal_text(value)
    }
}

fn counted(value: Decimal, count: usize, currency: Currency) -> String {
    if count == 0 {
        "нет операций".to_owned()
    } else {
        format!("{} · операций: {count}", money(value, currency))
    }
}

fn period_label(period: Period) -> String {
    format!(
        "{} – {}",
        period.from.format(DATE_FORMAT),
        period.to.format(DATE_FORMAT)
    )
}

fn selected_date(state: &DatePickerState) -> Option<NaiveDate> {
    match state.date() {
        Date::Single(date) => date,
        Date::Range(_, _) => None,
    }
}

fn index(choice: &Choice, cx: &App) -> usize {
    choice
        .read(cx)
        .selected_index(cx)
        .map_or(0, |selection| selection.row)
}

fn select_row(choice: &Choice, row: usize, window: &mut Window, cx: &mut App) {
    choice.update(cx, |state, cx| {
        state.set_selected_index(Some(IndexPath::default().row(row)), window, cx);
    });
}

fn write_period(
    first: &Entity<DatePickerState>,
    last: &Entity<DatePickerState>,
    period: Period,
    window: &mut Window,
    cx: &mut App,
) {
    first.update(cx, |state, cx| {
        state.set_date(Date::Single(Some(period.from)), window, cx)
    });
    last.update(cx, |state, cx| {
        state.set_date(Date::Single(Some(period.to)), window, cx)
    });
}

// Только чтение. A и B пока используют две операции существующего загрузчика,
// а не одну SQLite-транзакцию: новый контракт finance_db здесь не предполагается.
fn build_result(
    path: &Path,
    query: ParsedComparisonFilters,
    today: NaiveDate,
) -> Result<ComparisonResult, String> {
    let (income_id, expense_id) = match query.kind {
        TransactionKind::Income => (query.category_id, None),
        TransactionKind::Expense => (None, query.category_id),
    };
    let load = |period: Period, message: &'static str| {
        finance_db::load_dated_analysis_transactions_by_category(
            path,
            Some(period.from),
            Some(period.to),
            income_id,
            expense_id,
        )
        .map_err(|_| message.to_owned())
    };
    let a = load(query.a, "Не удалось прочитать операции основного периода.")?;
    let count = || {
        a.iter()
            .filter(|entry| {
                entry.transaction.kind == query.kind && entry.transaction.currency == query.currency
            })
            .count()
    };
    let calculate_buckets = |granularity| {
        let buckets = bucket_transactions(
            &a,
            query.kind,
            query.currency,
            query.a.from,
            query.a.to,
            granularity,
        )
        .map_err(|_| "Не удалось посчитать суммы по интервалам.".to_owned())?;
        dynamics_rows(&buckets)
            .map_err(|_| "Не удалось рассчитать изменения по интервалам.".to_owned())
    };

    match query.scope {
        Scope::Periods { b } => {
            let b = load(b, "Не удалось прочитать операции периода B.")?;
            compare_periods(&a, &b, query.kind, query.currency)
                .map(ComparisonResult::Periods)
                .map_err(|_| "Не удалось рассчитать сравнение периодов.".to_owned())
        }
        Scope::Dynamics { granularity } => {
            let operations = count();
            let rows = if operations == 0 {
                Vec::new()
            } else {
                calculate_buckets(granularity)?
            };
            Ok(ComparisonResult::Dynamics { rows, operations })
        }
        Scope::Forecast { horizon } => {
            if count() == 0 {
                return Ok(ComparisonResult::Forecast {
                    history: Vec::new(),
                    estimates: Ok(Vec::new()),
                });
            }
            let history = calculate_buckets(ComparisonGranularity::Month)?;
            let estimates = forecast_monthly(
                &a,
                query.kind,
                query.currency,
                query.a.from,
                query.a.to,
                horizon,
                today,
            )
            .map_err(|error| error.to_string());
            Ok(ComparisonResult::Forecast { history, estimates })
        }
    }
}

pub(crate) struct ComparisonPage {
    database: Rc<Database>,
    path: Option<PathBuf>,
    kind: Choice,
    kind_value: TransactionKind,
    mode: Choice,
    preset: Choice,
    currency: Choice,
    granularity: Choice,
    horizon: Choice,
    dates: [Entity<DatePickerState>; 4],
    category: CategoryChoice,
    category_id: Option<i64>,
    category_labels: Rc<HashMap<i64, String>>,
    tracker: RequestTracker,
    period_table: ComparisonTableState,
    dynamics_table: ComparisonTableState,
    forecast_table: ComparisonTableState,
    chart: Option<Chart>,
    chart_page: usize,
    chart_selected: Option<usize>,
    notice: Option<String>,
    _subscriptions: Vec<Subscription>,
}

impl ComparisonPage {
    pub(crate) fn new(database: Rc<Database>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let path = database
            .path()
            .filter(|path| !path.is_empty())
            .map(PathBuf::from);
        let make_choice =
            |items: Vec<SharedString>, window: &mut Window, cx: &mut Context<Self>| {
                cx.new(|cx| SelectState::new(items, Some(IndexPath::default().row(0)), window, cx))
            };
        let kind = make_choice(
            vec![
                TransactionKind::Income.title().into(),
                TransactionKind::Expense.title().into(),
            ],
            window,
            cx,
        );
        let mode = make_choice(
            MODE_LABELS.into_iter().map(SharedString::from).collect(),
            window,
            cx,
        );
        let preset = make_choice(
            PRESET_LABELS.into_iter().map(SharedString::from).collect(),
            window,
            cx,
        );
        let currency = make_choice(
            Currency::ALL
                .iter()
                .map(|item| item.code().into())
                .collect(),
            window,
            cx,
        );
        let granularity = make_choice(
            ComparisonGranularity::ALL
                .iter()
                .map(|item| item.title().into())
                .collect(),
            window,
            cx,
        );
        let horizon = make_choice(
            HORIZON_LABELS.into_iter().map(SharedString::from).collect(),
            window,
            cx,
        );
        let dates = std::array::from_fn(|_| {
            cx.new(|cx| DatePickerState::new(window, cx).date_format(DATE_FORMAT))
        });
        let category = cx.new(|cx| {
            SelectState::new(
                vec![CategoryItem {
                    id: None,
                    label: ALL_CATEGORIES.to_owned(),
                }],
                Some(IndexPath::default().row(0)),
                window,
                cx,
            )
        });
        let make_table = |kind, window: &mut Window, cx: &mut Context<Self>| {
            let widths = load_widths(&database, kind);
            cx.new(|cx| {
                TableState::new(
                    ComparisonTable {
                        kind,
                        widths,
                        rows: Vec::new(),
                        sort: Some((0, ColumnSort::Ascending)),
                    },
                    window,
                    cx,
                )
                .col_movable(false)
            })
        };
        let period_table = make_table(TableKind::Periods, window, cx);
        let dynamics_table = make_table(TableKind::Dynamics, window, cx);
        let forecast_table = make_table(TableKind::Forecast, window, cx);
        let mut subscriptions = Vec::new();

        for picker in &dates {
            subscriptions.push(cx.subscribe_in(
                picker,
                window,
                |_, _, _: &DatePickerEvent, _, cx| cx.notify(),
            ));
        }
        for select in [&mode, &currency, &granularity, &horizon] {
            subscriptions.push(cx.subscribe_in(
                select,
                window,
                |_, _, _: &SelectEvent<Vec<SharedString>>, _, cx| cx.notify(),
            ));
        }
        subscriptions.push(cx.subscribe_in(
            &kind,
            window,
            |page: &mut Self, _, event: &SelectEvent<Vec<SharedString>>, window, cx| {
                let SelectEvent::Confirm(Some(label)) = event else {
                    return;
                };
                let kind = if label.as_ref() == TransactionKind::Expense.title() {
                    TransactionKind::Expense
                } else {
                    TransactionKind::Income
                };
                if kind != page.kind_value {
                    page.notice = None;
                    page.kind_value = kind;
                    page.category_id = None;
                    page.install_categories(Vec::new(), window, cx);
                    page.reload_categories(window, cx);
                }
                cx.notify();
            },
        ));
        subscriptions.push(cx.subscribe_in(
            &category,
            window,
            |page: &mut Self, _, event: &SelectEvent<Vec<CategoryItem>>, _, cx| {
                let SelectEvent::Confirm(value) = event;
                page.category_id = (*value).flatten();
                cx.notify();
            },
        ));
        subscriptions.push(cx.subscribe_in(
            &preset,
            window,
            |page: &mut Self, _, event: &SelectEvent<Vec<SharedString>>, window, cx| {
                let SelectEvent::Confirm(Some(label)) = event else {
                    return;
                };
                let Some(position) = PRESET_LABELS
                    .iter()
                    .position(|text| *text == label.as_ref())
                else {
                    return;
                };
                let Some(preset) = PRESETS[position] else {
                    return;
                };
                if let Some(DatePeriodRange::Bounded(from, to)) =
                    date_period_range(preset, Local::now().date_naive())
                {
                    if let Some(a) = Period::new(from, to) {
                        write_period(&page.dates[0], &page.dates[1], a, window, cx);
                    }
                }
                // Это команда, а не постоянный признак вручную редактируемых дат.
                select_row(&page.preset, 0, window, cx);
                cx.notify();
            },
        ));
        for (table, kind) in [
            (&period_table, TableKind::Periods),
            (&dynamics_table, TableKind::Dynamics),
            (&forecast_table, TableKind::Forecast),
        ] {
            subscriptions.push(cx.subscribe_in(
                table,
                window,
                move |page: &mut Self, _, event: &TableEvent, _, cx| {
                    if let TableEvent::ColumnWidthsChanged(widths) = event {
                        page.save_widths(kind, widths, cx);
                    }
                },
            ));
        }

        let mut page = Self {
            database,
            path,
            kind,
            kind_value: TransactionKind::Income,
            mode,
            preset,
            currency,
            granularity,
            horizon,
            dates,
            category,
            category_id: None,
            category_labels: Rc::new(HashMap::new()),
            tracker: RequestTracker::default(),
            period_table,
            dynamics_table,
            forecast_table,
            chart: None,
            chart_page: 0,
            chart_selected: None,
            notice: None,
            _subscriptions: subscriptions,
        };
        page.reset_filters(window, cx);
        page
    }

    pub(crate) fn reload(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.notice = None;
        self.reload_categories(window, cx);
        // Обновление данных извне не должно применять отредактированную форму.
        self.retry(window, cx);
    }

    fn install_categories(
        &mut self,
        tree: Vec<(i64, String)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut items = vec![CategoryItem {
            id: None,
            label: ALL_CATEGORIES.to_owned(),
        }];
        items.extend(tree.iter().map(|(id, label)| CategoryItem {
            id: Some(*id),
            label: label.clone(),
        }));
        let row = items
            .iter()
            .position(|item| item.id == self.category_id)
            .unwrap_or(0);
        if row == 0 && self.category_id.take().is_some() {
            self.notice = Some(
                "Категория больше недоступна. В форме выбраны все категории; отчёт не изменён."
                    .to_owned(),
            );
        }
        self.category_labels = Rc::new(tree.into_iter().collect());
        self.category.update(cx, |state, cx| {
            state.set_items(items, window, cx);
            state.set_selected_index(Some(IndexPath::default().row(row)), window, cx);
        });
    }

    fn reload_categories(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match finance_db::list_categories(&self.database, self.kind_value, true) {
            Ok(categories) => {
                self.install_categories(category_tree_labels(&categories), window, cx)
            }
            Err(_) => self.notice = Some("Не удалось обновить справочник категорий.".to_owned()),
        }
    }

    fn draft(&self, cx: &App) -> ComparisonFilters {
        ComparisonFilters {
            from: selected_date(self.dates[0].read(cx)),
            to: selected_date(self.dates[1].read(cx)),
            b_from: selected_date(self.dates[2].read(cx)),
            b_to: selected_date(self.dates[3].read(cx)),
            kind: self.kind_value,
            mode: match index(&self.mode, cx) {
                1 => ComparisonMode::Dynamics,
                2 => ComparisonMode::Forecast,
                _ => ComparisonMode::Periods,
            },
            category_id: self.category_id,
            currency: Currency::ALL
                .get(index(&self.currency, cx))
                .copied()
                .unwrap_or(Currency::Rub),
            granularity: ComparisonGranularity::ALL
                .get(index(&self.granularity, cx))
                .copied()
                .unwrap_or(ComparisonGranularity::Month),
            horizon: HORIZONS.get(index(&self.horizon, cx)).copied().unwrap_or(3),
        }
    }

    fn fill_months(&mut self, months: u32, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some((a, b)) = completed_months(Local::now().date_naive(), months) else {
            self.notice = Some("Не удалось определить даты календарного шаблона.".to_owned());
            cx.notify();
            return false;
        };
        write_period(&self.dates[0], &self.dates[1], a, window, cx);
        if self.draft(cx).mode == ComparisonMode::Periods {
            write_period(&self.dates[2], &self.dates[3], b, window, cx);
        }
        cx.notify();
        true
    }

    fn shift_b(&mut self, by_year: bool, window: &mut Window, cx: &mut Context<Self>) {
        let raw = self.draft(cx);
        let shifted = raw
            .from
            .zip(raw.to)
            .and_then(|(from, to)| Period::new(from, to))
            .and_then(|a| {
                if by_year {
                    year_back(a)
                } else {
                    previous_period(a)
                }
            });
        if let Some(b) = shifted {
            write_period(&self.dates[2], &self.dates[3], b, window, cx);
        } else {
            self.notice = Some("Не удалось определить даты периода B по периоду A.".to_owned());
        }
        cx.notify();
    }

    fn reset_filters(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.notice = None;
        self.kind_value = TransactionKind::Income;
        self.category_id = None;
        select_row(&self.kind, 0, window, cx);
        select_row(&self.mode, 0, window, cx);
        select_row(&self.preset, 0, window, cx);
        let rub = Currency::ALL
            .iter()
            .position(|item| *item == Currency::Rub)
            .unwrap_or(0);
        select_row(&self.currency, rub, window, cx);
        let month = ComparisonGranularity::ALL
            .iter()
            .position(|item| *item == ComparisonGranularity::Month)
            .unwrap_or(0);
        select_row(&self.granularity, month, window, cx);
        select_row(&self.horizon, 1, window, cx);
        self.install_categories(Vec::new(), window, cx);
        self.reload_categories(window, cx);
        if self.fill_months(1, window, cx) {
            self.apply(window, cx);
        }
    }

    fn can_apply(&self, query: ParsedComparisonFilters) -> bool {
        let same = self
            .tracker
            .requested
            .as_ref()
            .is_some_and(|request| request.filters == query);
        !same || (!self.tracker.loading && self.tracker.error.is_some())
    }

    fn apply(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Ok(filters) = parse_filters(&self.draft(cx)) else {
            return;
        };
        if self.can_apply(filters) {
            self.start(
                Request {
                    filters,
                    category_labels: Rc::clone(&self.category_labels),
                },
                window,
                cx,
            );
        }
    }

    fn retry(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(request) = self.tracker.requested.clone() {
            self.start(request, window, cx);
        }
    }

    fn start(&mut self, request: Request, window: &mut Window, cx: &mut Context<Self>) {
        let query = request.filters;
        let generation = self.tracker.start(request);
        let Some(path) = self.path.clone() else {
            self.tracker.accept(
                generation,
                Err("Не определён путь к локальной базе.".to_owned()),
            );
            cx.notify();
            return;
        };

        let today = Local::now().date_naive();
        let window_handle = window.window_handle();
        let task = cx
            .background_executor()
            .spawn(async move { build_result(&path, query, today) });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let succeeded = result.is_ok();
            let _ = window_handle.update(cx, |_, _, cx| {
                let _ = this.update(cx, |page, cx| {
                    if page.tracker.accept(generation, result) {
                        if succeeded {
                            page.update_widgets(cx);
                        }
                        cx.notify();
                    }
                });
            });
        })
        .detach();
        cx.notify();
    }

    fn table(&self, kind: TableKind) -> &ComparisonTableState {
        match kind {
            TableKind::Periods => &self.period_table,
            TableKind::Dynamics => &self.dynamics_table,
            TableKind::Forecast => &self.forecast_table,
        }
    }

    fn save_widths(&mut self, kind: TableKind, widths: &[Pixels], cx: &mut Context<Self>) {
        let spec = table_spec(kind);
        let widths: Vec<f32> = widths.iter().map(|value| f32::from(*value)).collect();
        if !valid_widths(&widths, &spec) {
            return;
        }
        let value = widths
            .iter()
            .map(|width| width.round().to_string())
            .collect::<Vec<_>>()
            .join(",");
        let changed = self.table(kind).update(cx, |table, cx| {
            if table.delegate_mut().widths == widths {
                return false;
            }
            table.delegate_mut().widths = widths;
            table.refresh(cx);
            true
        });
        if changed && finance_db::set_app_setting(&self.database, spec.key, &value).is_err() {
            self.notice = Some("Не удалось сохранить ширину колонок.".to_owned());
            cx.notify();
        }
    }

    fn update_widgets(&mut self, cx: &mut Context<Self>) {
        let Some((request, report)) = self.tracker.shown.as_ref() else {
            return;
        };
        let currency = request.filters.currency;
        let (kind, rows, chart) = match report {
            ComparisonResult::Periods(report) => {
                let (rows, chart) = period_widgets(report, currency, &request.category_labels);
                (TableKind::Periods, rows, chart)
            }
            ComparisonResult::Dynamics { rows, .. } => {
                let (rows, chart) = dynamics_widgets(rows, currency);
                (TableKind::Dynamics, rows, chart)
            }
            ComparisonResult::Forecast { history, estimates } => {
                let estimates = estimates.as_ref().map_or(&[][..], Vec::as_slice);
                let (rows, chart) = forecast_widgets(history, estimates, currency);
                (TableKind::Forecast, rows, chart)
            }
        };
        self.chart = Some(chart);
        self.chart_page = 0;
        self.chart_selected = None;
        self.table(kind).update(cx, |table, cx| {
            let delegate = table.delegate_mut();
            delegate.rows = rows;
            sort_rows(&mut delegate.rows, delegate.sort);
            table.refresh(cx);
            cx.notify();
        });
    }

    fn date_group(
        &self,
        title: &'static str,
        start: usize,
        error: Option<FilterIssue>,
        cx: &mut Context<Self>,
    ) -> Div {
        let mut fields = div().flex().gap_2();
        for (offset, label) in ["С", "По"].into_iter().enumerate() {
            let ix = start + offset;
            fields = fields.child(
                div()
                    .w(px(146.0))
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(div().text_size(px(12.0)).child(label))
                            .child(
                                Button::new(format!("comparison-clear-date-{ix}"))
                                    .small()
                                    .compact()
                                    .label("×")
                                    .tooltip("Очистить дату")
                                    .on_click(cx.listener(move |page, _, window, cx| {
                                        page.dates[ix].update(cx, |state, cx| {
                                            state.set_date(Date::Single(None), window, cx)
                                        });
                                        cx.notify();
                                    })),
                            ),
                    )
                    .child(
                        DatePicker::new(&self.dates[ix])
                            .small()
                            .placeholder("Выбрать дату"),
                    ),
            );
        }
        let mut group = div().flex().flex_col().gap_1().child(title).child(fields);
        if let Some(error) = error {
            group = group.child(
                div()
                    .w(px(300.0))
                    .text_size(px(12.0))
                    .text_color(cx.theme().danger)
                    .child(error.message()),
            );
        }
        group
    }

    fn render_filters(&self, cx: &mut Context<Self>) -> Div {
        let draft = self.draft(cx);
        let parsed = parse_filters(&draft);
        let issue = parsed.err();
        let a_valid = draft
            .from
            .zip(draft.to)
            .and_then(|(from, to)| Period::new(from, to))
            .is_some();
        let periods = draft.mode == ComparisonMode::Periods;
        let mut general = div()
            .flex()
            .flex_wrap()
            .items_start()
            .gap_2()
            .child(field(
                "Вид операций",
                128.0,
                Select::new(&self.kind).small(),
            ))
            .child(field("Режим", 180.0, Select::new(&self.mode).small()))
            .child(field("Валюта", 94.0, Select::new(&self.currency).small()))
            .child(field(
                "Категория",
                236.0,
                Select::new(&self.category).small(),
            ));
        match draft.mode {
            ComparisonMode::Periods => {}
            ComparisonMode::Dynamics => {
                general = general.child(field(
                    "Группировка",
                    136.0,
                    Select::new(&self.granularity).small(),
                ));
            }
            ComparisonMode::Forecast => {
                general =
                    general.child(field("Горизонт", 136.0, Select::new(&self.horizon).small()));
            }
        }

        let mut dates = div()
            .flex()
            .flex_wrap()
            .items_start()
            .gap_3()
            .child(self.date_group(
                if periods {
                    "Период A"
                } else {
                    "Период отчёта"
                },
                0,
                issue.filter(|issue| {
                    matches!(issue, FilterIssue::MissingA | FilterIssue::ReversedA)
                }),
                cx,
            ));
        if periods {
            dates = dates.child(self.date_group(
                "Период B",
                2,
                issue.filter(|issue| {
                    matches!(
                        issue,
                        FilterIssue::MissingB | FilterIssue::ReversedB | FilterIssue::Identical
                    )
                }),
                cx,
            ));
        }
        dates = dates.child(field(
            "Шаблон основного периода",
            188.0,
            Select::new(&self.preset).small(),
        ));

        let mut quick = div()
            .flex()
            .flex_wrap()
            .gap_2()
            .child(
                Button::new("comparison-full-month")
                    .small()
                    .label("Последний полный месяц")
                    .on_click(cx.listener(|page, _, window, cx| {
                        page.fill_months(1, window, cx);
                    })),
            )
            .child(
                Button::new("comparison-full-year")
                    .small()
                    .label("12 полных месяцев")
                    .on_click(cx.listener(|page, _, window, cx| {
                        page.fill_months(12, window, cx);
                    })),
            );
        if periods {
            quick = quick
                .child(
                    Button::new("comparison-previous")
                        .small()
                        .label("Предыдущие N дней")
                        .tooltip("Заполнить B диапазоном той же длины непосредственно перед A")
                        .disabled(!a_valid)
                        .on_click(
                            cx.listener(|page, _, window, cx| page.shift_b(false, window, cx)),
                        ),
                )
                .child(
                    Button::new("comparison-year-back")
                        .small()
                        .label("Год назад")
                        .disabled(!a_valid)
                        .on_click(
                            cx.listener(|page, _, window, cx| page.shift_b(true, window, cx)),
                        ),
                );
        }

        let dirty = self
            .tracker
            .requested
            .as_ref()
            .is_some_and(|request| parsed.ok() != Some(request.filters));
        let mut filters = div()
            .flex()
            .flex_col()
            .gap_2()
            .child(general)
            .child(dates)
            .child(quick);
        if issue == Some(FilterIssue::InvalidHorizon) {
            filters = filters.child(FilterIssue::InvalidHorizon.message());
        }
        if dirty {
            filters = filters.child(
                div()
                    .text_size(px(12.0))
                    .child("Настройки изменены. Отчёт обновится после нажатия «Применить»."),
            );
        }
        filters.child(
            div()
                .flex()
                .justify_end()
                .gap_2()
                .child(
                    Button::new("comparison-reset")
                        .small()
                        .label("Сбросить фильтры")
                        .on_click(
                            cx.listener(|page, _, window, cx| page.reset_filters(window, cx)),
                        ),
                )
                .child(
                    Button::new("comparison-apply")
                        .small()
                        .primary()
                        .label("Применить")
                        .disabled(!parsed.is_ok_and(|query| self.can_apply(query)))
                        .on_click(cx.listener(|page, _, window, cx| page.apply(window, cx))),
                ),
        )
    }

    fn table_frame(&self, kind: TableKind) -> impl IntoElement {
        let id = match kind {
            TableKind::Periods => "comparison-period-scroll",
            TableKind::Dynamics => "comparison-dynamics-scroll",
            TableKind::Forecast => "comparison-forecast-scroll",
        };
        div()
            .id(id)
            .h(px(TABLE_HEIGHT))
            .min_h(px(TABLE_HEIGHT))
            .flex_shrink_0()
            .w_full()
            .overflow_x_scrollbar()
            .child(DataTable::new(self.table(kind)).stripe(true).bordered(true))
    }

    fn render_report(
        &self,
        request: &Request,
        report: &ComparisonResult,
        cx: &mut Context<Self>,
    ) -> Div {
        let query = request.filters;
        let c = query.currency;
        let category = query.category_id.map_or_else(
            || ALL_CATEGORIES.to_owned(),
            |id| {
                request
                    .category_labels
                    .get(&id)
                    .cloned()
                    .unwrap_or_else(|| format!("Категория №{id}"))
            },
        );
        let mut panel = div()
            .flex()
            .flex_col()
            .gap_2()
            .w_full()
            .child(div().font_weight(FontWeight::BOLD).child(format!(
                "{} · {} · {category}",
                query.kind.title(),
                c.code()
            )))
            .child(
                div()
                    .text_size(px(12.0))
                    .child(format!("A: {}", period_label(query.a))),
            );

        if let Scope::Periods { b } = query.scope {
            panel = panel.child(
                div()
                    .text_size(px(12.0))
                    .child(format!("B: {}", period_label(b))),
            );
            if query.a.overlaps(b) {
                panel =
                    panel.child("Периоды пересекаются: операции на общих датах входят в A и B.");
            }
            if query.a.days() != b.days() {
                panel = panel.child(format!(
                    "Разная длительность: A — {} дн., B — {} дн. Сравниваются суммы за периоды.",
                    query.a.days(),
                    b.days(),
                ));
            }
        }

        let table_kind = match report {
            ComparisonResult::Periods(report) => {
                let total = &report.total;
                if total.count_a == 0 && total.count_b == 0 {
                    return panel.child(empty_report());
                }
                let b_desc = if total.count_b == 0 {
                    "Процент не рассчитан: в B нет операций.".to_owned()
                } else if total.amount_b.is_zero() {
                    "Процент не рассчитан: сумма B равна нулю.".to_owned()
                } else {
                    format!("К периоду B: {}", percentage(total.delta_percent, true))
                };
                panel = panel
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .gap_2()
                            .child(metric_with_secondary(
                                "Период A",
                                counted(total.amount_a, total.count_a, c),
                                (query.kind == TransactionKind::Expense).then(|| {
                                    format!(
                                        "Обязательные: {}",
                                        counted(total.regular_amount_a, total.regular_count_a, c)
                                    )
                                }),
                            ))
                            .child(metric_with_secondary(
                                "Период B",
                                counted(total.amount_b, total.count_b, c),
                                (query.kind == TransactionKind::Expense).then(|| {
                                    format!(
                                        "Обязательные: {}",
                                        counted(total.regular_amount_b, total.regular_count_b, c)
                                    )
                                }),
                            ))
                            .child(metric_with_secondary(
                                "Разница A − B",
                                signed_money(total.delta, c),
                                (query.kind == TransactionKind::Expense).then(|| {
                                    format!(
                                        "Обязательные: {} · операций: {:+}",
                                        signed_money(total.regular_delta, c),
                                        total.regular_count_a as i128
                                            - total.regular_count_b as i128
                                    )
                                }),
                            )),
                    )
                    .child(b_desc);
                TableKind::Periods
            }
            ComparisonResult::Dynamics { operations, .. } => {
                if *operations == 0 {
                    return panel.child(empty_report());
                }
                panel = panel.child(format!("Операций за период: {operations}."));
                if let Scope::Dynamics { granularity } = query.scope {
                    if let Some(note) = boundary_note(query.a, granularity) {
                        panel = panel.child(note);
                    }
                }
                TableKind::Dynamics
            }
            ComparisonResult::Forecast { history, estimates } => {
                if history.is_empty() {
                    return panel.child(empty_report());
                }
                if let Scope::Forecast { horizon } = query.scope {
                    panel = panel.child(format!(
                        "Горизонт: {horizon} мес. В графике — до {FORECAST_HISTORY_PREVIEW} \
                         последних интервалов истории; вся история — в таблице."
                    ));
                }
                if let Some(note) = boundary_note(query.a, ComparisonGranularity::Month) {
                    panel = panel.child(note);
                }
                match estimates {
                    Err(error) => {
                        panel = panel.child(selectable_message(
                            "comparison-forecast-error",
                            format!("Оценка недоступна: {error}"),
                            cx.theme().warning,
                        ));
                    }
                    Ok(rows) if rows.is_empty() => {
                        panel = panel.child("Оценка для выбранных условий не рассчитана.");
                    }
                    Ok(rows) => {
                        if let Some(first) = rows.first() {
                            panel = panel.child(forecast_base(first));
                        }
                    }
                }
                panel = panel.child("Прогноз — оценка. Он не добавляет операции в базу.");
                TableKind::Forecast
            }
        };
        if let Some(chart) = &self.chart {
            panel = panel.child(chart.render(c, self.chart_page, self.chart_selected, cx));
        }
        panel
            .child(
                div()
                    .font_weight(FontWeight::BOLD)
                    .child(format!("Полная таблица · {}", c.code())),
            )
            .child(div().text_size(px(12.0)).child(
                "«—» означает отсутствие операций или неприменимый показатель, а не нулевую сумму.",
            ))
            .child(self.table_frame(table_kind))
    }
}

fn field(label: &'static str, width: f32, control: impl IntoElement) -> Div {
    div()
        .w(px(width))
        .flex()
        .flex_col()
        .gap_1()
        .child(div().text_size(px(12.0)).child(label))
        .child(control)
}

fn metric_with_secondary(title: &'static str, value: String, secondary: Option<String>) -> Div {
    let metric = div()
        .flex_1()
        .min_w(px(190.0))
        .flex()
        .flex_col()
        .gap_1()
        .p_2()
        .child(div().text_size(px(12.0)).child(title))
        .child(div().font_weight(FontWeight::BOLD).child(value));
    if let Some(secondary) = secondary {
        metric.child(div().text_size(px(12.0)).child(secondary))
    } else {
        metric
    }
}

fn empty_report() -> Div {
    div()
        .flex()
        .flex_col()
        .gap_1()
        .p_2()
        .child(
            div()
                .font_weight(FontWeight::BOLD)
                .child("По выбранным условиям операций нет."),
        )
        .child(
            "Можно выбрать «12 полных месяцев», другую валюту или все категории. \
             Затем нажмите «Применить».",
        )
}

fn boundary_note(period: Period, granularity: ComparisonGranularity) -> Option<&'static str> {
    let next = period.to.succ_opt();
    if granularity == ComparisonGranularity::Week
        && (period.from.weekday() != Weekday::Mon
            || next.is_some_and(|d| d.weekday() != Weekday::Mon))
    {
        Some("Выбранные даты обрезают календарную неделю. Сравнивайте такие интервалы с осторожностью.")
    } else if granularity == ComparisonGranularity::Month
        && (period.from.day() != 1 || next.is_some_and(|d| d.day() != 1))
    {
        Some("Выбранные даты обрезают календарный месяц. Суммы показаны только внутри диапазона.")
    } else {
        None
    }
}

fn period_widgets(
    report: &PeriodComparisonReport,
    currency: Currency,
    labels: &HashMap<i64, String>,
) -> (Vec<TableRow>, Chart) {
    let mut rows = Vec::with_capacity(report.rows.len() + 1);
    let mut pairs = Vec::with_capacity(report.rows.len());
    let t = &report.total;
    for row in &report.rows {
        let label = labels
            .get(&row.category_id)
            .cloned()
            .unwrap_or_else(|| row.category_name.clone());
        let percent = denominator(row.amount_b, row.count_b, row.delta_percent);
        let share_a = denominator(t.amount_a, t.count_a, Some(row.share_a_percent));
        let share_b = denominator(t.amount_b, t.count_b, Some(row.share_b_percent));
        let delta_label = signed_money(row.delta, currency);
        let base = if row.count_b == 0 {
            "в B нет операций".to_owned()
        } else if row.amount_b.is_zero() {
            "сумма B равна нулю".to_owned()
        } else {
            percentage(percent, true)
        };
        pairs.push(Pair {
            id: row.category_id,
            label: label.clone(),
            a: row.amount_a,
            b: row.amount_b,
            delta_label: delta_label.clone(),
            detail: format!(
                "{label} · A: {} · B: {} · Δ {delta_label} · к B: {base} · доля A: {} · доля B: {}",
                counted(row.amount_a, row.count_a, currency),
                counted(row.amount_b, row.count_b, currency),
                percentage(share_a, false),
                percentage(share_b, false),
            ),
        });
        rows.push(TableRow::new(
            format!("category-{}-{}", currency.code(), row.category_id),
            vec![
                label.clone(),
                amount_cell(row.amount_a, row.count_a),
                amount_cell(row.amount_b, row.count_b),
                delta_label,
                percentage(percent, true),
                percentage(share_a, false),
                percentage(share_b, false),
            ],
            vec![
                SortValue::Text(label),
                SortValue::Amount(row.amount_a),
                SortValue::Amount(row.amount_b),
                SortValue::Amount(row.delta),
                SortValue::OptionalAmount(percent),
                SortValue::OptionalAmount(share_a),
                SortValue::OptionalAmount(share_b),
            ],
        ));
    }
    let total_percent = denominator(t.amount_b, t.count_b, t.delta_percent);
    let mut total = TableRow::new(
        format!("total-{}", currency.code()),
        vec![
            "Итого".to_owned(),
            amount_cell(t.amount_a, t.count_a),
            amount_cell(t.amount_b, t.count_b),
            signed_money(t.delta, currency),
            percentage(total_percent, true),
            String::new(),
            String::new(),
        ],
        vec![
            SortValue::Text("Итого".to_owned()),
            SortValue::Amount(t.amount_a),
            SortValue::Amount(t.amount_b),
            SortValue::Amount(t.delta),
            SortValue::OptionalAmount(total_percent),
            SortValue::OptionalAmount(None),
            SortValue::OptionalAmount(None),
        ],
    );
    total.total = true;
    rows.push(total);
    (rows, Chart::pairs(pairs))
}

fn optional_delta(delta: Option<Decimal>, currency: Currency) -> String {
    delta.map_or_else(|| "—".to_owned(), |delta| signed_money(delta, currency))
}

fn dynamics_widgets(rows: &[DynamicsRow], currency: Currency) -> (Vec<TableRow>, Chart) {
    let mut table = Vec::with_capacity(rows.len());
    let mut points = Vec::with_capacity(rows.len());
    for (ix, row) in rows.iter().enumerate() {
        let bucket = &row.bucket;
        let previous = ix.checked_sub(1).and_then(|index| rows.get(index));
        let percent = previous.and_then(|p| {
            denominator(
                p.bucket.amount,
                p.bucket.transaction_count,
                row.delta_percent,
            )
        });
        let reason = match previous {
            None => "нет предыдущего интервала".to_owned(),
            Some(p) if p.bucket.transaction_count == 0 => "ранее не было операций".to_owned(),
            Some(p) if p.bucket.amount.is_zero() => "предыдущая сумма равна нулю".to_owned(),
            _ => percentage(percent, true),
        };
        let delta = optional_delta(row.delta, currency);
        points.push(Point {
            label: bucket.label.clone(),
            amount: bucket.amount,
            count: Some(bucket.transaction_count),
            estimate: false,
            detail: format!(
                "{} · {} · Δ {delta} · к предыдущему интервалу: {reason}",
                bucket.label,
                counted(bucket.amount, bucket.transaction_count, currency)
            ),
        });
        table.push(TableRow::new(
            format!("interval-{ix}"),
            vec![
                bucket.label.clone(),
                bucket.transaction_count.to_string(),
                amount_cell(bucket.amount, bucket.transaction_count),
                delta,
                percentage(percent, true),
            ],
            vec![
                SortValue::Index(ix),
                SortValue::Count(bucket.transaction_count),
                SortValue::Amount(bucket.amount),
                SortValue::OptionalAmount(row.delta),
                SortValue::OptionalAmount(percent),
            ],
        ));
    }
    (table, Chart::time(points, false))
}

fn forecast_base(row: &ForecastRow) -> String {
    format!(
        "Взвешенное среднее · полных месяцев: {} · сумма весов: {}",
        row.base_bucket_count, row.base_weight_sum,
    )
}

fn forecast_widgets(
    history: &[DynamicsRow],
    estimates: &[ForecastRow],
    currency: Currency,
) -> (Vec<TableRow>, Chart) {
    let mut table = Vec::with_capacity(history.len() + estimates.len());
    let mut points = Vec::new();
    let preview_start = history.len().saturating_sub(FORECAST_HISTORY_PREVIEW);
    for (ix, row) in history.iter().enumerate() {
        let bucket = &row.bucket;
        let base = format!("Операций: {}", bucket.transaction_count);
        if ix >= preview_start {
            points.push(Point {
                label: bucket.label.clone(),
                amount: bucket.amount,
                count: Some(bucket.transaction_count),
                estimate: false,
                detail: format!(
                    "{} · внесённые операции: {}",
                    bucket.label,
                    counted(bucket.amount, bucket.transaction_count, currency)
                ),
            });
        }
        table.push(forecast_table_row(
            ix,
            &bucket.label,
            false,
            (bucket.transaction_count > 0).then_some(bucket.amount),
            base,
        ));
    }
    for (ix, row) in estimates.iter().enumerate() {
        let base = forecast_base(row);
        points.push(Point {
            label: row.label.clone(),
            amount: row.estimate,
            count: None,
            estimate: true,
            detail: format!(
                "{} · оценка: {} · {base}",
                row.label,
                money(row.estimate, currency)
            ),
        });
        table.push(forecast_table_row(
            history.len() + ix,
            &row.label,
            true,
            Some(row.estimate),
            base,
        ));
    }
    (table, Chart::time(points, true))
}

fn forecast_table_row(
    index: usize,
    label: &str,
    estimate: bool,
    value: Option<Decimal>,
    base: String,
) -> TableRow {
    let kind = if estimate { "Оценка" } else { "Факт" };
    TableRow::new(
        format!("forecast-{index}"),
        vec![
            label.to_owned(),
            kind.to_owned(),
            value.map_or_else(|| "—".to_owned(), decimal_text),
            base.clone(),
        ],
        vec![
            SortValue::Index(index),
            SortValue::Text(kind.to_owned()),
            SortValue::OptionalAmount(value),
            SortValue::Text(base),
        ],
    )
}

impl Render for ComparisonPage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let danger = cx.theme().danger;
        let muted = cx.theme().muted_foreground;
        let filters = self.render_filters(cx);
        let mut body = div().w_full().flex().flex_col().gap_3().p_2();
        if let Some(notice) = &self.notice {
            body = body.child(selectable_message(
                "comparison-notice",
                notice.clone(),
                danger,
            ));
        }
        if self.tracker.loading {
            body = body.child(if self.tracker.shown.is_some() {
                "Обновляем отчёт… Ниже последний успешно рассчитанный результат."
            } else {
                "Загружаем операции и рассчитываем отчёт…"
            });
        } else if let Some(error) = &self.tracker.error {
            body = body
                .child(selectable_message(
                    "comparison-error",
                    error.clone(),
                    danger,
                ))
                .child(
                    Button::new("comparison-retry")
                        .small()
                        .label("Повторить запрос")
                        .on_click(cx.listener(|page, _, window, cx| page.retry(window, cx))),
                );
            if self.tracker.shown.is_some() {
                body = body.child("Ниже последний успешно рассчитанный результат.");
            }
        }
        if let Some((request, report)) = &self.tracker.shown {
            body = body.child(self.render_report(request, report, cx));
        } else if !self.tracker.loading && self.tracker.error.is_none() {
            body = body.child("Выберите даты и нажмите «Применить», чтобы построить отчёт.");
        }
        div()
            .size_full()
            .min_h_0()
            .flex()
            .flex_col()
            .gap_2()
            .child(filters)
            .child(
                div()
                    .id("comparison-body-scroll")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scrollbar()
                    .child(body),
            )
            .child(selectable_message(
                "comparison-footer",
                "Границы дат включены. Отчёт использует одну валюту без конвертации.",
                muted,
            ))
    }
}

#[cfg(test)]
mod tests {
    use super::{
        amount_cell, denominator, forecast_table_row, sort_rows, SortValue, TableRow, TABLE_HEIGHT,
        TABLE_ROW_HEIGHT,
    };
    use gpui_kit::component::table::ColumnSort;
    use rust_decimal::Decimal;

    #[test]
    fn comparison_distinguishes_missing_operation_and_zero_amount() {
        assert_eq!(amount_cell(Decimal::ZERO, 0), "—");
        assert_eq!(amount_cell(Decimal::ZERO, 1), "0.00");
        assert_eq!(denominator(Decimal::ZERO, 1, Some(Decimal::ONE)), None);
    }

    #[test]
    fn comparison_sorts_numeric_values_and_keeps_total_last() {
        let row = |id: &str, value: i64| {
            TableRow::new(
                id.to_owned(),
                vec![value.to_string()],
                vec![SortValue::Amount(Decimal::from(value))],
            )
        };
        let mut total = row("total", 100);
        total.total = true;
        let mut rows = vec![row("small", 5), row("large", 20), total];
        sort_rows(&mut rows, Some((0, ColumnSort::Descending)));
        assert_eq!(rows[0].id, "large");
        assert_eq!(rows[1].id, "small");
        assert_eq!(rows[2].id, "total");
    }

    #[test]
    fn comparison_month_sort_does_not_depend_on_display_label() {
        let mut rows = vec![
            forecast_table_row(1, "01.2027", true, Some(Decimal::ONE), String::new()),
            forecast_table_row(0, "12.2026", false, Some(Decimal::ONE), String::new()),
        ];
        sort_rows(&mut rows, Some((0, ColumnSort::Ascending)));
        assert_eq!(rows[0].cells[0], "12.2026");
    }

    #[test]
    fn comparison_table_keeps_a_bounded_viewport() {
        assert_eq!(TABLE_HEIGHT, TABLE_ROW_HEIGHT * 11.0);
    }
}
