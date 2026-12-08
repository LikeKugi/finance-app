//! Точные расчёты для вкладки «Сравнение».
//!
//! Все суммы, доли, разности и прогнозы остаются `Decimal`; `f64` применяется
//! только на границе отрисовки графиков в UI. RUB и USD обрабатываются по одной
//! валюте за вызов и никогда не складываются.

use std::collections::BTreeMap;

use chrono::{Datelike, Days, Months, NaiveDate};
use rust_decimal::Decimal;

use crate::{AnalysisTransaction, Currency, TransactionKind};

/// Операция анализа вместе с датой: дата нужна для бакетов динамики.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DatedAnalysisTransaction {
    pub date: NaiveDate,
    pub transaction: AnalysisTransaction,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ComparisonGranularity {
    Week,
    Month,
    Quarter,
}

impl ComparisonGranularity {
    pub const ALL: [Self; 3] = [Self::Week, Self::Month, Self::Quarter];

    pub const fn title(self) -> &'static str {
        match self {
            Self::Week => "Недели",
            Self::Month => "Месяцы",
            Self::Quarter => "Кварталы",
        }
    }
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum ComparisonError {
    #[error("Начало периода не может быть позже его окончания")]
    InvalidDateRange,
    #[error("Сумма операции для сравнения должна быть положительной")]
    InvalidAmount,
    #[error("Переполнение при расчёте сравнения")]
    Overflow,
    #[error("Недостаточно данных для прогноза")]
    InsufficientHistory,
    #[error("Не удалось сформировать период прогноза")]
    InvalidForecastPeriod,
}

/// Бакет внутри выбранного интервала.
///
/// `start`/`end` — полные границы бакета (месяц, квартал или ISO-неделя),
/// `from`/`to` — его часть, фактически попавшая в выбранный интервал.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ComparisonBucket {
    pub label: String,
    pub start: NaiveDate,
    pub end: NaiveDate,
    pub from: NaiveDate,
    pub to: NaiveDate,
    pub amount: Decimal,
    pub transaction_count: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DynamicsRow {
    pub bucket: ComparisonBucket,
    /// Разность с предыдущим бакетом; у первого — `None`.
    pub delta: Option<Decimal>,
    /// Процент разности от предыдущего бакета; ноль в знаменателе даёт `None`.
    pub delta_percent: Option<Decimal>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ComparisonRow {
    pub category_id: i64,
    pub category_name: String,
    pub amount_a: Decimal,
    pub amount_b: Decimal,
    pub count_a: usize,
    pub count_b: usize,
    pub delta: Decimal,
    pub delta_percent: Option<Decimal>,
    pub share_a_percent: Decimal,
    pub share_b_percent: Decimal,
}

fn checked_add_amount(left: Decimal, right: Decimal) -> Result<Decimal, ComparisonError> {
    left.checked_add(right).ok_or(ComparisonError::Overflow)
}

fn matches(entry: &DatedAnalysisTransaction, kind: TransactionKind, currency: Currency) -> bool {
    entry.transaction.kind == kind && entry.transaction.currency == currency
}

fn delta_percent(delta: Decimal, base: Decimal) -> Result<Option<Decimal>, ComparisonError> {
    if base.is_zero() {
        return Ok(None);
    }
    let percent = delta
        .checked_div(base)
        .and_then(|share| share.checked_mul(Decimal::ONE_HUNDRED))
        .ok_or(ComparisonError::Overflow)?;
    Ok(Some(percent))
}

fn share_percent(amount: Decimal, total: Decimal) -> Result<Decimal, ComparisonError> {
    if total.is_zero() {
        return Ok(Decimal::ZERO);
    }
    amount
        .checked_div(total)
        .and_then(|share| share.checked_mul(Decimal::ONE_HUNDRED))
        .ok_or(ComparisonError::Overflow)
}

fn bucket_start(date: NaiveDate, granularity: ComparisonGranularity) -> Option<NaiveDate> {
    match granularity {
        ComparisonGranularity::Week => {
            date.checked_sub_days(Days::new(u64::from(date.weekday().num_days_from_monday())))
        }
        ComparisonGranularity::Month => NaiveDate::from_ymd_opt(date.year(), date.month(), 1),
        ComparisonGranularity::Quarter => {
            let month = (date.month0() / 3) * 3 + 1;
            NaiveDate::from_ymd_opt(date.year(), month, 1)
        }
    }
}

fn bucket_end(start: NaiveDate, granularity: ComparisonGranularity) -> Option<NaiveDate> {
    match granularity {
        ComparisonGranularity::Week => start.checked_add_days(Days::new(6)),
        ComparisonGranularity::Month => start.checked_add_months(Months::new(1))?.pred_opt(),
        ComparisonGranularity::Quarter => start.checked_add_months(Months::new(3))?.pred_opt(),
    }
}

fn bucket_label(start: NaiveDate, granularity: ComparisonGranularity) -> String {
    match granularity {
        // ISO-неделя может принадлежать другому году, поэтому используется
        // iso_week().year(), а не календарный год даты.
        ComparisonGranularity::Week => format!(
            "Нед. {} {}",
            start.iso_week().week(),
            start.iso_week().year()
        ),
        ComparisonGranularity::Month => start.format("%Y-%m").to_string(),
        ComparisonGranularity::Quarter => format!("{}-Q{}", start.year(), start.month0() / 3 + 1),
    }
}

/// Разбивает операции на непропущенные бакеты: пустые периоды остаются нулями.
pub fn bucket_transactions(
    transactions: &[DatedAnalysisTransaction],
    kind: TransactionKind,
    currency: Currency,
    from: NaiveDate,
    to: NaiveDate,
    granularity: ComparisonGranularity,
) -> Result<Vec<ComparisonBucket>, ComparisonError> {
    if from > to {
        return Err(ComparisonError::InvalidDateRange);
    }
    let Some(mut start) = bucket_start(from, granularity) else {
        return Err(ComparisonError::InvalidForecastPeriod);
    };
    let mut buckets = Vec::new();
    while start <= to {
        let end = bucket_end(start, granularity).ok_or(ComparisonError::InvalidForecastPeriod)?;
        let bucket_from = start.max(from);
        let bucket_to = end.min(to);
        let mut amount = Decimal::ZERO;
        let mut transaction_count = 0usize;
        for entry in transactions {
            if !matches(entry, kind, currency) || entry.date < bucket_from || entry.date > bucket_to
            {
                continue;
            }
            if entry.transaction.amount <= Decimal::ZERO {
                return Err(ComparisonError::InvalidAmount);
            }
            amount = checked_add_amount(amount, entry.transaction.amount)?;
            transaction_count = transaction_count
                .checked_add(1)
                .ok_or(ComparisonError::Overflow)?;
        }
        buckets.push(ComparisonBucket {
            label: bucket_label(start, granularity),
            start,
            end,
            from: bucket_from,
            to: bucket_to,
            amount,
            transaction_count,
        });
        start = end
            .checked_add_days(Days::new(1))
            .ok_or(ComparisonError::InvalidForecastPeriod)?;
    }
    Ok(buckets)
}

/// Добавляет к бакетам точную разность с предыдущим бакетом.
pub fn dynamics_rows(buckets: &[ComparisonBucket]) -> Result<Vec<DynamicsRow>, ComparisonError> {
    let mut rows = Vec::with_capacity(buckets.len());
    let mut previous: Option<Decimal> = None;
    for bucket in buckets {
        let (delta, delta_percent) = match previous {
            None => (None, None),
            Some(value) => {
                let delta = value
                    .checked_sub(bucket.amount)
                    .ok_or(ComparisonError::Overflow)?;
                (Some(delta), delta_percent(delta, value)?)
            }
        };
        rows.push(DynamicsRow {
            bucket: bucket.clone(),
            delta,
            delta_percent,
        });
        previous = Some(bucket.amount);
    }
    Ok(rows)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ComparisonTotal {
    pub amount_a: Decimal,
    pub amount_b: Decimal,
    pub count_a: usize,
    pub count_b: usize,
    pub delta: Decimal,
    pub delta_percent: Option<Decimal>,
    pub regular_amount_a: Decimal,
    pub regular_amount_b: Decimal,
    pub regular_count_a: usize,
    pub regular_count_b: usize,
    pub regular_delta: Decimal,
}

fn regular_totals(
    transactions: &[DatedAnalysisTransaction],
    kind: TransactionKind,
    currency: Currency,
) -> Result<(Decimal, usize), ComparisonError> {
    if kind != TransactionKind::Expense {
        return Ok((Decimal::ZERO, 0));
    }
    let mut amount = Decimal::ZERO;
    let mut count = 0usize;
    for entry in transactions {
        if matches(entry, kind, currency) && entry.transaction.is_regular {
            if entry.transaction.amount <= Decimal::ZERO {
                return Err(ComparisonError::InvalidAmount);
            }
            amount = checked_add_amount(amount, entry.transaction.amount)?;
            count = count.checked_add(1).ok_or(ComparisonError::Overflow)?;
        }
    }
    Ok((amount, count))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PeriodComparisonReport {
    pub rows: Vec<ComparisonRow>,
    pub total: ComparisonTotal,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ForecastRow {
    pub label: String,
    pub from: NaiveDate,
    pub to: NaiveDate,
    /// Оценка, а не фактическая сумма.
    pub estimate: Decimal,
    pub base_bucket_count: usize,
    pub base_weight_sum: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct CategoryKey(i64);

type CategoryTotals = BTreeMap<CategoryKey, (String, Decimal, usize)>;

fn category_totals(
    transactions: &[DatedAnalysisTransaction],
    kind: TransactionKind,
    currency: Currency,
) -> Result<(CategoryTotals, Decimal, usize), ComparisonError> {
    let mut rows = BTreeMap::new();
    let mut total = Decimal::ZERO;
    let mut count = 0usize;
    for entry in transactions {
        if !matches(entry, kind, currency) {
            continue;
        }
        let amount = entry.transaction.amount;
        if amount <= Decimal::ZERO {
            return Err(ComparisonError::InvalidAmount);
        }
        let slot = rows
            .entry(CategoryKey(entry.transaction.category_id))
            .or_insert_with(|| {
                (
                    entry.transaction.category_name.clone(),
                    Decimal::ZERO,
                    0usize,
                )
            });
        slot.1 = checked_add_amount(slot.1, amount)?;
        slot.2 = slot.2.checked_add(1).ok_or(ComparisonError::Overflow)?;
        total = checked_add_amount(total, amount)?;
        count = count.checked_add(1).ok_or(ComparisonError::Overflow)?;
    }
    Ok((rows, total, count))
}

/// Сравнивает категории двух периодов по одной валюте и одному виду операций.
pub fn compare_periods(
    transactions_a: &[DatedAnalysisTransaction],
    transactions_b: &[DatedAnalysisTransaction],
    kind: TransactionKind,
    currency: Currency,
) -> Result<PeriodComparisonReport, ComparisonError> {
    let (a, total_a, count_a) = category_totals(transactions_a, kind, currency)?;
    let (b, total_b, count_b) = category_totals(transactions_b, kind, currency)?;
    let (regular_amount_a, regular_count_a) = regular_totals(transactions_a, kind, currency)?;
    let (regular_amount_b, regular_count_b) = regular_totals(transactions_b, kind, currency)?;
    let delta_total = total_a
        .checked_sub(total_b)
        .ok_or(ComparisonError::Overflow)?;
    let mut rows = Vec::new();
    let keys: std::collections::BTreeSet<_> = a.keys().chain(b.keys()).copied().collect();
    for key in keys {
        let name_a = a.get(&key).map(|item| item.0.as_str());
        let name_b = b.get(&key).map(|item| item.0.as_str());
        let name = name_a.or(name_b).unwrap_or_default().to_owned();
        let amount_a = a.get(&key).map_or(Decimal::ZERO, |item| item.1);
        let amount_b = b.get(&key).map_or(Decimal::ZERO, |item| item.1);
        let count_row_a = a.get(&key).map_or(0, |item| item.2);
        let count_row_b = b.get(&key).map_or(0, |item| item.2);
        let delta = amount_a
            .checked_sub(amount_b)
            .ok_or(ComparisonError::Overflow)?;
        rows.push(ComparisonRow {
            category_id: key.0,
            category_name: name,
            amount_a,
            amount_b,
            count_a: count_row_a,
            count_b: count_row_b,
            delta,
            delta_percent: delta_percent(delta, amount_b)?,
            share_a_percent: share_percent(amount_a, total_a)?,
            share_b_percent: share_percent(amount_b, total_b)?,
        });
    }
    rows.sort_by(|left, right| {
        right
            .delta
            .abs()
            .cmp(&left.delta.abs())
            .then_with(|| left.category_name.cmp(&right.category_name))
            .then(left.category_id.cmp(&right.category_id))
    });
    Ok(PeriodComparisonReport {
        rows,
        total: ComparisonTotal {
            amount_a: total_a,
            amount_b: total_b,
            count_a,
            count_b,
            delta: delta_total,
            delta_percent: delta_percent(delta_total, total_b)?,
            regular_amount_a,
            regular_amount_b,
            regular_count_a,
            regular_count_b,
            regular_delta: regular_amount_a
                .checked_sub(regular_amount_b)
                .ok_or(ComparisonError::Overflow)?,
        },
    })
}

/// Взвешенный прогноз по полным месяцам периода A.
///
/// Веса старых бакетов убывают: самый свежий полный месяц имеет вес `n`,
/// предыдущий `n - 1` и так далее до `1`. Оценка каждого месяца горизонта
/// равна взвешенному среднему; результат — оценка, а не факт.
pub fn forecast_monthly(
    transactions: &[DatedAnalysisTransaction],
    kind: TransactionKind,
    currency: Currency,
    from: NaiveDate,
    to: NaiveDate,
    horizon: u32,
    today: NaiveDate,
) -> Result<Vec<ForecastRow>, ComparisonError> {
    if from > to || horizon == 0 {
        return Err(ComparisonError::InvalidDateRange);
    }
    let buckets = bucket_transactions(
        transactions,
        kind,
        currency,
        from,
        to,
        ComparisonGranularity::Month,
    )?;
    let full: Vec<_> = buckets
        .iter()
        .filter(|bucket| bucket.start >= from && bucket.end <= to && bucket.end <= today)
        .collect();
    if full.is_empty() {
        return Err(ComparisonError::InsufficientHistory);
    }
    let n = u64::try_from(full.len()).map_err(|_| ComparisonError::Overflow)?;
    let weight_sum = n
        .checked_mul(n.checked_add(1).ok_or(ComparisonError::Overflow)?)
        .and_then(|value| value.checked_div(2))
        .ok_or(ComparisonError::Overflow)?;
    let mut weighted = Decimal::ZERO;
    for (index, bucket) in full.iter().enumerate() {
        let weight =
            Decimal::from(u64::try_from(index + 1).map_err(|_| ComparisonError::Overflow)?);
        let contribution = bucket
            .amount
            .checked_mul(weight)
            .ok_or(ComparisonError::Overflow)?;
        weighted = checked_add_amount(weighted, contribution)?;
    }
    let average = weighted
        .checked_div(Decimal::from(weight_sum))
        .ok_or(ComparisonError::Overflow)?;

    let first_month = NaiveDate::from_ymd_opt(to.year(), to.month(), 1)
        .and_then(|date| date.checked_add_months(Months::new(1)))
        .ok_or(ComparisonError::InvalidForecastPeriod)?;
    let mut rows = Vec::with_capacity(horizon as usize);
    for offset in 1..=horizon {
        let start = first_month
            .checked_add_months(Months::new(offset - 1))
            .ok_or(ComparisonError::InvalidForecastPeriod)?;
        let end = start
            .checked_add_months(Months::new(1))
            .and_then(|date| date.pred_opt())
            .ok_or(ComparisonError::InvalidForecastPeriod)?;
        rows.push(ForecastRow {
            label: start.format("%Y-%m").to_string(),
            from: start,
            to: end,
            estimate: average,
            base_bucket_count: full.len(),
            base_weight_sum: weight_sum,
        });
    }
    Ok(rows)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{AnalysisTransaction, Currency, TransactionKind};
    use rust_decimal::Decimal;

    fn date(year: i32, month: u32, day: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(year, month, day).expect("valid test date")
    }

    fn entry(
        year: i32,
        month: u32,
        day: u32,
        category_id: i64,
        amount: i64,
    ) -> DatedAnalysisTransaction {
        DatedAnalysisTransaction {
            date: date(year, month, day),
            transaction: AnalysisTransaction {
                kind: TransactionKind::Expense,
                category_id,
                category_name: format!("Категория {category_id}"),
                amount: Decimal::from(amount),
                currency: Currency::Rub,
                is_regular: false,
            },
        }
    }

    #[test]
    fn buckets_keep_empty_months_and_use_inclusive_bounds() {
        let transactions = [
            entry(2026, 1, 1, 1, 10),
            entry(2026, 1, 31, 1, 5),
            entry(2026, 3, 1, 1, 7),
        ];
        let buckets = bucket_transactions(
            &transactions,
            TransactionKind::Expense,
            Currency::Rub,
            date(2026, 1, 1),
            date(2026, 3, 31),
            ComparisonGranularity::Month,
        )
        .unwrap();

        assert_eq!(buckets.len(), 3);
        assert_eq!(buckets[0].label, "2026-01");
        assert_eq!(buckets[0].amount, Decimal::from(15));
        assert_eq!(buckets[0].transaction_count, 2);
        assert_eq!(buckets[1].amount, Decimal::ZERO);
        assert_eq!(buckets[2].amount, Decimal::from(7));
    }

    #[test]
    fn week_buckets_start_on_monday_and_use_iso_week_number() {
        let transactions = [entry(2026, 1, 1, 1, 3)];
        let buckets = bucket_transactions(
            &transactions,
            TransactionKind::Expense,
            Currency::Rub,
            date(2026, 1, 1),
            date(2026, 1, 11),
            ComparisonGranularity::Week,
        )
        .unwrap();

        assert_eq!(buckets.len(), 2);
        assert_eq!(buckets[0].start, date(2025, 12, 29));
        assert_eq!(buckets[0].to, date(2026, 1, 4));
        assert_eq!(buckets[0].label, "Нед. 1 2026");
        assert_eq!(buckets[0].amount, Decimal::from(3));
    }

    #[test]
    fn bucket_rejects_reversed_period_and_non_positive_amount() {
        assert_eq!(
            bucket_transactions(
                &[],
                TransactionKind::Expense,
                Currency::Rub,
                date(2026, 2, 1),
                date(2026, 1, 1),
                ComparisonGranularity::Month,
            ),
            Err(ComparisonError::InvalidDateRange)
        );
        let mut invalid = entry(2026, 1, 1, 1, 1);
        invalid.transaction.amount = Decimal::ZERO;
        assert_eq!(
            bucket_transactions(
                &[invalid],
                TransactionKind::Expense,
                Currency::Rub,
                date(2026, 1, 1),
                date(2026, 1, 31),
                ComparisonGranularity::Month,
            ),
            Err(ComparisonError::InvalidAmount)
        );
    }

    #[test]
    fn compare_periods_uses_exact_delta_and_zero_base_has_no_percent() {
        let a = [entry(2026, 2, 1, 1, 100), entry(2026, 2, 2, 2, 50)];
        let b = [entry(2026, 1, 1, 1, 80), entry(2026, 1, 2, 3, 20)];
        let report = compare_periods(&a, &b, TransactionKind::Expense, Currency::Rub).unwrap();

        assert_eq!(report.total.amount_a, Decimal::from(150));
        assert_eq!(report.total.amount_b, Decimal::from(100));
        assert_eq!(report.total.delta, Decimal::from(50));
        assert_eq!(report.total.delta_percent, Some(Decimal::from(50)));
        let only_in_a = report.rows.iter().find(|row| row.category_id == 2).unwrap();
        assert_eq!(only_in_a.delta_percent, None);
        assert_eq!(only_in_a.share_a_percent.round_dp(2), Decimal::new(3333, 2));
    }

    #[test]
    fn dynamics_delta_from_previous_bucket_has_no_division_by_zero() {
        let buckets = bucket_transactions(
            &[entry(2026, 2, 1, 1, 20)],
            TransactionKind::Expense,
            Currency::Rub,
            date(2026, 1, 1),
            date(2026, 2, 28),
            ComparisonGranularity::Month,
        )
        .unwrap();
        let rows = dynamics_rows(&buckets).unwrap();

        assert_eq!(rows[0].delta, None);
        assert_eq!(rows[1].delta, Some(Decimal::from(-20)));
        assert_eq!(rows[1].delta_percent, None);
    }

    #[test]
    fn forecast_uses_linear_weights_and_complete_months_only() {
        let transactions = [
            entry(2026, 1, 15, 1, 100),
            entry(2026, 2, 15, 1, 200),
            entry(2026, 3, 15, 1, 600),
        ];
        // 31.03 ещё не наступила: март — неполный бакет и в базу не входит.
        let rows = forecast_monthly(
            &transactions,
            TransactionKind::Expense,
            Currency::Rub,
            date(2026, 1, 1),
            date(2026, 3, 31),
            3,
            date(2026, 3, 20),
        )
        .unwrap();

        assert_eq!(rows.len(), 3);
        assert_eq!(rows[0].label, "2026-04");
        assert_eq!(
            rows[0].estimate,
            Decimal::from(500).checked_div(Decimal::from(3)).unwrap()
        );
        assert_eq!(rows[0].base_bucket_count, 2);
        assert_eq!(rows[0].base_weight_sum, 3);
        assert_eq!(rows[2].to, date(2026, 6, 30));
    }

    #[test]
    fn forecast_without_complete_history_is_explicitly_insufficient() {
        assert_eq!(
            forecast_monthly(
                &[],
                TransactionKind::Income,
                Currency::Usd,
                date(2026, 3, 1),
                date(2026, 3, 31),
                1,
                date(2026, 3, 20),
            ),
            Err(ComparisonError::InsufficientHistory)
        );
    }
}
