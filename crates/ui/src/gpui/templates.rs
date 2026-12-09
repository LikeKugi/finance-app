//! Страница «Шаблоны»: управление сохранёнными наборами полей для новых доходов и расходов.
//! Шаблон не создаёт операций и не меняет балансы; он только хранит значения для подстановки.

use std::rc::Rc;

use chrono::NaiveDate;
use finance_core::{
    parse_amount_expression, Category, Currency, DomainError, ExpensePlace, OperationTemplate,
    OperationTemplateDetails, PaymentCardType, PaymentDocument, TransactionKind,
};
use finance_db::Database;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::calendar::Date;
use gpui_kit::component::date_picker::{DatePicker, DatePickerEvent, DatePickerState};
use gpui_kit::component::dialog::{AlertDialog, Dialog};
use gpui_kit::component::input::{Input, InputEvent, InputState, Textarea, TextareaState};
use gpui_kit::component::select::{Select, SelectEvent, SelectItem, SelectState};
use gpui_kit::component::table::{
    Column, ColumnFixed, ColumnSort, DataTable, TableDelegate, TableEvent, TableState,
};
use gpui_kit::component::tooltip::Tooltip as ComponentTooltip;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Icon, IconName, IndexPath, Sizable as _, WindowExt as _,
};
use gpui_kit::prelude::{FluentBuilder as _, StatefulInteractiveElement};
use gpui_kit::*;

use super::helpers::{card_label, expense_place_label, format_currency, DATE_FORMAT};
use super::selectable::{
    selectable_message, selectable_right_aligned_table_cell, selectable_table_cell, selectable_text,
};
use super::support::{category_tree_labels, DIVISION_ROUNDING_WARNING};

const NOT_SET_LABEL: &str = "Не подставлять";
const ALL_LABEL: &str = "Все";
const KIND_FILTER_LABELS: [&str; 3] = [ALL_LABEL, "Расходы", "Доходы"];
const KIND_FORM_LABELS: [&str; 2] = ["Доход", "Расход"];
const RATE_LABELS: [&str; 3] = [NOT_SET_LABEL, "Включить", "Выключить"];
const HEADERS: [&str; 6] = [
    "Название",
    "Вид",
    "Категория",
    "Сумма / Валюта",
    "Карта / Место покупки",
    "Действия",
];
const DEFAULT_WIDTHS: [f32; 6] = [190.0, 90.0, 220.0, 170.0, 260.0, 170.0];
const MIN_WIDTH: f32 = 70.0;
const MAX_WIDTH: f32 = 600.0;
const ACTIONS_WIDTH: f32 = 170.0;
const WIDTHS_KEY: &str = "table_columns.templates.v1";
const FOOTER_NOTE: &str = "Шаблоны — вспомогательные наборы полей для упрощения формирования доходов и расходов. Они не создают операции и не меняют балансы.";

type Choice = Entity<SelectState<Vec<TemplateItem>>>;

#[derive(Clone)]
struct TemplateItem {
    id: usize,
    scope: &'static str,
    label: String,
    tooltip: Option<String>,
}

impl SelectItem for TemplateItem {
    type Value = String;

    fn title(&self) -> SharedString {
        self.label.clone().into()
    }

    fn value(&self) -> &Self::Value {
        &self.label
    }

    fn render(&self, _window: &mut Window, _cx: &mut App) -> impl IntoElement {
        let tooltip = self.tooltip.clone();
        div()
            .id((self.scope, self.id))
            .w_full()
            .when_some(tooltip, |element, tooltip| {
                element.tooltip(move |window, cx| {
                    ComponentTooltip::new(tooltip.clone()).build(window, cx)
                })
            })
            .child(self.label.clone())
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct FormValues {
    kind: TransactionKind,
    name: String,
    operation_date: Option<NaiveDate>,
    amount: String,
    currency: Option<Currency>,
    category_id: Option<i64>,
    card_id: Option<i64>,
    expense_place_id: Option<i64>,
    affects_deposit_rate: Option<bool>,
    comment: String,
}

impl FormValues {
    fn from_template(template: &OperationTemplate) -> Self {
        Self {
            kind: template.kind,
            name: template.name.clone(),
            operation_date: template.operation_date,
            amount: template
                .amount
                .map_or_else(String::new, |amount| amount.to_string()),
            currency: template.currency,
            category_id: template.income_category_id.or(template.expense_category_id),
            card_id: template.payment_document_id,
            expense_place_id: template.expense_place_id,
            affects_deposit_rate: template.affects_deposit_rate,
            comment: template.comment.clone().unwrap_or_default(),
        }
    }

    fn new() -> Self {
        Self {
            kind: TransactionKind::Income,
            name: String::new(),
            operation_date: None,
            amount: String::new(),
            currency: None,
            category_id: None,
            card_id: None,
            expense_place_id: None,
            affects_deposit_rate: None,
            comment: String::new(),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct FormErrors {
    name: Option<String>,
    amount: Option<String>,
    category: Option<String>,
    card: Option<String>,
    rate: Option<String>,
    general: Option<String>,
}

impl FormErrors {
    fn is_empty(&self) -> bool {
        self.name.is_none()
            && self.amount.is_none()
            && self.category.is_none()
            && self.card.is_none()
            && self.rate.is_none()
            && self.general.is_none()
    }
}
fn plain_items(scope: &'static str, labels: &[&str]) -> Vec<TemplateItem> {
    labels
        .iter()
        .enumerate()
        .map(|(id, label)| TemplateItem {
            id,
            scope,
            label: (*label).to_owned(),
            tooltip: None,
        })
        .collect()
}

fn labeled_items(scope: &'static str, labels: Vec<String>) -> Vec<TemplateItem> {
    labels
        .into_iter()
        .enumerate()
        .map(|(id, label)| TemplateItem {
            id,
            scope,
            tooltip: Some(label.clone()),
            label,
        })
        .collect()
}

fn selected_row(state: &Choice, cx: &App) -> Option<usize> {
    state.read(cx).selected_index(cx).map(|index| index.row)
}

fn selected_value<T: Copy>(choice: &Choice, values: &[Option<T>], cx: &App) -> Option<T> {
    selected_row(choice, cx)
        .and_then(|row| values.get(row).copied())
        .flatten()
}

fn selected_date(state: &DatePickerState) -> Option<NaiveDate> {
    match state.date() {
        Date::Single(date) => date,
        Date::Range(_, _) => None,
    }
}

fn kind_filter(row: Option<usize>) -> Option<TransactionKind> {
    match row {
        Some(1) => Some(TransactionKind::Expense),
        Some(2) => Some(TransactionKind::Income),
        _ => None,
    }
}

fn kind_form(row: Option<usize>) -> TransactionKind {
    if row == Some(1) {
        TransactionKind::Expense
    } else {
        TransactionKind::Income
    }
}

fn kind_label(kind: TransactionKind) -> &'static str {
    match kind {
        TransactionKind::Income => "Доход",
        TransactionKind::Expense => "Расход",
    }
}

fn category_path(categories: &[Category], id: i64) -> Option<String> {
    category_tree_labels(categories)
        .into_iter()
        .find(|(category_id, _)| *category_id == id)
        .map(|(_, path)| path)
}

fn category_options(categories: &[Category]) -> (Vec<TemplateItem>, Vec<Option<i64>>) {
    let mut items = vec![TemplateItem {
        id: 0,
        scope: "template-category",
        label: NOT_SET_LABEL.to_owned(),
        tooltip: None,
    }];
    let mut ids = vec![None];
    for (id, path) in category_tree_labels(categories) {
        let active = categories
            .iter()
            .any(|category| category.id == id && category.is_active);
        let label = if active {
            path.clone()
        } else {
            format!("{path} (неактивная)")
        };
        items.push(TemplateItem {
            id: ids.len(),
            scope: "template-category",
            label,
            tooltip: Some(path),
        });
        ids.push(Some(id));
    }
    (items, ids)
}

fn currency_options(
    currencies: &[finance_core::CurrencyDefinition],
    extra: Option<Currency>,
) -> (Vec<TemplateItem>, Vec<Option<Currency>>) {
    let mut codes: Vec<String> = currencies
        .iter()
        .map(|currency| currency.code.clone())
        .collect();
    if let Some(currency) = extra {
        codes.push(currency.code().to_owned());
    }
    codes.sort();
    codes.dedup();
    let mut supported: Vec<Currency> = Currency::ALL
        .iter()
        .copied()
        .filter(|currency| codes.iter().any(|code| code == currency.code()))
        .collect();
    if let Some(currency) = extra {
        if !supported.contains(&currency) {
            supported.push(currency);
        }
    }
    supported.sort_by_key(|currency| currency.code());
    let mut items = vec![TemplateItem {
        id: 0,
        scope: "template-currency",
        label: NOT_SET_LABEL.to_owned(),
        tooltip: None,
    }];
    let mut values = vec![None];
    for currency in supported {
        let code = currency.code().to_owned();
        items.push(TemplateItem {
            id: values.len(),
            scope: "template-currency",
            label: code.clone(),
            tooltip: Some(code),
        });
        values.push(Some(currency));
    }
    (items, values)
}

fn card_options(
    cards: &[PaymentDocument],
    kind: TransactionKind,
    selected_id: Option<i64>,
) -> (Vec<TemplateItem>, Vec<Option<i64>>) {
    let mut items = vec![TemplateItem {
        id: 0,
        scope: "template-card",
        label: NOT_SET_LABEL.to_owned(),
        tooltip: None,
    }];
    let mut ids = vec![None];
    let mut available: Vec<&PaymentDocument> = cards
        .iter()
        .filter(|card| kind != TransactionKind::Income || card.card_type == PaymentCardType::Debit)
        .collect();
    if let Some(id) = selected_id {
        if !available.iter().any(|card| card.id == id) {
            if let Some(card) = cards.iter().find(|card| card.id == id) {
                available.push(card);
            }
        }
    }
    available.sort_by_key(|card| card_label(card));
    for card in available {
        let mut label = card_label(card);
        if selected_id == Some(card.id)
            && kind == TransactionKind::Income
            && card.card_type != PaymentCardType::Debit
        {
            label.push_str(" (не подходит для дохода)");
        }
        items.push(TemplateItem {
            id: ids.len(),
            scope: "template-card",
            tooltip: Some(card_label(card)),
            label,
        });
        ids.push(Some(card.id));
    }
    (items, ids)
}

fn place_options(places: &[ExpensePlace]) -> (Vec<TemplateItem>, Vec<Option<i64>>) {
    let mut items = vec![TemplateItem {
        id: 0,
        scope: "template-place",
        label: NOT_SET_LABEL.to_owned(),
        tooltip: None,
    }];
    let mut ids = vec![None];
    for place in places {
        items.push(TemplateItem {
            id: ids.len(),
            scope: "template-place",
            tooltip: Some(expense_place_label(place)),
            label: place.name.clone(),
        });
        ids.push(Some(place.id));
    }
    (items, ids)
}

fn index_for_id<T: PartialEq + Clone>(values: &[Option<T>], id: Option<T>) -> usize {
    id.and_then(|id| values.iter().position(|value| value == &Some(id.clone())))
        .unwrap_or(0)
}

fn validate_form_values(
    values: &FormValues,
    income_categories: &[Category],
    expense_categories: &[Category],
    cards: &[PaymentDocument],
) -> Result<OperationTemplateDetails, Box<FormErrors>> {
    let mut errors = FormErrors::default();
    let name = values.name.trim().to_owned();
    if name.is_empty() {
        errors.name = Some("Введите название шаблона".to_owned());
    }

    let amount = if values.amount.trim().is_empty() {
        None
    } else {
        match parse_amount_expression(&values.amount) {
            Ok(amount) => Some(amount),
            Err(_) => {
                errors.amount = Some("Введите корректную сумму или выражение".to_owned());
                None
            }
        }
    };

    if let Some(category_id) = values.category_id {
        let categories = match values.kind {
            TransactionKind::Income => income_categories,
            TransactionKind::Expense => expense_categories,
        };
        match categories
            .iter()
            .find(|category| category.id == category_id)
        {
            Some(category) if category.is_active => {}
            Some(_) => errors.category = Some("Выберите активную категорию".to_owned()),
            None => errors.category = Some("Категория не найдена в справочнике".to_owned()),
        }
    }

    let card = values
        .card_id
        .and_then(|id| cards.iter().find(|card| card.id == id));
    if values.card_id.is_some() && card.is_none() {
        errors.card = Some("Карта не найдена в справочнике".to_owned());
    }
    if let Some(card) = card {
        if values.kind == TransactionKind::Income && card.card_type != PaymentCardType::Debit {
            errors.card = Some("Для дохода подходит только дебетовая карта".to_owned());
        }
        if let Some(currency) = values.currency {
            if card.currency != Some(currency) {
                errors.card = Some("Валюта карты не совпадает с валютой шаблона".to_owned());
            }
        }
        let rate_ok = rate_eligible(card);
        if values.affects_deposit_rate == Some(true) && !rate_ok {
            errors.rate = Some(
                "Для учёта выберите дебетовую карту с включённым влиянием на ставку и связанными накоплениями"
                    .to_owned(),
            );
        }
    } else if values.affects_deposit_rate == Some(true) {
        errors.rate = Some("Сначала выберите подходящую карту".to_owned());
    }

    if !errors.is_empty() {
        return Err(Box::new(errors));
    }

    let details = OperationTemplateDetails {
        kind: values.kind,
        name,
        operation_date: values.operation_date,
        amount,
        currency: values.currency,
        income_category_id: (values.kind == TransactionKind::Income)
            .then_some(values.category_id)
            .flatten(),
        expense_category_id: (values.kind == TransactionKind::Expense)
            .then_some(values.category_id)
            .flatten(),
        payment_document_id: values.card_id,
        expense_place_id: (values.kind == TransactionKind::Expense)
            .then_some(values.expense_place_id)
            .flatten(),
        affects_deposit_rate: (values.kind == TransactionKind::Expense)
            .then_some(values.affects_deposit_rate)
            .flatten(),
        comment: Some(values.comment.trim().to_owned()).filter(|text| !text.is_empty()),
    };
    if let Err(error) = details.validate() {
        errors.general = Some(if matches!(error, DomainError::InvalidOperationTemplate) {
            "Заполните хотя бы одно поле операции".to_owned()
        } else {
            error.to_string()
        });
        return Err(Box::new(errors));
    }
    Ok(details)
}

fn amount_label(template: &OperationTemplate) -> String {
    match (template.amount, template.currency) {
        (Some(amount), Some(currency)) => {
            format!("{} {}", format_currency(&amount, 2), currency.code())
        }
        (Some(amount), None) => format_currency(&amount, 2),
        (None, Some(currency)) => currency.code().to_owned(),
        (None, None) => "—".to_owned(),
    }
}

fn endpoint_label(
    template: &OperationTemplate,
    cards: &[PaymentDocument],
    places: &[ExpensePlace],
) -> String {
    let card = template
        .payment_document_id
        .and_then(|id| cards.iter().find(|card| card.id == id))
        .map(card_label);
    let place = template
        .expense_place_id
        .and_then(|id| places.iter().find(|place| place.id == id))
        .map(|place| place.name.clone());
    match (place, card) {
        (Some(place), Some(card)) => format!("{place}, {card}"),
        (Some(place), None) => place,
        (None, Some(card)) => card,
        (None, None) => "—".to_owned(),
    }
}

fn kind_sort_key(kind: TransactionKind) -> u8 {
    match kind {
        TransactionKind::Income => 0,
        TransactionKind::Expense => 1,
    }
}

fn sort_templates(
    rows: &mut [OperationTemplate],
    sort: Option<(usize, ColumnSort)>,
    income_categories: &[Category],
    expense_categories: &[Category],
    cards: &[PaymentDocument],
    places: &[ExpensePlace],
) {
    let category = |template: &OperationTemplate| {
        let categories = match template.kind {
            TransactionKind::Income => income_categories,
            TransactionKind::Expense => expense_categories,
        };
        template
            .income_category_id
            .or(template.expense_category_id)
            .and_then(|id| category_path(categories, id))
            .unwrap_or_default()
    };
    rows.sort_by(|left, right| {
        let ordering = match sort.map(|(column, _)| column) {
            Some(1) => kind_sort_key(left.kind).cmp(&kind_sort_key(right.kind)),
            Some(2) => category(left).cmp(&category(right)),
            Some(3) => left.amount.cmp(&right.amount).then_with(|| {
                left.currency
                    .map(|value| value.code())
                    .cmp(&right.currency.map(|value| value.code()))
            }),
            Some(4) => {
                endpoint_label(left, cards, places).cmp(&endpoint_label(right, cards, places))
            }
            _ => left.name.to_lowercase().cmp(&right.name.to_lowercase()),
        };
        let ordering = if sort.is_some_and(|(_, direction)| direction == ColumnSort::Descending) {
            ordering.reverse()
        } else {
            ordering
        };
        ordering.then_with(|| left.id.cmp(&right.id))
    });
}

fn format_widths(widths: &[f32]) -> String {
    widths
        .iter()
        .map(|width| width.round().to_string())
        .collect::<Vec<_>>()
        .join(",")
}

fn widths_with_fixed_actions(widths: &[f32]) -> Option<Vec<f32>> {
    if widths.len() != HEADERS.len()
        || widths
            .iter()
            .any(|width| !width.is_finite() || !(MIN_WIDTH..=MAX_WIDTH).contains(width))
    {
        return None;
    }
    let mut widths = widths.to_vec();
    widths[HEADERS.len() - 1] = ACTIONS_WIDTH;
    Some(widths)
}

fn load_widths(database: &Database) -> Vec<f32> {
    match finance_db::get_app_setting(database, WIDTHS_KEY) {
        Ok(Some(value)) => widths_with_fixed_actions(
            &value
                .split(',')
                .map(str::trim)
                .map(str::parse::<f32>)
                .collect::<Result<Vec<_>, _>>()
                .unwrap_or_default(),
        )
        .unwrap_or_else(|| {
            eprintln!("Некорректная сохранённая ширина колонок шаблонов; использованы значения по умолчанию");
            DEFAULT_WIDTHS.to_vec()
        }),
        Ok(None) => DEFAULT_WIDTHS.to_vec(),
        Err(error) => {
            eprintln!("Не удалось прочитать ширину колонок шаблонов: {error}");
            DEFAULT_WIDTHS.to_vec()
        }
    }
}

struct TemplateForm {
    id: Option<i64>,
    initial: FormValues,
    errors: FormErrors,
    name: Entity<InputState>,
    date: Entity<DatePickerState>,
    amount: Entity<InputState>,
    comment: Entity<TextareaState>,
    kind_select: Choice,
    currency_select: Choice,
    category_select: Choice,
    card_select: Choice,
    place_select: Choice,
    rate_select: Choice,
    currency_values: Vec<Option<Currency>>,
    category_ids: Vec<Option<i64>>,
    card_ids: Vec<Option<i64>>,
    place_ids: Vec<Option<i64>>,
    rate_values: Vec<Option<bool>>,
}

struct TemplatesTable {
    page: WeakEntity<TemplatesPage>,
    rows: Vec<OperationTemplate>,
    income_categories: Vec<Category>,
    expense_categories: Vec<Category>,
    cards: Vec<PaymentDocument>,
    places: Vec<ExpensePlace>,
    widths: Vec<f32>,
    sort: Option<(usize, ColumnSort)>,
    has_filters: bool,
}

pub(crate) struct TemplatesPage {
    database: Rc<Database>,
    income_categories: Vec<Category>,
    expense_categories: Vec<Category>,
    places: Vec<ExpensePlace>,
    cards: Vec<PaymentDocument>,
    currencies: Vec<finance_core::CurrencyDefinition>,
    templates: Vec<OperationTemplate>,
    table: Entity<TableState<TemplatesTable>>,
    search: Entity<InputState>,
    kind_filter: Choice,
    message: Option<String>,
    form: Option<TemplateForm>,
    confirm_discard: bool,
    _subscriptions: Vec<Subscription>,
}

impl TemplatesPage {
    pub(crate) fn new(database: Rc<Database>, window: &mut Window, cx: &mut App) -> Entity<Self> {
        cx.new(|cx| {
            let search = cx.new(|cx| InputState::new(window, cx).placeholder("Поиск по названию"));
            let kind_filter = cx.new(|cx| {
                SelectState::new(
                    plain_items("template-filter-kind", &KIND_FILTER_LABELS),
                    Some(IndexPath::default().row(0)),
                    window,
                    cx,
                )
            });
            let page = cx.entity().downgrade();
            let table = cx.new(|cx| {
                TableState::new(
                    TemplatesTable {
                        page,
                        rows: Vec::new(),
                        income_categories: Vec::new(),
                        expense_categories: Vec::new(),
                        cards: Vec::new(),
                        places: Vec::new(),
                        widths: load_widths(&database),
                        sort: None,
                        has_filters: false,
                    },
                    window,
                    cx,
                )
                .col_movable(false)
            });
            let mut subscriptions = Vec::new();
            subscriptions.push(cx.subscribe_in(
                &search,
                window,
                |page: &mut Self, _, event: &InputEvent, _, cx| {
                    if matches!(event, InputEvent::PressEnter { .. }) {
                        page.load_templates(cx);
                    }
                },
            ));
            subscriptions.push(cx.subscribe_in(
                &table,
                window,
                |page: &mut Self, _, event: &TableEvent, window, cx| match event {
                    TableEvent::ColumnWidthsChanged(widths) => page.save_widths(widths, cx),
                    TableEvent::DoubleClickedRow(row) => {
                        let Some(template) = page.table.read(cx).delegate().rows.get(*row).cloned()
                        else {
                            return;
                        };
                        page.open_form(Some(&template), window, cx);
                    }
                    _ => {}
                },
            ));
            let mut page = Self {
                database,
                income_categories: Vec::new(),
                expense_categories: Vec::new(),
                places: Vec::new(),
                cards: Vec::new(),
                currencies: Vec::new(),
                templates: Vec::new(),
                table,
                search,
                kind_filter,
                message: None,
                form: None,
                confirm_discard: false,
                _subscriptions: subscriptions,
            };
            page.reload_sources(cx);
            page.load_templates(cx);
            page
        })
    }

    pub(crate) fn reload(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        self.reload_sources(cx);
        self.load_templates(cx);
    }

    fn error(&mut self, message: impl Into<String>, cx: &mut Context<Self>) {
        self.message = Some(message.into());
        cx.notify();
    }

    fn reload_sources(&mut self, cx: &mut Context<Self>) {
        let income = finance_db::list_categories(&self.database, TransactionKind::Income, true);
        let expense = finance_db::list_categories(&self.database, TransactionKind::Expense, true);
        let places = finance_db::list_expense_places(&self.database);
        let cards = finance_db::list_payment_documents(&self.database, None, None, None);
        let currencies = finance_db::list_currencies(&self.database);
        match (income, expense, places, cards, currencies) {
            (Ok(income), Ok(expense), Ok(places), Ok(cards), Ok(currencies)) => {
                self.income_categories = income;
                self.expense_categories = expense;
                self.places = places;
                self.cards = cards;
                self.currencies = currencies;
            }
            (Err(error), _, _, _, _)
            | (_, Err(error), _, _, _)
            | (_, _, Err(error), _, _)
            | (_, _, _, Err(error), _)
            | (_, _, _, _, Err(error)) => self.error(error.to_string(), cx),
        }
    }
}

impl TemplatesPage {
    fn has_active_filters(&self, cx: &App) -> bool {
        !self.search.read(cx).value().is_empty()
            || self
                .kind_filter
                .read(cx)
                .selected_index(cx)
                .is_some_and(|index| index.row != 0)
    }

    fn load_templates(&mut self, cx: &mut Context<Self>) {
        let search = self.search.read(cx).value().to_string();
        let filter = kind_filter(selected_row(&self.kind_filter, cx));
        match finance_db::list_operation_templates(&self.database, filter, &search) {
            Ok(rows) => {
                self.templates = rows;
                self.message = None;
                let has_filters = self.has_active_filters(cx);
                let rows = self.templates.clone();
                let income = self.income_categories.clone();
                let expense = self.expense_categories.clone();
                let cards = self.cards.clone();
                let places = self.places.clone();
                self.table.update(cx, |table, cx| {
                    table.delegate_mut().set_rows(
                        rows,
                        income,
                        expense,
                        cards,
                        places,
                        has_filters,
                    );
                    cx.notify();
                });
                cx.notify();
            }
            Err(error) => {
                self.templates.clear();
                self.table.update(cx, |table, cx| {
                    table.delegate_mut().set_rows(
                        Vec::new(),
                        Vec::new(),
                        Vec::new(),
                        Vec::new(),
                        Vec::new(),
                        false,
                    );
                    cx.notify();
                });
                self.error(error.to_string(), cx);
            }
        }
    }

    fn reset_filters(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.search
            .update(cx, |input, cx| input.set_value("", window, cx));
        self.kind_filter.update(cx, |state, cx| {
            state.set_selected_index(Some(IndexPath::default().row(0)), window, cx)
        });
        self.load_templates(cx);
    }

    fn save_widths(&mut self, widths: &[Pixels], cx: &mut Context<Self>) {
        let widths = widths
            .iter()
            .map(|width| f32::from(*width))
            .collect::<Vec<_>>();
        let Some(widths) = widths_with_fixed_actions(&widths) else {
            return;
        };
        self.table.update(cx, |table, cx| {
            table.delegate_mut().set_widths(&widths);
            cx.notify();
        });
        if let Err(error) =
            finance_db::set_app_setting(&self.database, WIDTHS_KEY, &format_widths(&widths))
        {
            self.error(format!("Не удалось сохранить ширину колонок: {error}"), cx);
        }
    }
}

impl TemplatesPage {
    fn current_form_values(&self, cx: &App) -> Option<FormValues> {
        let form = self.form.as_ref()?;
        Some(FormValues {
            kind: kind_form(selected_row(&form.kind_select, cx)),
            name: form.name.read(cx).value().to_string(),
            operation_date: selected_date(form.date.read(cx)),
            amount: form.amount.read(cx).value().to_string(),
            currency: selected_value(&form.currency_select, &form.currency_values, cx),
            category_id: selected_value(&form.category_select, &form.category_ids, cx),
            card_id: selected_value(&form.card_select, &form.card_ids, cx),
            expense_place_id: selected_value(&form.place_select, &form.place_ids, cx),
            affects_deposit_rate: selected_value(&form.rate_select, &form.rate_values, cx),
            comment: form.comment.read(cx).value().to_string(),
        })
    }

    fn rebuild_form_category_select(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(form) = self.form.as_ref() else {
            return;
        };
        let kind = kind_form(selected_row(&form.kind_select, cx));
        let categories = match kind {
            TransactionKind::Income => self.income_categories.clone(),
            TransactionKind::Expense => self.expense_categories.clone(),
        };
        let (items, ids) = category_options(&categories);
        let Some(form) = self.form.as_mut() else {
            return;
        };
        form.category_ids = ids;
        form.category_select.update(cx, |state, cx| {
            state.set_items(items, window, cx);
            state.set_selected_index(Some(IndexPath::default().row(0)), window, cx);
        });
    }

    fn rebuild_form_card_select(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(form) = self.form.as_ref() else {
            return;
        };
        let kind = kind_form(selected_row(&form.kind_select, cx));
        let cards = self.cards.clone();
        let (items, ids) = card_options(&cards, kind, None);
        let Some(form) = self.form.as_mut() else {
            return;
        };
        form.card_ids = ids;
        form.card_select.update(cx, |state, cx| {
            state.set_items(items, window, cx);
            state.set_selected_index(Some(IndexPath::default().row(0)), window, cx);
        });
    }

    fn change_form_kind(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let editing = self.form.as_ref().is_some_and(|form| form.id.is_some());
        if editing {
            return;
        }
        if let Some(form) = self.form.as_mut() {
            form.errors = FormErrors::default();
            for select in [&form.place_select, &form.rate_select] {
                select.update(cx, |state, cx| {
                    state.set_selected_index(Some(IndexPath::default().row(0)), window, cx)
                });
            }
        }
        self.rebuild_form_category_select(window, cx);
        self.rebuild_form_card_select(window, cx);
        cx.notify();
    }

    fn change_form_currency(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(form) = self.form.as_mut() {
            form.errors.card = None;
            form.errors.rate = None;
            for select in [&form.card_select, &form.rate_select] {
                select.update(cx, |state, cx| {
                    state.set_selected_index(Some(IndexPath::default().row(0)), window, cx)
                });
            }
        }
        self.rebuild_form_card_select(window, cx);
        cx.notify();
    }
}

fn item_choice(
    items: Vec<TemplateItem>,
    selected: usize,
    window: &mut Window,
    cx: &mut Context<TemplatesPage>,
) -> Choice {
    cx.new(|cx| SelectState::new(items, Some(IndexPath::default().row(selected)), window, cx))
}

fn rate_eligible(card: &PaymentDocument) -> bool {
    card.card_type == PaymentCardType::Debit
        && card.affects_deposit_rate
        && !card.linked_savings.is_empty()
}

impl TemplatesPage {
    fn open_form(
        &mut self,
        existing: Option<&OperationTemplate>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.message = None;
        self.reload_sources(cx);
        if self.message.is_some() {
            return;
        }
        let values = existing.map_or_else(FormValues::new, FormValues::from_template);
        let name_input = cx.new(|cx| {
            let mut state = InputState::new(window, cx).placeholder("Например: Дикси");
            if !values.name.is_empty() {
                state.set_value(values.name.clone(), window, cx);
            }
            state
        });
        let date_input = cx.new(|cx| {
            let mut state = DatePickerState::new(window, cx).date_format(DATE_FORMAT);
            if let Some(date) = values.operation_date {
                state.set_date(Date::Single(Some(date)), window, cx);
            }
            state
        });
        let amount_input = cx.new(|cx| {
            let mut state = InputState::new(window, cx).placeholder("Не подставлять");
            if !values.amount.is_empty() {
                state.set_value(values.amount.clone(), window, cx);
            }
            state
        });
        let comment_input = cx.new(|cx| {
            let mut state = TextareaState::new(window, cx).rows(3);
            if !values.comment.is_empty() {
                state.set_value(values.comment.clone(), window, cx);
            }
            state
        });

        let kind_index = usize::from(values.kind == TransactionKind::Expense);
        let (currency_items, currency_values) = currency_options(&self.currencies, values.currency);
        let currency_index = index_for_id(&currency_values, values.currency);
        let categories = match values.kind {
            TransactionKind::Income => &self.income_categories,
            TransactionKind::Expense => &self.expense_categories,
        };
        let (category_items, category_ids) = category_options(categories);
        let category_index = index_for_id(&category_ids, values.category_id);
        let (card_items, card_ids) = card_options(&self.cards, values.kind, values.card_id);
        let card_index = index_for_id(&card_ids, values.card_id);
        let (place_items, place_ids) = place_options(&self.places);
        let place_index = index_for_id(&place_ids, values.expense_place_id);
        let rate_values: Vec<Option<bool>> = vec![None, Some(true), Some(false)];
        let rate_index = index_for_id(&rate_values, values.affects_deposit_rate);

        let kind_select = item_choice(
            plain_items("template-form-kind", &KIND_FORM_LABELS),
            kind_index,
            window,
            cx,
        );
        let currency_select = item_choice(currency_items, currency_index, window, cx);
        let category_select = item_choice(category_items, category_index, window, cx);
        let card_select = item_choice(card_items, card_index, window, cx);
        let place_select = item_choice(place_items, place_index, window, cx);
        let rate_select = item_choice(
            labeled_items(
                "template-form-rate",
                RATE_LABELS
                    .iter()
                    .map(|label| (*label).to_owned())
                    .collect(),
            ),
            rate_index,
            window,
            cx,
        );

        let mut subscriptions = Vec::new();
        subscriptions.push(cx.subscribe_in(
            &date_input,
            window,
            |_, _, _: &DatePickerEvent, _, cx| cx.notify(),
        ));
        subscriptions.push(cx.subscribe_in(
            &name_input,
            window,
            |this: &mut Self, _, event: &InputEvent, _, cx| {
                if matches!(event, InputEvent::Change) {
                    if let Some(form) = this.form.as_mut() {
                        form.errors.name = None;
                        form.errors.general = None;
                    }
                    cx.notify();
                }
            },
        ));
        subscriptions.push(cx.subscribe_in(
            &amount_input,
            window,
            |this: &mut Self, _, event: &InputEvent, _, cx| {
                if matches!(event, InputEvent::Change) {
                    if let Some(form) = this.form.as_mut() {
                        form.errors.amount = None;
                        form.errors.general = None;
                    }
                    cx.notify();
                }
            },
        ));
        subscriptions.push(cx.subscribe_in(
            &comment_input,
            window,
            |_, _, event: &InputEvent, _, cx| {
                if matches!(event, InputEvent::Change) {
                    cx.notify();
                }
            },
        ));
        subscriptions.push(cx.subscribe_in(
            &kind_select,
            window,
            |this: &mut Self, _, event: &SelectEvent<Vec<TemplateItem>>, window, cx| {
                if matches!(event, SelectEvent::Confirm(_)) {
                    this.change_form_kind(window, cx);
                }
            },
        ));
        subscriptions.push(cx.subscribe_in(
            &currency_select,
            window,
            |this: &mut Self, _, event: &SelectEvent<Vec<TemplateItem>>, window, cx| {
                if matches!(event, SelectEvent::Confirm(_)) {
                    this.change_form_currency(window, cx);
                }
            },
        ));
        for select in [&category_select, &place_select, &rate_select] {
            subscriptions.push(cx.subscribe_in(
                select,
                window,
                |this: &mut Self, _, event: &SelectEvent<Vec<TemplateItem>>, _, cx| {
                    if matches!(event, SelectEvent::Confirm(_)) {
                        if let Some(form) = this.form.as_mut() {
                            form.errors.category = None;
                            form.errors.rate = None;
                        }
                        cx.notify();
                    }
                },
            ));
        }
        subscriptions.push(cx.subscribe_in(
            &card_select,
            window,
            |this: &mut Self, _, event: &SelectEvent<Vec<TemplateItem>>, window, cx| {
                if matches!(event, SelectEvent::Confirm(_)) {
                    this.change_form_card(window, cx);
                }
            },
        ));
        self._subscriptions.extend(subscriptions);
        self.form = Some(TemplateForm {
            id: existing.map(|template| template.id),
            initial: values,
            errors: FormErrors::default(),
            name: name_input,
            date: date_input,
            amount: amount_input,
            comment: comment_input,
            kind_select,
            currency_select,
            category_select,
            card_select,
            place_select,
            rate_select,
            currency_values,
            category_ids,
            card_ids,
            place_ids,
            rate_values,
        });
        self.confirm_discard = false;
        self.open_form_dialog(window, cx);
    }

    fn change_form_card(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(form) = self.form.as_ref() else {
            return;
        };
        let card_id = selected_value(&form.card_select, &form.card_ids, cx);
        let card = card_id.and_then(|id| self.cards.iter().find(|card| card.id == id));
        let rate_invalid = selected_value(&form.rate_select, &form.rate_values, cx) == Some(true)
            && !card.is_some_and(rate_eligible);
        if let Some(form) = self.form.as_mut() {
            form.errors.card = None;
            form.errors.rate = None;
            if rate_invalid {
                form.rate_select.update(cx, |state, cx| {
                    state.set_selected_index(Some(IndexPath::default().row(0)), window, cx)
                });
            }
        }
        cx.notify();
    }

    fn open_form_dialog(&self, window: &mut Window, cx: &mut Context<Self>) {
        let this = cx.entity();
        window.open_dialog(cx, move |dialog: Dialog, _, cx| {
            let (title, body) = this.update(cx, |page, cx| page.form_content(cx));
            dialog
                .title(title)
                .centered()
                .w(px(800.0))
                .close_button(false)
                .overlay_closable(false)
                .keyboard(false)
                .child(body)
        });
    }

    fn save_form(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(values) = self.current_form_values(cx) else {
            return false;
        };
        let details = match validate_form_values(
            &values,
            &self.income_categories,
            &self.expense_categories,
            &self.cards,
        ) {
            Ok(details) => details,
            Err(errors) => {
                if let Some(form) = self.form.as_mut() {
                    form.errors = *errors;
                }
                cx.notify();
                return false;
            }
        };
        let id = self.form.as_ref().and_then(|form| form.id);
        match finance_db::save_operation_template(&self.database, id, &details) {
            Ok(_) => {
                self.form = None;
                self.confirm_discard = false;
                self.message = None;
                self.load_templates(cx);
                true
            }
            Err(error) => {
                if let Some(form) = self.form.as_mut() {
                    form.errors.general = Some(error.to_string());
                }
                cx.notify();
                false
            }
        }
    }

    fn request_cancel(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let changed = self.current_form_values(cx).is_some_and(|values| {
            values
                != self
                    .form
                    .as_ref()
                    .map_or(FormValues::new(), |form| form.initial.clone())
        });
        if changed {
            self.confirm_discard = true;
            cx.notify();
        } else {
            self.form = None;
            self.confirm_discard = false;
            window.close_dialog(cx);
            cx.notify();
        }
    }
}

impl TemplatesPage {
    fn form_content(&mut self, cx: &mut Context<Self>) -> (String, AnyElement) {
        if self.confirm_discard {
            return self.discard_confirmation(cx);
        }
        let Some(form) = self.form.as_ref() else {
            return ("Шаблон".to_owned(), div().into_any_element());
        };
        let title = if form.id.is_some() {
            "Изменить шаблон"
        } else {
            "Новый шаблон"
        }
        .to_owned();
        let kind = kind_form(selected_row(&form.kind_select, cx));
        let danger = cx.theme().danger;
        let muted = cx.theme().muted_foreground;
        let errors = form.errors.clone();
        let amount_text = form.amount.read(cx).value().to_string();
        let amount_preview = if amount_text.trim().is_empty() {
            None
        } else {
            Some(parse_amount_expression(&amount_text))
        };
        let field = |label: &'static str,
                     id: &'static str,
                     control: AnyElement,
                     error: Option<String>|
         -> Div {
            let mut field = div()
                .flex()
                .flex_col()
                .gap_1()
                .child(div().text_size(px(12.0)).child(label))
                .child(control);
            if let Some(error) = error {
                field = field.child(selectable_message(id, error, danger).text_xs());
            }
            field
        };
        let this = cx.entity();
        let kind_control = Select::new(&form.kind_select)
            .disabled(form.id.is_some())
            .into_any_element();
        let category_tooltip = selected_value(&form.category_select, &form.category_ids, cx)
            .and_then(|id| {
                let categories = match kind {
                    TransactionKind::Income => &self.income_categories,
                    TransactionKind::Expense => &self.expense_categories,
                };
                category_path(categories, id)
            });
        let category_control = div()
            .id("template-form-category-select")
            .child(Select::new(&form.category_select))
            .when_some(category_tooltip, |element, tooltip| {
                element.tooltip(move |window, cx| {
                    ComponentTooltip::new(tooltip.clone()).build(window, cx)
                })
            })
            .into_any_element();
        let card_tooltip = selected_value(&form.card_select, &form.card_ids, cx)
            .and_then(|id| self.cards.iter().find(|card| card.id == id))
            .map(card_label);
        let card_control = div()
            .id("template-form-card-select")
            .child(Select::new(&form.card_select))
            .when_some(card_tooltip, |element, tooltip| {
                element.tooltip(move |window, cx| {
                    ComponentTooltip::new(tooltip.clone()).build(window, cx)
                })
            })
            .into_any_element();
        let place_tooltip = selected_value(&form.place_select, &form.place_ids, cx)
            .and_then(|id| self.places.iter().find(|place| place.id == id))
            .map(expense_place_label);
        let place_control = div()
            .id("template-form-place-select")
            .child(Select::new(&form.place_select))
            .when_some(place_tooltip, |element, tooltip| {
                element.tooltip(move |window, cx| {
                    ComponentTooltip::new(tooltip.clone()).build(window, cx)
                })
            })
            .into_any_element();

        let mut fields = div()
            .flex()
            .flex_col()
            .gap_3()
            .child(field(
                "Название шаблона",
                "template-form-name-error",
                Input::new(&form.name).into_any_element(),
                errors.name,
            ))
            .child(field(
                "Вид операции",
                "template-form-kind-error",
                kind_control,
                None,
            ))
            .child(
                div()
                    .flex()
                    .gap_4()
                    .child(
                        div().flex_1().min_w_0().child(field(
                            "Дата",
                            "template-form-date-error",
                            DatePicker::new(&form.date)
                                .placeholder(NOT_SET_LABEL)
                                .into_any_element(),
                            None,
                        )),
                    )
                    .child(div().flex_1().min_w_0().child(field(
                        "Сумма",
                        "template-form-amount-error",
                        Input::new(&form.amount).into_any_element(),
                        errors.amount,
                    )))
                    .child(div().flex_1().min_w_0().child(field(
                        "Валюта",
                        "template-form-currency-error",
                        Select::new(&form.currency_select).into_any_element(),
                        None,
                    ))),
            )
            .child(
                div()
                    .flex()
                    .gap_4()
                    .child(div().flex_1().min_w_0().child(field(
                        "Категория",
                        "template-form-category-error",
                        category_control,
                        errors.category,
                    )))
                    .child(div().flex_1().min_w_0().child(field(
                        match kind {
                            TransactionKind::Income => "Зачислить на карту",
                            TransactionKind::Expense => "Оплачено картой",
                        },
                        "template-form-card-error",
                        card_control,
                        errors.card,
                    )))
                    .when(kind == TransactionKind::Expense, |row| {
                        row.child(div().flex_1().min_w_0().child(field(
                            "Место покупки",
                            "template-form-place-error",
                            place_control,
                            None,
                        )))
                    }),
            );
        if kind == TransactionKind::Expense {
            fields = fields.child(field(
                "Учитывать расход при расчёте процентов по вкладам",
                "template-form-rate-error",
                Select::new(&form.rate_select).into_any_element(),
                errors.rate,
            ));
        }
        fields = fields.child(field(
            "Комментарий",
            "template-form-comment-error",
            Textarea::new(&form.comment).into_any_element(),
            None,
        ));
        if let Some(Ok(total)) = amount_preview {
            fields = fields.child(selectable_text(
                "template-form-total",
                format!("Итого: {total}"),
            ));
        }
        if amount_text.contains('/') {
            fields = fields.child(
                selectable_message("template-form-rounding", DIVISION_ROUNDING_WARNING, muted)
                    .text_xs(),
            );
        }
        let cancel_this = this.clone();
        let save_this = this;
        let mut body = div().flex().flex_col().gap_3().p_4().child(fields);
        body = body.child(
            selectable_message(
                "template-form-required-hint",
                "Заполните хотя бы одно поле операции",
                muted,
            )
            .text_xs(),
        );
        if let Some(error) = errors.general {
            body = body.child(selectable_message("template-form-error", error, danger));
        }
        body = body.child(
            div()
                .flex()
                .justify_end()
                .gap_2()
                .child(
                    Button::new("template-form-cancel")
                        .label("Отмена")
                        .on_click(move |_, window, cx| {
                            cancel_this.update(cx, |page, cx| page.request_cancel(window, cx));
                        }),
                )
                .child(
                    Button::new("template-form-save")
                        .primary()
                        .label("Сохранить")
                        .on_click(move |_, window, cx| {
                            let saved = save_this.update(cx, |page, cx| page.save_form(cx));
                            if saved {
                                window.close_dialog(cx);
                            }
                        }),
                ),
        );
        (title, body.into_any_element())
    }

    fn discard_confirmation(&self, cx: &mut Context<Self>) -> (String, AnyElement) {
        let body = div()
            .flex()
            .flex_col()
            .gap_4()
            .p_4()
            .child("Несохранённые изменения будут потеряны.")
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap_2()
                    .child(
                        Button::new("template-continue-editing")
                            .label("Вернуться к форме")
                            .on_click(cx.listener(|page, _, _, cx| {
                                page.confirm_discard = false;
                                cx.notify();
                            })),
                    )
                    .child(
                        Button::new("template-discard-changes")
                            .primary()
                            .label("Не сохранять")
                            .on_click(cx.listener(|page, _, window, cx| {
                                page.form = None;
                                page.confirm_discard = false;
                                window.close_dialog(cx);
                            })),
                    ),
            )
            .into_any_element();
        ("Несохранённые изменения".to_owned(), body)
    }

    fn render_filters(&self, cx: &mut Context<Self>) -> Div {
        let active = self.has_active_filters(cx);
        let filter = |label: &'static str, width: f32, control: AnyElement| {
            div()
                .w(px(width))
                .flex()
                .flex_col()
                .gap_1()
                .child(div().text_size(px(12.0)).child(label))
                .child(control)
        };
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
                        "Поиск",
                        220.0,
                        Input::new(&self.search)
                            .small()
                            .cleanable(true)
                            .suffix(Icon::new(IconName::Search).small())
                            .into_any_element(),
                    ))
                    .child(filter(
                        "Вид",
                        140.0,
                        Select::new(&self.kind_filter).small().into_any_element(),
                    )),
            )
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap_2()
                    .child(
                        Button::new("templates-apply-filters")
                            .small()
                            .primary()
                            .label("Применить")
                            .on_click(cx.listener(|page, _, _, cx| page.load_templates(cx))),
                    )
                    .child(
                        Button::new("templates-reset-filters")
                            .small()
                            .label("Сбросить фильтры")
                            .disabled(!active)
                            .on_click(
                                cx.listener(|page, _, window, cx| page.reset_filters(window, cx)),
                            ),
                    ),
            )
    }

    fn confirm_delete(
        &self,
        template: OperationTemplate,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let this = cx.entity();
        let name = template.name.clone();
        let description = format!("Удалить шаблон «{name}»? Уже сохранённые операции не изменятся");
        window.open_alert_dialog(cx, move |alert: AlertDialog, _, _| {
            let this = this.clone();
            let description = description.clone();
            alert
                .title("Подтверждение удаления")
                .description(description)
                .ok_text("Удалить")
                .cancel_text("Отмена")
                .show_cancel(true)
                .on_ok(move |_, _, cx| {
                    this.update(cx, |page, cx| {
                        match finance_db::delete_operation_template(&page.database, template.id) {
                            Ok(()) => page.load_templates(cx),
                            Err(error) => page.error(error.to_string(), cx),
                        }
                    });
                    true
                })
        });
    }
}

impl TemplatesTable {
    fn set_rows(
        &mut self,
        mut rows: Vec<OperationTemplate>,
        income_categories: Vec<Category>,
        expense_categories: Vec<Category>,
        cards: Vec<PaymentDocument>,
        places: Vec<ExpensePlace>,
        has_filters: bool,
    ) {
        sort_templates(
            &mut rows,
            self.sort,
            &income_categories,
            &expense_categories,
            &cards,
            &places,
        );
        self.rows = rows;
        self.income_categories = income_categories;
        self.expense_categories = expense_categories;
        self.cards = cards;
        self.places = places;
        self.has_filters = has_filters;
    }

    fn set_widths(&mut self, widths: &[f32]) {
        if let Some(widths) = widths_with_fixed_actions(widths) {
            self.widths = widths;
        }
    }
}

impl TableDelegate for TemplatesTable {
    fn columns_count(&self, _: &App) -> usize {
        HEADERS.len()
    }

    fn rows_count(&self, _: &App) -> usize {
        self.rows.len()
    }

    fn column(&self, col_ix: usize, _: &App) -> Column {
        let actions = col_ix == HEADERS.len() - 1;
        let mut column = Column::new(HEADERS[col_ix], HEADERS[col_ix])
            .width(px(self.widths[col_ix]))
            .min_width(px(if actions { ACTIONS_WIDTH } else { MIN_WIDTH }))
            .max_width(px(if actions { ACTIONS_WIDTH } else { MAX_WIDTH }))
            .resizable(!actions)
            .movable(false);
        if actions {
            column = column.fixed(ColumnFixed::Right);
        } else {
            column = column.sort(
                self.sort
                    .filter(|(index, _)| *index == col_ix)
                    .map_or(ColumnSort::Default, |(_, sort)| sort),
            );
        }
        column
    }

    fn perform_sort(
        &mut self,
        col_ix: usize,
        sort: ColumnSort,
        _: &mut Window,
        _: &mut Context<TableState<Self>>,
    ) {
        self.sort = (sort != ColumnSort::Default).then_some((col_ix, sort));
        sort_templates(
            &mut self.rows,
            self.sort,
            &self.income_categories,
            &self.expense_categories,
            &self.cards,
            &self.places,
        );
    }

    fn render_empty(
        &mut self,
        _: &mut Window,
        _: &mut Context<TableState<Self>>,
    ) -> impl IntoElement {
        let message = if self.has_filters {
            "Нет шаблонов по этому запросу"
        } else {
            "Шаблонов пока нет"
        };
        let page = self.page.clone();
        div()
            .size_full()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap_3()
            .child(selectable_text("templates-empty", message))
            .when(self.has_filters, |element| {
                element.child(
                    Button::new("templates-empty-reset")
                        .small()
                        .label("Сбросить фильтры")
                        .on_click(move |_, window, cx| {
                            let _ = page.update(cx, |page, cx| page.reset_filters(window, cx));
                        }),
                )
            })
    }

    fn render_td(
        &mut self,
        row_ix: usize,
        col_ix: usize,
        _: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) -> impl IntoElement {
        let template = self.rows[row_ix].clone();
        let categories = match template.kind {
            TransactionKind::Income => &self.income_categories,
            TransactionKind::Expense => &self.expense_categories,
        };
        let category = template
            .income_category_id
            .or(template.expense_category_id)
            .and_then(|id| category_path(categories, id));
        let endpoint = endpoint_label(&template, &self.cards, &self.places);
        let endpoint_tooltip = (endpoint != "—").then(|| endpoint.clone());
        let content = match col_ix {
            0 => div()
                .child(selectable_table_cell(
                    "templates",
                    template.id,
                    col_ix,
                    template.name.clone(),
                ))
                .into_any_element(),
            1 => div()
                .child(selectable_table_cell(
                    "templates",
                    template.id,
                    col_ix,
                    kind_label(template.kind),
                ))
                .into_any_element(),
            2 => div()
                .id(format!("template-category-tooltip-{}", template.id))
                .when_some(category.clone(), |element, tooltip| {
                    element.tooltip(move |window, cx| {
                        ComponentTooltip::new(tooltip.clone()).build(window, cx)
                    })
                })
                .child(selectable_table_cell(
                    "templates",
                    template.id,
                    col_ix,
                    category.unwrap_or_else(|| "—".to_owned()),
                ))
                .into_any_element(),
            3 => selectable_right_aligned_table_cell(
                "templates",
                template.id,
                col_ix,
                amount_label(&template),
            )
            .into_any_element(),
            4 => div()
                .id(format!("template-endpoint-tooltip-{}", template.id))
                .when_some(endpoint_tooltip, |element, tooltip| {
                    element.tooltip(move |window, cx| {
                        ComponentTooltip::new(tooltip.clone()).build(window, cx)
                    })
                })
                .child(selectable_table_cell(
                    "templates",
                    template.id,
                    col_ix,
                    endpoint,
                ))
                .into_any_element(),
            _ => {
                let edit_page = self.page.clone();
                let edit_template = template.clone();
                let delete_page = self.page.clone();
                div()
                    .flex()
                    .items_center()
                    .justify_center()
                    .gap_1()
                    .child(
                        Button::new(format!("template-edit-{}", template.id))
                            .xsmall()
                            .label("Изменить")
                            .on_click(move |_, window, cx| {
                                let _ = edit_page.update(cx, |page, cx| {
                                    page.open_form(Some(&edit_template), window, cx)
                                });
                            }),
                    )
                    .child(
                        Button::new(format!("template-delete-{}", template.id))
                            .danger()
                            .xsmall()
                            .label("Удалить")
                            .on_click(move |_, window, cx| {
                                let _ = delete_page.update(cx, |page, cx| {
                                    page.confirm_delete(template.clone(), window, cx)
                                });
                            }),
                    )
                    .into_any_element()
            }
        };
        let border = cx.theme().border;
        div()
            .w_full()
            .h_full()
            .when(col_ix > 0, |cell| cell.border_l_1().border_color(border))
            .child(content)
            .into_any_element()
    }
}

impl Render for TemplatesPage {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let message = self.message.clone();
        let empty = self.templates.is_empty() && !self.has_active_filters(cx) && message.is_none();
        let this = cx.entity();
        let muted = cx.theme().muted_foreground;
        div()
            .size_full()
            .flex()
            .flex_col()
            .gap_2()
            .p_3()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_size(px(24.0))
                            .font_weight(FontWeight::BOLD)
                            .child("Шаблоны"),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(
                                Button::new("templates-add")
                                    .primary()
                                    .large()
                                    .icon(IconName::Plus)
                                    .label("Создать шаблон")
                                    .on_click(cx.listener(|page, _, window, cx| {
                                        page.open_form(None, window, cx);
                                    })),
                            )
                            .child(
                                Button::new("refresh-templates")
                                    .secondary()
                                    .large()
                                    .label("Обновить")
                                    .icon(IconName::Replace)
                                    .on_click(cx.listener(|page, _, window, cx| {
                                        page.reload(window, cx);
                                    })),
                            ),
                    ),
            )
            .child(self.render_filters(cx))
            .when_some(message, |body, message| {
                body.child(
                    div()
                        .flex()
                        .items_center()
                        .gap_3()
                        .child(selectable_message(
                            "templates-page-error",
                            message,
                            cx.theme().danger,
                        ))
                        .child(
                            Button::new("templates-retry")
                                .small()
                                .label("Повторить")
                                .on_click(cx.listener(|page, _, _, cx| {
                                    page.reload_sources(cx);
                                    page.load_templates(cx);
                                })),
                        ),
                )
            })
            .when(empty, |body| {
                body.child(
                    div()
                        .flex_1()
                        .flex()
                        .flex_col()
                        .items_center()
                        .justify_center()
                        .gap_3()
                        .child(div().text_size(px(18.0)).child("Шаблонов пока нет"))
                        .child(
                            Button::new("templates-empty-add")
                                .primary()
                                .large()
                                .icon(IconName::Plus)
                                .label("Создать шаблон")
                                .on_click(move |_, window, cx| {
                                    this.update(cx, |page, cx| page.open_form(None, window, cx));
                                }),
                        ),
                )
            })
            .when(!empty, |body| {
                body.child(
                    div()
                        .flex_1()
                        .min_h_0()
                        .w_full()
                        .child(DataTable::new(&self.table).stripe(true).bordered(true)),
                )
            })
            .child(selectable_message(
                "templates-footer-note",
                FOOTER_NOTE,
                muted,
            ))
    }
}

#[cfg(test)]
mod tests {
    use chrono::NaiveDate;
    use finance_core::{
        Category, Currency, ExpensePlace, LinkedSavingsAccount, OperationTemplate, PaymentCardType,
        PaymentDocument, PaymentSystem, TransactionKind,
    };
    use gpui_kit::component::table::ColumnSort;
    use rust_decimal::Decimal;
    use std::str::FromStr;

    use super::{
        amount_label, card_options, category_options, endpoint_label, index_for_id, sort_templates,
        validate_form_values, widths_with_fixed_actions, FormValues, ACTIONS_WIDTH, DEFAULT_WIDTHS,
        FOOTER_NOTE,
    };

    fn category(id: i64, name: &str, parent_id: Option<i64>, is_active: bool) -> Category {
        Category {
            id,
            name: name.to_owned(),
            parent_id,
            is_active,
            is_regular: None,
        }
    }

    fn card(id: i64, card_type: PaymentCardType, currency: Option<Currency>) -> PaymentDocument {
        PaymentDocument {
            id,
            name: None,
            bank_id: 1,
            bank_name: "Банк".to_owned(),
            payment_system: PaymentSystem::Mir,
            card_type,
            amount: Decimal::ONE,
            currency,
            due_date: None,
            grace_period_days: None,
            next_payment_amount: None,
            affects_deposit_rate: false,
            min_monthly_spend: None,
            linked_savings: Vec::<LinkedSavingsAccount>::new(),
        }
    }

    fn template(
        id: i64,
        name: &str,
        kind: TransactionKind,
        amount: Option<Decimal>,
    ) -> OperationTemplate {
        OperationTemplate {
            id,
            kind,
            name: name.to_owned(),
            operation_date: None,
            amount,
            currency: Some(Currency::Rub),
            income_category_id: None,
            expense_category_id: None,
            payment_document_id: None,
            expense_place_id: None,
            affects_deposit_rate: None,
            comment: None,
        }
    }

    #[test]
    fn template_form_accepts_category_or_comment_without_amount() {
        let categories = vec![category(2, "Продукты", None, true)];
        let mut values = FormValues::new();
        values.kind = TransactionKind::Expense;
        values.name = "Дикси".to_owned();
        values.category_id = Some(2);

        let details = validate_form_values(&values, &[], &categories, &[]).unwrap();
        assert_eq!(details.expense_category_id, Some(2));
        assert_eq!(details.amount, None);

        values.category_id = None;
        values.comment = "Продукты рядом с домом".to_owned();
        values.amount = "100 + 20".to_owned();
        let details = validate_form_values(&values, &[], &categories, &[]).unwrap();
        assert_eq!(details.amount, Some(Decimal::from(120)));
        assert_eq!(details.comment.as_deref(), Some("Продукты рядом с домом"));
    }

    #[test]
    fn template_form_rejects_name_without_operation_values() {
        let mut values = FormValues::new();
        values.name = "Пустой".to_owned();
        let errors = validate_form_values(&values, &[], &[], &[]).unwrap_err();
        assert_eq!(
            errors.general.as_deref(),
            Some("Заполните хотя бы одно поле операции")
        );
    }

    #[test]
    fn template_form_rejects_incompatible_card_and_rate() {
        let mut values = FormValues::new();
        values.name = "Зарплата".to_owned();
        values.kind = TransactionKind::Income;
        values.card_id = Some(3);
        let cards = vec![card(3, PaymentCardType::Credit, Some(Currency::Rub))];
        let errors = validate_form_values(&values, &[], &[], &cards).unwrap_err();
        assert!(errors.card.is_some());

        values.kind = TransactionKind::Expense;
        values.card_id = None;
        values.affects_deposit_rate = Some(true);
        let errors = validate_form_values(&values, &[], &[], &[]).unwrap_err();
        assert!(errors.rate.is_some());
    }

    #[test]
    fn table_labels_show_dashes_for_missing_values() {
        let mut template = template(1, "Дикси", TransactionKind::Expense, None);
        template.currency = None;
        assert_eq!(amount_label(&template), "—");
        assert_eq!(endpoint_label(&template, &[], &[]), "—");

        let mut with_values = template;
        with_values.currency = Some(Currency::Rub);
        with_values.amount = Some(Decimal::from_str("1500.5").unwrap());
        assert_eq!(amount_label(&with_values), "1 500.50 RUB");
        with_values.expense_place_id = Some(7);
        let places = vec![ExpensePlace {
            id: 7,
            name: "Дикси".to_owned(),
            comment: None,
        }];
        assert_eq!(endpoint_label(&with_values, &[], &places), "Дикси");
    }

    #[test]
    fn card_labels_in_select_and_table_match_common_format() {
        let mut named = card(1, PaymentCardType::Debit, Some(Currency::Rub));
        named.name = Some("Повседневная".to_owned());
        named.bank_name = "Альфа-Банк".to_owned();
        let cards = vec![named];
        let expected = "Повседневная - Альфа-Банк - MIR (дебетовая; RUB)";

        let (items, ids) = card_options(&cards, TransactionKind::Expense, None);
        assert_eq!(ids, vec![None, Some(1)]);
        assert_eq!(items[1].label, expected);

        let mut row = template(1, "Дикси", TransactionKind::Expense, None);
        row.payment_document_id = Some(1);
        assert_eq!(endpoint_label(&row, &cards, &[]), expected);
    }

    #[test]
    fn unnamed_card_labels_in_select_and_table_match_common_format() {
        let cards = vec![card(2, PaymentCardType::Credit, None)];
        let expected = "Банк - MIR (кредитная; валюта не указана)";

        let (items, ids) = card_options(&cards, TransactionKind::Expense, None);
        assert_eq!(ids, vec![None, Some(2)]);
        assert_eq!(items[1].label, expected);

        let mut row = template(2, "Дикси", TransactionKind::Expense, None);
        row.payment_document_id = Some(2);
        assert_eq!(endpoint_label(&row, &cards, &[]), expected);
    }

    #[test]
    fn template_rows_sort_by_name_and_exact_amount() {
        let mut rows = vec![
            template(
                1,
                "яблоко",
                TransactionKind::Expense,
                Some(Decimal::from(2)),
            ),
            template(
                2,
                "Абрикос",
                TransactionKind::Expense,
                Some(Decimal::from(10)),
            ),
        ];
        sort_templates(&mut rows, None, &[], &[], &[], &[]);
        assert_eq!(rows[0].id, 2);

        sort_templates(
            &mut rows,
            Some((3, ColumnSort::Ascending)),
            &[],
            &[],
            &[],
            &[],
        );
        assert_eq!(rows[0].id, 1);
    }

    #[test]
    fn category_options_mark_inactive_categories_and_keep_ids() {
        let categories = vec![
            category(2, "Продукты", None, true),
            category(3, "Старое", None, false),
        ];
        let (items, ids) = category_options(&categories);
        assert_eq!(ids, vec![None, Some(2), Some(3)]);
        assert_eq!(items[2].label, "Старое (неактивная)");
        assert_eq!(index_for_id(&ids, Some(3)), 2);
        assert_eq!(index_for_id(&ids, Some(999)), 0);
    }

    #[test]
    fn saved_widths_keep_actions_column_fixed() {
        let widths =
            widths_with_fixed_actions(&[220.0, 100.0, 250.0, 180.0, 300.0, 500.0]).unwrap();
        assert_eq!(widths[0], 220.0);
        assert_eq!(widths[5], ACTIONS_WIDTH);
        assert_eq!(DEFAULT_WIDTHS.len(), 6);
        assert!(widths_with_fixed_actions(&[100.0]).is_none());
    }

    #[test]
    fn template_dates_are_not_defaulted_to_today() {
        let values = FormValues::new();
        assert_eq!(values.operation_date, None);
        assert_eq!(values.amount, "");
        assert_eq!(values.currency, None);
        assert_eq!(values.card_id, None);
        let date = NaiveDate::from_ymd_opt(2026, 12, 9).unwrap();
        assert_eq!(date.to_string(), "2026-12-09");
    }

    #[test]
    fn footer_explains_that_templates_are_auxiliary() {
        assert!(FOOTER_NOTE.contains("вспомогательные наборы полей"));
        assert!(FOOTER_NOTE.contains("доходов и расходов"));
        assert!(FOOTER_NOTE.contains("не создают операции"));
        assert!(FOOTER_NOTE.contains("не меняют балансы"));
    }
}
