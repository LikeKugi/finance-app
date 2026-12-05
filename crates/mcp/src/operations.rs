use crate::Permission;
use chrono::NaiveDate;
use finance_core::{
    Currency, InterestDestination, PaymentCardType, PaymentDocumentDetails, PaymentSystem,
    PriceFilter, SavingsDetails, SavingsTerm, TransactionKind, TransferDetails, TransferEndpoint,
    TransferOperationType,
};
use rusqlite::{Connection, OpenFlags};
use rust_decimal::Decimal;
use serde_json::{json, Value};
use std::str::FromStr;

fn string<'a>(a: &'a Value, key: &str) -> Result<&'a str, String> {
    a.get(key)
        .and_then(Value::as_str)
        .ok_or_else(|| format!("Требуется строка {key}"))
}
fn integer(a: &Value, key: &str) -> Result<i64, String> {
    a.get(key)
        .and_then(Value::as_i64)
        .ok_or_else(|| format!("Требуется целое число {key}"))
}
fn optional_int(a: &Value, key: &str) -> Result<Option<i64>, String> {
    match a.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(v) => v
            .as_i64()
            .map(Some)
            .ok_or_else(|| format!("Некорректное поле {key}")),
    }
}
fn opt_str<'a>(a: &'a Value, key: &str) -> Result<Option<&'a str>, String> {
    match a.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(v) => v
            .as_str()
            .map(Some)
            .ok_or_else(|| format!("Некорректное поле {key}")),
    }
}
fn flag(a: &Value, key: &str, default: bool) -> Result<bool, String> {
    match a.get(key) {
        None => Ok(default),
        Some(v) => v
            .as_bool()
            .ok_or_else(|| format!("Некорректное поле {key}")),
    }
}
fn parse<T: FromStr>(s: &str, key: &str) -> Result<T, String> {
    s.parse().map_err(|_| format!("Некорректное поле {key}"))
}
fn decimal(a: &Value, key: &str) -> Result<Decimal, String> {
    decimal_text(string(a, key)?, key)
}
fn opt_decimal(a: &Value, key: &str) -> Result<Option<Decimal>, String> {
    opt_str(a, key)?.map(|s| decimal_text(s, key)).transpose()
}
fn decimal_text(value: &str, key: &str) -> Result<Decimal, String> {
    if value.is_empty()
        || value.matches('.').count() > 1
        || value.chars().any(|c| !c.is_ascii_digit() && c != '.')
    {
        return Err(format!("Некорректное поле {key}"));
    }
    Decimal::from_str_exact(value).map_err(|_| format!("Некорректное поле {key}"))
}
fn date(a: &Value, key: &str) -> Result<NaiveDate, String> {
    NaiveDate::parse_from_str(string(a, key)?, "%Y-%m-%d")
        .map_err(|_| format!("Некорректная дата {key}"))
}
fn opt_date(a: &Value, key: &str) -> Result<Option<NaiveDate>, String> {
    opt_str(a, key)?
        .map(|s| {
            NaiveDate::parse_from_str(s, "%Y-%m-%d").map_err(|_| format!("Некорректная дата {key}"))
        })
        .transpose()
}
fn optional_parsed<T: FromStr>(a: &Value, key: &str) -> Result<Option<T>, String> {
    opt_str(a, key)?.map(|s| parse(s, key)).transpose()
}
fn kind(value: &str) -> Result<TransactionKind, String> {
    match value {
        "income" => Ok(TransactionKind::Income),
        "expense" => Ok(TransactionKind::Expense),
        _ => Err("kind: используйте income или expense".into()),
    }
}
fn page<T: serde::Serialize>(rows: Vec<T>, offset: usize, limit: usize) -> Value {
    let total = rows.len();
    let items: Vec<T> = rows.into_iter().skip(offset).take(limit).collect();
    let next = offset.saturating_add(items.len());
    json!({"items":items,"next_offset": if next < total {Some(next)} else {None}})
}
fn conn(path: &std::path::Path, read_only: bool) -> Result<Connection, String> {
    let flags = if read_only {
        OpenFlags::SQLITE_OPEN_READ_ONLY
    } else {
        OpenFlags::SQLITE_OPEN_READ_WRITE
    };
    let c = Connection::open_with_flags(path, flags).map_err(|e| e.to_string())?;
    c.busy_timeout(std::time::Duration::from_secs(5))
        .map_err(|e| e.to_string())?;
    c.execute_batch("PRAGMA foreign_keys = ON")
        .map_err(|e| e.to_string())?;
    Ok(c)
}

pub fn tools() -> Vec<Value> {
    let defs = [
 ("list_data", "Список данных: incomes, expenses, transfers, savings, payment_documents, banks, income_categories, expense_categories, expense_places, prices, currencies, settings. Параметры offset и limit.", json!({"dataset":{"type":"string"},"offset":{"type":"integer","minimum":0},"limit":{"type":"integer","minimum":1,"maximum":500}}), vec!["dataset"]),
 ("analyze", "Общая аналитика по категориям и валютам, с включительными границами дат YYYY-MM-DD.", json!({"date_from":{"type":"string"},"date_to":{"type":"string"}}), vec![]),
 ("add_transaction", "Добавить доход или расход. Денежные значения передаются строкой; дата YYYY-MM-DD.", json!({"kind":{"enum":["income","expense"]},"date":{"type":"string"},"category_id":{"type":"integer"},"amount":{"type":"string"},"currency":{"enum":["RUB","USD"]},"comment":{"type":"string"},"payment_document_id":{"type":"integer"},"expense_place_id":{"type":"integer"},"affects_deposit_rate":{"type":"boolean"}}), vec!["kind","date","category_id","amount","currency"]),
 ("add_bank", "Добавить банк.", json!({"name":{"type":"string"},"comment":{"type":"string"}}), vec!["name"]),
 ("add_category", "Добавить категорию дохода или расхода.", json!({"kind":{"enum":["income","expense"]},"name":{"type":"string"},"parent_id":{"type":"integer"},"is_regular":{"type":"boolean"}}), vec!["kind","name"]),
 ("add_expense_place", "Добавить место покупки.", json!({"name":{"type":"string"},"comment":{"type":"string"}}), vec!["name"]),
 ("add_currency", "Добавить валюту без курса.", json!({"code":{"type":"string"},"name":{"type":"string"}}), vec!["code","name"]),
 ("add_price", "Добавить цену товара.", json!({"name":{"type":"string"},"date":{"type":"string"},"amount":{"type":"string"},"currency":{"enum":["RUB","USD"]},"expense_place_id":{"type":"integer"}}), vec!["name","date","amount","currency","expense_place_id"]),
 ("add_savings", "Добавить вклад. term_type: limited или unlimited; interest_destination: reinvest, withdraw или other.", json!({"bank_id":{"type":"integer"},"title":{"type":"string"},"amount":{"type":"string"},"currency":{"enum":["RUB","USD"]},"base_rate":{"type":"string"},"rate_after_threshold":{"type":"string"},"threshold_amount":{"type":"string"},"opened_date":{"type":"string"},"interest_accrual_date":{"type":"string"},"term_type":{"enum":["limited","unlimited"]},"term_end_date":{"type":"string"},"interest_destination":{"enum":["reinvest","withdraw","other"]},"is_active":{"type":"boolean"}}), vec!["bank_id","title","amount","base_rate","term_type","interest_destination"]),
 ("add_payment_document", "Добавить карту. Для credit укажите due_date и grace_period_days.", json!({"name":{"type":"string"},"bank_id":{"type":"integer"},"payment_system":{"enum":["VISA","MasterCard","MIR"]},"card_type":{"enum":["debit","credit"]},"amount":{"type":"string"},"currency":{"enum":["RUB","USD"]},"due_date":{"type":"string"},"grace_period_days":{"type":"integer"},"next_payment_amount":{"type":"string"},"affects_deposit_rate":{"type":"boolean"},"min_monthly_spend":{"type":"string"},"savings_ids":{"type":"array","items":{"type":"integer"}}}), vec!["bank_id","payment_system","card_type","amount"]),
 ("add_transfer", "Добавить перевод: стороны external, cash, card:<id>, savings:<id>.", json!({"operation_date":{"type":"string"},"operation_type":{"enum":["top_up","transfer","withdrawal"]},"source":{"type":"string"},"destination":{"type":"string"},"amount":{"type":"string"},"currency":{"enum":["RUB","USD"]},"comment":{"type":"string"}}), vec!["operation_date","operation_type","source","destination","amount","currency"]),
 ];
    defs.into_iter().map(|(name,description,props,required)| json!({"name":name,"description":description,"inputSchema":{"type":"object","properties":props,"required":required,"additionalProperties":false},"annotations":{"readOnlyHint":name=="list_data" || name=="analyze","destructiveHint":false,"idempotentHint":name=="list_data" || name=="analyze","openWorldHint":false}})).collect()
}

pub fn call(
    path: &std::path::Path,
    permission: Permission,
    name: &str,
    a: &Value,
) -> Result<Value, String> {
    if name != "list_data" && name != "analyze" && permission != Permission::Write {
        return Err("Ключ позволяет только чтение".into());
    }
    if !a.is_object() {
        return Err("Параметры должны быть объектом".into());
    }
    let descriptors = tools();
    let descriptor = descriptors
        .iter()
        .find(|t| t["name"] == name)
        .ok_or("Неизвестный инструмент")?;
    let properties = descriptor["inputSchema"]["properties"]
        .as_object()
        .ok_or("Некорректная схема инструмента")?;
    for key in a.as_object().ok_or("Некорректные параметры")?.keys() {
        if !properties.contains_key(key) {
            return Err(format!("Неизвестный параметр: {key}"));
        }
    }
    let c = conn(path, name == "list_data" || name == "analyze")?;
    let error = |e: finance_db::DbError| e.to_string();
    let id = match name {
        "analyze" => {
            let rows = finance_db::load_analysis_transactions(
                path,
                opt_date(a, "date_from")?,
                opt_date(a, "date_to")?,
                None,
            )
            .map_err(error)?;
            return Ok(json!(
                finance_core::summarize_analysis(&rows).map_err(|e| e.to_string())?
            ));
        }
        "list_data" => {
            let dataset = string(a, "dataset")?;
            let offset = a
                .get("offset")
                .map(|v| v.as_u64().ok_or("Некорректный offset"))
                .transpose()?
                .unwrap_or(0) as usize;
            let limit = a
                .get("limit")
                .map(|v| v.as_u64().ok_or("Некорректный limit"))
                .transpose()?
                .unwrap_or(100);
            if !(1..=500).contains(&limit) {
                return Err("limit должен быть от 1 до 500".into());
            }
            macro_rules! page {
                ($rows:expr) => {
                    page($rows.map_err(error)?, offset, limit as usize)
                };
            }
            let data = match dataset {
                "incomes" | "expenses" => page!(finance_db::list_transactions(
                    &c,
                    if dataset == "incomes" {
                        TransactionKind::Income
                    } else {
                        TransactionKind::Expense
                    },
                    None,
                    None,
                    None,
                    None,
                    ""
                )),
                "transfers" => page!(finance_db::list_transfers_filtered(
                    &c, None, None, None, None, None, None, ""
                )),
                "savings" => page!(finance_db::list_savings(&c, None, None, "")),
                "payment_documents" => {
                    page!(finance_db::list_payment_documents(&c, None, None, None))
                }
                "banks" => page!(finance_db::list_banks(&c)),
                "income_categories" | "expense_categories" => page!(finance_db::list_categories(
                    &c,
                    if dataset == "income_categories" {
                        TransactionKind::Income
                    } else {
                        TransactionKind::Expense
                    },
                    true
                )),
                "expense_places" => page!(finance_db::list_expense_places(&c)),
                "prices" => {
                    page!(finance_db::list_prices(&c, PriceFilter::default()))
                }
                "currencies" => page!(finance_db::list_currencies(&c)),
                "settings" => page(
                    finance_db::list_app_settings(&c)
                        .map_err(error)?
                        .into_iter()
                        .map(|(key, value)| json!({"key":key,"value":value}))
                        .collect::<Vec<_>>(),
                    offset,
                    limit as usize,
                ),
                _ => return Err("Неизвестный набор данных".into()),
            };
            return Ok(data);
        }
        "add_transaction" => finance_db::save_transaction_with_card_and_rate_effect_and_place(
            &c,
            kind(string(a, "kind")?)?,
            None,
            date(a, "date")?,
            integer(a, "category_id")?,
            decimal(a, "amount")?,
            parse::<Currency>(string(a, "currency")?, "currency")?,
            opt_str(a, "comment")?.unwrap_or(""),
            optional_int(a, "payment_document_id")?,
            flag(a, "affects_deposit_rate", false)?,
            optional_int(a, "expense_place_id")?,
        )
        .map_err(error)?,
        "add_bank" => finance_db::save_bank(
            &c,
            None,
            string(a, "name")?,
            opt_str(a, "comment")?.unwrap_or(""),
        )
        .map_err(error)?,
        "add_category" => {
            let k = kind(string(a, "kind")?)?;
            let regular = match a.get("is_regular") {
                Some(v) => Some(v.as_bool().ok_or("Некорректный is_regular")?),
                None => None,
            };
            finance_db::save_category(
                &c,
                k,
                None,
                string(a, "name")?,
                optional_int(a, "parent_id")?,
                true,
                regular,
            )
            .map_err(error)?
        }
        "add_expense_place" => {
            finance_db::save_expense_place(&c, None, string(a, "name")?, opt_str(a, "comment")?)
                .map_err(error)?
        }
        "add_currency" => {
            finance_db::add_currency(&c, string(a, "code")?, string(a, "name")?).map_err(error)?;
            return Ok(json!({"code":string(a,"code")?}));
        }
        "add_price" => finance_db::save_price(
            &c,
            None,
            string(a, "name")?,
            date(a, "date")?,
            decimal(a, "amount")?,
            parse(string(a, "currency")?, "currency")?,
            integer(a, "expense_place_id")?,
        )
        .map_err(error)?,
        "add_savings" => {
            let d = SavingsDetails {
                bank_id: integer(a, "bank_id")?,
                title: string(a, "title")?.into(),
                amount: decimal(a, "amount")?,
                currency: optional_parsed(a, "currency")?,
                base_rate: decimal(a, "base_rate")?,
                rate_after_threshold: opt_decimal(a, "rate_after_threshold")?,
                threshold_amount: opt_decimal(a, "threshold_amount")?,
                opened_date: opt_date(a, "opened_date")?,
                interest_accrual_date: opt_date(a, "interest_accrual_date")?,
                term_type: parse::<SavingsTerm>(string(a, "term_type")?, "term_type")?,
                term_end_date: opt_date(a, "term_end_date")?,
                interest_destination: parse::<InterestDestination>(
                    string(a, "interest_destination")?,
                    "interest_destination",
                )?,
                is_active: flag(a, "is_active", true)?,
            };
            finance_db::save_savings(&c, None, &d).map_err(error)?
        }
        "add_payment_document" => {
            let ids = match a.get("savings_ids") {
                None => vec![],
                Some(v) => v
                    .as_array()
                    .ok_or("Некорректный savings_ids")?
                    .iter()
                    .map(|x| x.as_i64().ok_or("Некорректный savings_ids".to_string()))
                    .collect::<Result<Vec<_>, _>>()?,
            };
            let d = PaymentDocumentDetails {
                name: opt_str(a, "name")?.map(str::to_owned),
                bank_id: integer(a, "bank_id")?,
                payment_system: parse::<PaymentSystem>(
                    string(a, "payment_system")?,
                    "payment_system",
                )?,
                card_type: parse::<PaymentCardType>(string(a, "card_type")?, "card_type")?,
                amount: decimal(a, "amount")?,
                currency: optional_parsed(a, "currency")?,
                due_date: opt_date(a, "due_date")?,
                grace_period_days: optional_int(a, "grace_period_days")?,
                next_payment_amount: opt_decimal(a, "next_payment_amount")?,
                affects_deposit_rate: flag(a, "affects_deposit_rate", false)?,
                min_monthly_spend: opt_decimal(a, "min_monthly_spend")?,
                savings_ids: ids,
            };
            finance_db::save_payment_document(&c, None, &d).map_err(error)?
        }
        "add_transfer" => {
            let d = TransferDetails {
                operation_date: date(a, "operation_date")?,
                operation_type: parse::<TransferOperationType>(
                    string(a, "operation_type")?,
                    "operation_type",
                )?,
                source: parse::<TransferEndpoint>(string(a, "source")?, "source")?,
                destination: parse::<TransferEndpoint>(string(a, "destination")?, "destination")?,
                amount: decimal(a, "amount")?,
                currency: parse(string(a, "currency")?, "currency")?,
                comment: opt_str(a, "comment")?.map(str::to_owned),
            };
            finance_db::save_transfer(&c, None, &d).map_err(error)?
        }
        _ => return Err("Неизвестный инструмент".into()),
    };
    Ok(json!({"id":id}))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn creates_supported_records_and_rejects_unsafe_inputs() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("data.db");
        let db = finance_db::initialize(&path).unwrap();
        let call = |name, args| super::call(&path, Permission::Write, name, &args).unwrap();
        let bank = call("add_bank", json!({"name":"Тест"}))["id"]
            .as_i64()
            .unwrap();
        let savings = call("add_savings", json!({"bank_id":bank,"title":"Вклад","amount":"10.00","currency":"RUB","base_rate":"5","term_type":"unlimited","interest_destination":"other"}))["id"].as_i64().unwrap();
        let card = call("add_payment_document", json!({"bank_id":bank,"payment_system":"MasterCard","card_type":"debit","amount":"5.00","currency":"RUB"}))["id"].as_i64().unwrap();
        let place = call("add_expense_place", json!({"name":"Магазин"}))["id"]
            .as_i64()
            .unwrap();
        call(
            "add_category",
            json!({"kind":"expense","name":"Тест","is_regular":true}),
        );
        call("add_currency", json!({"code":"EUR","name":"Евро"}));
        call(
            "add_price",
            json!({"name":"Продукт","date":"2026-01-02","amount":"1.23","currency":"RUB","expense_place_id":place}),
        );
        call(
            "add_transfer",
            json!({"operation_date":"2026-01-02","operation_type":"transfer","source":format!("card:{card}"),"destination":format!("savings:{savings}"),"amount":"2.10","currency":"RUB"}),
        );
        assert_eq!(
            finance_db::list_savings(&db, None, None, "").unwrap()[0].amount,
            Decimal::new(1210, 2)
        );
        assert_eq!(
            finance_db::list_payment_documents(&db, None, None, None).unwrap()[0].amount,
            Decimal::new(290, 2)
        );
        let current = &finance_db::list_savings(&db, None, None, "").unwrap()[0];
        let stale_savings = SavingsDetails {
            bank_id: current.bank_id,
            title: current.title.clone(),
            amount: Decimal::new(1000, 2),
            currency: current.currency,
            base_rate: current.base_rate,
            rate_after_threshold: current.rate_after_threshold,
            threshold_amount: current.threshold_amount,
            opened_date: current.opened_date,
            interest_accrual_date: current.interest_accrual_date,
            term_type: current.term_type,
            term_end_date: current.term_end_date,
            interest_destination: current.interest_destination,
            is_active: current.is_active,
        };
        assert!(matches!(
            finance_db::save_savings_if_balance_unchanged(
                &db,
                savings,
                &stale_savings,
                Decimal::new(1000, 2)
            ),
            Err(finance_db::DbError::ConcurrentBalanceModification)
        ));
        let stale_card = PaymentDocumentDetails {
            name: None,
            bank_id: bank,
            payment_system: PaymentSystem::MasterCard,
            card_type: PaymentCardType::Debit,
            amount: Decimal::new(500, 2),
            currency: Some(Currency::Rub),
            due_date: None,
            grace_period_days: None,
            next_payment_amount: None,
            affects_deposit_rate: false,
            min_monthly_spend: None,
            savings_ids: vec![],
        };
        assert!(matches!(
            finance_db::save_payment_document_if_balance_unchanged(
                &db,
                card,
                &stale_card,
                Decimal::new(500, 2)
            ),
            Err(finance_db::DbError::ConcurrentBalanceModification)
        ));
        assert!(super::call(
            &path,
            Permission::Write,
            "add_bank",
            &json!({"name":"x","id":1})
        )
        .is_err());
        assert!(super::call(&path,Permission::Write,"add_price",&json!({"name":"x","date":"2026-01-02","amount":"0.12345678901234567890123456789","currency":"RUB","expense_place_id":place})).is_err());
        let listed = super::call(
            &path,
            Permission::Read,
            "list_data",
            &json!({"dataset":"payment_documents"}),
        )
        .unwrap();
        assert_eq!(listed["items"][0]["payment_system"], "MasterCard");
        assert_eq!(listed["items"][0]["amount"], "2.9");
        assert_eq!(listed["items"][0]["currency"], "RUB");
        assert!(super::call(&path, Permission::Read, "add_bank", &json!({"name":"x"})).is_err());
        assert!(super::call(&path, Permission::Read, "analyze", &json!({})).is_ok());
        call("add_bank", json!({"name":"Второй"}));
        let first = super::call(
            &path,
            Permission::Read,
            "list_data",
            &json!({"dataset":"banks","limit":1}),
        )
        .unwrap();
        let second = super::call(
            &path,
            Permission::Read,
            "list_data",
            &json!({"dataset":"banks","limit":1,"offset":1}),
        )
        .unwrap();
        assert_eq!(first["next_offset"], 1);
        assert!(second["next_offset"].is_null());
        assert_ne!(first["items"][0]["id"], second["items"][0]["id"]);
    }
}
