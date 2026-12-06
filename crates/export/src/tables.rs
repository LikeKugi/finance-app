//! Построение таблиц экспорта из доменных типов `finance-core`.
//!
//! Таблица — заголовки и строки ячеек; записью в CSV/XLSX занимается
//! [`crate::writers`]. Колонки повторяют таблицы страниц приложения
//! (без служебных колонок «Действия»).

use chrono::NaiveDate;
use finance_core::{
    AnalysisSummary, FinancialTransaction, PaymentDocument, SavingsAccount, TransactionKind,
    TransferEndpoint, TransferRecord,
};
use rust_decimal::Decimal;

/// Ячейка экспорта. Текст всегда пишется как текст; [`Cell::Amount`]
/// пишется числом только при точном представлении в XLSX.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Cell {
    /// Текстовая ячейка (в CSV защищается от formula injection).
    Text(String),
    /// Денежное или процентное значение с точной decimal-строкой.
    Amount(Decimal),
    /// Дата; в экспорт пишется текстом `YYYY-MM-DD`.
    Date(NaiveDate),
    /// Пустая ячейка.
    Empty,
}

impl Cell {
    /// Строковое представление для CSV и для XLSX-ячеек без числового типа.
    pub fn display(&self) -> String {
        match self {
            Self::Text(value) => value.clone(),
            Self::Amount(amount) => amount.to_string(),
            Self::Date(date) => date.format("%Y-%m-%d").to_string(),
            Self::Empty => String::new(),
        }
    }

    /// Числовое представление для XLSX; `None`, если точное представление
    /// в f64 недопустимо (более 15 значащих цифр).
    pub fn number(&self) -> Option<f64> {
        match self {
            Self::Amount(amount) => {
                let text = amount.to_string();
                let digits = text.chars().filter(char::is_ascii_digit).count();
                (digits <= 15).then(|| {
                    text.parse::<f64>()
                        .expect("decimal не более 15 цифр всегда представим в f64")
                })
            }
            _ => None,
        }
    }
}

/// Одна таблица экспорта = один лист XLSX (или весь CSV-файл).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Table {
    /// Заголовок листа; для CSV используется только первым столом.
    pub title: String,
    pub headers: Vec<String>,
    pub rows: Vec<Vec<Cell>>,
}

impl Table {
    fn new(title: impl Into<String>, headers: &[&str]) -> Self {
        Self {
            title: title.into(),
            headers: headers.iter().map(|header| (*header).to_owned()).collect(),
            rows: Vec::new(),
        }
    }

    fn push(&mut self, row: Vec<Cell>) {
        self.rows.push(row);
    }
}

fn optional_text(value: Option<&str>) -> Cell {
    value.map_or(Cell::Empty, |value| {
        if value.trim().is_empty() {
            Cell::Empty
        } else {
            Cell::Text(value.to_owned())
        }
    })
}

fn amount_or_empty(value: Option<Decimal>) -> Cell {
    value.map_or(Cell::Empty, Cell::Amount)
}

fn date_or_empty(value: Option<NaiveDate>) -> Cell {
    value.map_or(Cell::Empty, Cell::Date)
}

/// Таблица доходов или расходов; колонки повторяют страницу операции.
pub fn transactions_table(
    title: &str,
    kind: TransactionKind,
    rows: &[FinancialTransaction],
) -> Table {
    let headers: Vec<&str> = match kind {
        TransactionKind::Income => vec!["Дата", "Категория", "Сумма", "Валюта", "Комментарий"],
        TransactionKind::Expense => vec![
            "Дата",
            "Категория",
            "Сумма",
            "Валюта",
            "Место покупки",
            "Комментарий",
        ],
    };
    let mut table = Table::new(title, &headers);
    for transaction in rows {
        let mut row = vec![
            Cell::Date(transaction.date),
            Cell::Text(transaction.category_name.clone()),
            Cell::Amount(transaction.amount),
            Cell::Text(transaction.currency.code().to_owned()),
        ];
        if kind == TransactionKind::Expense {
            row.push(optional_text(transaction.expense_place_name.as_deref()));
        }
        row.push(optional_text(Some(&transaction.comment)));
        table.push(row);
    }
    table
}

/// Метки концов перевода без зависимостей от UI: название счёта или «Внешний»/«Наличные».
fn endpoint_label(
    endpoint: TransferEndpoint,
    cards: &[PaymentDocument],
    savings: &[SavingsAccount],
) -> String {
    match endpoint {
        TransferEndpoint::External => "Внешние средства".to_owned(),
        TransferEndpoint::Cash => "Наличные".to_owned(),
        TransferEndpoint::Card(id) => cards
            .iter()
            .find(|card| card.id == id)
            .map(|card| {
                let name = card
                    .name
                    .clone()
                    .unwrap_or_else(|| format!("Карта №{}", card.id));
                format!("{name} · {}", card.bank_name)
            })
            .unwrap_or_else(|| format!("Карта №{id}")),
        TransferEndpoint::Savings(id) => savings
            .iter()
            .find(|account| account.id == id)
            .map(|account| format!("{} · {}", account.title, account.bank_name))
            .unwrap_or_else(|| format!("Накопление №{id}")),
    }
}

/// Таблица переводов; колонки повторяют страницу «Переводы».
pub fn transfers_table(
    rows: &[TransferRecord],
    cards: &[PaymentDocument],
    savings: &[SavingsAccount],
) -> Table {
    let mut table = Table::new(
        "Переводы",
        &[
            "Дата",
            "Операция",
            "Откуда",
            "Куда",
            "Сумма",
            "Валюта",
            "Комментарий",
        ],
    );
    for entry in rows {
        table.push(vec![
            Cell::Date(entry.operation_date),
            Cell::Text(entry.operation_type.title().to_owned()),
            Cell::Text(endpoint_label(entry.source, cards, savings)),
            Cell::Text(endpoint_label(entry.destination, cards, savings)),
            Cell::Amount(entry.amount),
            Cell::Text(entry.currency.code().to_owned()),
            optional_text(entry.comment.as_deref()),
        ]);
    }
    table
}

/// Таблица накоплений; колонки повторяют страницу «Накопления».
pub fn savings_table(rows: &[SavingsAccount]) -> Table {
    let mut table = Table::new(
        "Накопления",
        &[
            "Название",
            "Банк",
            "Сумма",
            "Валюта",
            "Базовая ставка, %",
            "Повышенная ставка, %",
            "Порог суммы",
            "Дата открытия",
            "Вид срока",
            "Дата окончания",
            "Назначение процентов",
            "Дата начисления",
            "Активен",
        ],
    );
    for account in rows {
        table.push(vec![
            Cell::Text(account.title.clone()),
            Cell::Text(account.bank_name.clone()),
            Cell::Amount(account.amount),
            Cell::Text(
                account
                    .currency
                    .map_or_else(String::new, |currency| currency.code().to_owned()),
            ),
            Cell::Amount(account.base_rate),
            amount_or_empty(account.rate_after_threshold),
            amount_or_empty(account.threshold_amount),
            date_or_empty(account.opened_date),
            Cell::Text(account.term_type.title().to_owned()),
            date_or_empty(account.term_end_date),
            Cell::Text(account.interest_destination.title().to_owned()),
            date_or_empty(account.interest_accrual_date),
            Cell::Text(if account.is_active { "Да" } else { "Нет" }.to_owned()),
        ]);
    }
    table
}

/// Таблица платёжных документов; колонки повторяют страницу «Платёжные документы».
pub fn cards_table(rows: &[PaymentDocument]) -> Table {
    let mut table = Table::new(
        "Платёжные документы",
        &[
            "Название",
            "Банк",
            "Платёжная система",
            "Тип карты",
            "Сумма",
            "Валюта",
            "Дата платежа",
            "Льготный период, дни",
            "Следующий платёж",
            "Условие ставки",
            "Минимум трат",
            "Связанные накопления",
        ],
    );
    for card in rows {
        let linked = card
            .linked_savings
            .iter()
            .map(|account| account.title.clone())
            .collect::<Vec<_>>()
            .join(", ");
        table.push(vec![
            optional_text(card.name.as_deref()),
            Cell::Text(card.bank_name.clone()),
            Cell::Text(card.payment_system.code().to_owned()),
            Cell::Text(card.card_type.title().to_owned()),
            Cell::Amount(card.amount),
            Cell::Text(
                card.currency
                    .map_or_else(String::new, |currency| currency.code().to_owned()),
            ),
            date_or_empty(card.due_date),
            card.grace_period_days
                .map_or(Cell::Empty, |days| Cell::Amount(Decimal::from(days))),
            amount_or_empty(card.next_payment_amount),
            Cell::Text(
                if card.affects_deposit_rate {
                    "Условно повышает"
                } else {
                    "Нет"
                }
                .to_owned(),
            ),
            amount_or_empty(card.min_monthly_spend),
            Cell::Text(if linked.is_empty() {
                "—".to_owned()
            } else {
                linked
            }),
        ]);
    }
    table
}

/// Таблица отчёта «Общая аналитика»: итоги по категориям и общие итоги.
pub fn analysis_table(summary: &AnalysisSummary) -> Table {
    let mut table = Table::new(
        "Анализ",
        &[
            "Тип",
            "Категория",
            "Валюта",
            "Сумма",
            "Операций",
            "Доля, %",
            "Регулярная",
        ],
    );
    for category in &summary.categories {
        table.push(vec![
            Cell::Text(category.kind.title().to_owned()),
            Cell::Text(category.category_name.clone()),
            Cell::Text(category.currency.code().to_owned()),
            Cell::Amount(category.amount),
            Cell::Text(category.transaction_count.to_string()),
            Cell::Amount(category.share_percent),
            Cell::Text(
                if category.is_regular {
                    "Да"
                } else {
                    "Нет"
                }
                .to_owned(),
            ),
        ]);
    }
    for total in &summary.totals {
        let regular = total.regular.as_ref().map(|regular| {
            format!(
                " (регулярные: {}, {} операция(ей))",
                regular.amount, regular.transaction_count
            )
        });
        table.push(vec![
            Cell::Text(format!("Итого: {}", total.kind.title())),
            Cell::Text(regular.unwrap_or_else(String::new)),
            Cell::Text(total.currency.code().to_owned()),
            Cell::Amount(total.amount),
            Cell::Text(total.transaction_count.to_string()),
            Cell::Empty,
            Cell::Empty,
        ]);
    }
    table
}

#[cfg(test)]
mod tests {
    use super::*;
    use finance_core::{
        Currency, InterestDestination, PaymentCardType, PaymentSystem, SavingsTerm,
        TransferOperationType,
    };
    use rust_decimal::Decimal;

    fn transaction(date: &str, amount: &str, comment: &str) -> FinancialTransaction {
        FinancialTransaction {
            id: 1,
            date: date.parse().unwrap(),
            category_id: 1,
            category_name: "Продукты".to_owned(),
            is_regular: false,
            amount: Decimal::from_str_exact(amount).unwrap(),
            currency: Currency::Rub,
            comment: comment.to_owned(),
            expense_place_id: None,
            expense_place_name: None,
            payment_document_id: None,
            affects_deposit_rate: false,
            payment_document_balance_applied: false,
        }
    }

    #[test]
    fn transactions_table_income_has_five_columns() {
        let rows = vec![transaction("2026-01-15", "1500.50", "зарплата")];
        let table = transactions_table("Доходы", TransactionKind::Income, &rows);
        assert_eq!(table.title, "Доходы");
        assert_eq!(
            table.headers,
            ["Дата", "Категория", "Сумма", "Валюта", "Комментарий"]
        );
        assert_eq!(table.rows.len(), 1);
        assert_eq!(table.rows[0].len(), 5);
        assert_eq!(
            table.rows[0][2],
            Cell::Amount(Decimal::from_str_exact("1500.50").unwrap())
        );
    }

    #[test]
    fn transactions_table_expense_includes_place() {
        let mut row = transaction("2026-01-15", "100", "");
        row.expense_place_name = Some("Магнит".to_owned());
        let table = transactions_table("Расходы", TransactionKind::Expense, &[row]);
        assert_eq!(
            table.headers,
            [
                "Дата",
                "Категория",
                "Сумма",
                "Валюта",
                "Место покупки",
                "Комментарий"
            ]
        );
        assert_eq!(table.rows[0][4], Cell::Text("Магнит".to_owned()));
        assert_eq!(table.rows[0][5], Cell::Empty);
    }

    #[test]
    fn cell_number_respects_f64_precision_limit() {
        let small = Cell::Amount(Decimal::from_str_exact("123456789012345").unwrap());
        assert!(small.number().is_some());
        let long = Cell::Amount(Decimal::from_str_exact("1234567890123456").unwrap());
        assert!(long.number().is_none());
        assert_eq!(Cell::Text("x".to_owned()).number(), None);
    }

    #[test]
    fn cell_display_formats_date_and_amount() {
        assert_eq!(
            Cell::Date("2026-03-09".parse().unwrap()).display(),
            "2026-03-09"
        );
        assert_eq!(
            Cell::Amount(Decimal::from_str_exact("10.25").unwrap()).display(),
            "10.25"
        );
        assert_eq!(Cell::Empty.display(), "");
    }

    #[test]
    fn savings_table_maps_term_and_destination_titles() {
        let account = SavingsAccount {
            id: 1,
            bank_id: 1,
            bank_name: "Банк".to_owned(),
            title: "Вклад".to_owned(),
            amount: Decimal::from_str_exact("1000").unwrap(),
            currency: Some(Currency::Rub),
            base_rate: Decimal::from_str_exact("12.5").unwrap(),
            rate_after_threshold: None,
            threshold_amount: None,
            opened_date: None,
            interest_accrual_date: None,
            term_type: SavingsTerm::Unlimited,
            term_end_date: None,
            interest_destination: InterestDestination::Reinvest,
            is_active: true,
        };
        let table = savings_table(&[account]);
        let row = &table.rows[0];
        assert_eq!(row[8], Cell::Text("Бессрочный".to_owned()));
        assert_eq!(row[10], Cell::Text("Капитализация".to_owned()));
        assert_eq!(row[12], Cell::Text("Да".to_owned()));
        assert_eq!(row[3], Cell::Text("RUB".to_owned()));
    }

    #[test]
    fn transfers_table_labels_endpoints() {
        let cards = vec![PaymentDocument {
            id: 7,
            name: Some("Пension".to_owned()),
            bank_id: 1,
            bank_name: "Банк".to_owned(),
            payment_system: PaymentSystem::Mir,
            card_type: PaymentCardType::Debit,
            amount: Decimal::ZERO,
            currency: Some(Currency::Rub),
            due_date: None,
            grace_period_days: None,
            next_payment_amount: None,
            affects_deposit_rate: false,
            min_monthly_spend: None,
            linked_savings: Vec::new(),
        }];
        let entry = TransferRecord {
            id: 1,
            operation_date: "2026-02-01".parse().unwrap(),
            operation_type: TransferOperationType::TopUp,
            source: TransferEndpoint::External,
            destination: TransferEndpoint::Card(7),
            amount: Decimal::from_str_exact("100").unwrap(),
            currency: Currency::Rub,
            comment: None,
        };
        let table = transfers_table(&[entry], &cards, &[]);
        assert_eq!(table.rows[0][2], Cell::Text("Внешние средства".to_owned()));
        assert_eq!(table.rows[0][3], Cell::Text("Пension · Банк".to_owned()));
        assert_eq!(table.rows[0][1], Cell::Text("Пополнение".to_owned()));
    }

    #[test]
    fn cards_table_rows_match_headers() {
        let card = PaymentDocument {
            id: 7,
            name: None,
            bank_id: 1,
            bank_name: "Банк".to_owned(),
            payment_system: PaymentSystem::Visa,
            card_type: PaymentCardType::Credit,
            amount: Decimal::from_str_exact("1000").unwrap(),
            currency: Some(Currency::Rub),
            due_date: Some("2026-03-01".parse().unwrap()),
            grace_period_days: Some(30),
            next_payment_amount: Some(Decimal::from_str_exact("500").unwrap()),
            affects_deposit_rate: true,
            min_monthly_spend: Some(Decimal::from_str_exact("50000").unwrap()),
            linked_savings: Vec::new(),
        };
        let table = cards_table(&[card]);
        assert_eq!(table.rows[0].len(), table.headers.len());
        assert_eq!(table.headers[9], "Условие ставки");
        assert_eq!(table.rows[0][9], Cell::Text("Условно повышает".to_owned()));
    }

    #[test]
    fn analysis_table_appends_totals() {
        use finance_core::{AnalysisCategoryTotal, AnalysisTotal};
        let summary = AnalysisSummary {
            categories: vec![AnalysisCategoryTotal {
                kind: TransactionKind::Expense,
                category_id: 1,
                category_name: "Продукты".to_owned(),
                currency: Currency::Rub,
                amount: Decimal::from_str_exact("100").unwrap(),
                transaction_count: 3,
                share_percent: Decimal::from_str_exact("100").unwrap(),
                is_regular: false,
            }],
            totals: vec![AnalysisTotal {
                kind: TransactionKind::Expense,
                currency: Currency::Rub,
                amount: Decimal::from_str_exact("100").unwrap(),
                transaction_count: 3,
                regular: None,
            }],
        };
        let table = analysis_table(&summary);
        assert_eq!(table.rows.len(), 2);
        assert_eq!(table.rows[1][0], Cell::Text("Итого: Расходы".to_owned()));
    }
}
