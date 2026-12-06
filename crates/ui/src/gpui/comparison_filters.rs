//! Чистые фильтры, состояние запросов и тесты вкладки «Сравнение».

use chrono::NaiveDate;
use finance_core::{
    ComparisonGranularity, Currency, DynamicsRow, ForecastRow, PeriodComparisonReport,
    TransactionKind,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ComparisonMode {
    Periods,
    Dynamics,
    Forecast,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ComparisonFilters {
    pub(crate) from: Option<NaiveDate>,
    pub(crate) to: Option<NaiveDate>,
    pub(crate) b_from: Option<NaiveDate>,
    pub(crate) b_to: Option<NaiveDate>,
    pub(crate) kind: TransactionKind,
    pub(crate) mode: ComparisonMode,
    pub(crate) category_id: Option<i64>,
    pub(crate) currency: Currency,
    pub(crate) granularity: ComparisonGranularity,
    pub(crate) horizon: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ParsedComparisonFilters {
    pub(crate) from: NaiveDate,
    pub(crate) to: NaiveDate,
    pub(crate) b: Option<(NaiveDate, NaiveDate)>,
    pub(crate) kind: TransactionKind,
    pub(crate) mode: ComparisonMode,
    pub(crate) category_id: Option<i64>,
    pub(crate) currency: Currency,
    pub(crate) granularity: ComparisonGranularity,
    pub(crate) horizon: u32,
}

pub(crate) fn parse_filters(
    filters: &ComparisonFilters,
) -> Result<ParsedComparisonFilters, String> {
    let (Some(from), Some(to)) = (filters.from, filters.to) else {
        return Err("Укажите начальную и конечную даты периода A".to_owned());
    };
    if from > to {
        return Err("Начало периода не может быть позже его окончания".to_owned());
    }
    let b = match filters.mode {
        ComparisonMode::Periods => {
            let (Some(b_from), Some(b_to)) = (filters.b_from, filters.b_to) else {
                return Err("Укажите начальную и конечную даты периода B".to_owned());
            };
            if b_from > b_to {
                return Err("Начало периода B не может быть позже его окончания".to_owned());
            }
            Some((b_from, b_to))
        }
        _ => None,
    };
    Ok(ParsedComparisonFilters {
        from,
        to,
        b,
        kind: filters.kind,
        mode: filters.mode,
        category_id: filters.category_id,
        currency: filters.currency,
        granularity: filters.granularity,
        horizon: filters.horizon,
    })
}

#[derive(Clone, PartialEq, Eq)]
pub(crate) struct ComparisonResult {
    pub(crate) period: Option<PeriodComparisonReport>,
    pub(crate) dynamics: Vec<DynamicsRow>,
    pub(crate) forecast: Result<Vec<ForecastRow>, String>,
    pub(crate) currencies: Vec<Currency>,
}

#[derive(Default)]
pub(crate) struct RequestTracker {
    pub(crate) generation: u64,
    pub(crate) applied: Option<ComparisonFilters>,
    pub(crate) loading: bool,
    pub(crate) result: Option<(ComparisonFilters, ComparisonResult)>,
    pub(crate) error: Option<(ComparisonFilters, String)>,
}

impl RequestTracker {
    pub(crate) fn start(&mut self, filters: ComparisonFilters) -> u64 {
        self.generation = self.generation.wrapping_add(1);
        self.applied = Some(filters);
        self.loading = true;
        self.error = None;
        self.generation
    }

    pub(crate) fn accept(
        &mut self,
        generation: u64,
        filters: ComparisonFilters,
        result: Result<ComparisonResult, String>,
    ) -> bool {
        if generation != self.generation || self.applied.as_ref() != Some(&filters) {
            return false;
        }
        self.loading = false;
        match result {
            Ok(result) => self.result = Some((filters, result)),
            Err(error) => self.error = Some((filters, error)),
        }
        true
    }

    pub(crate) fn current_error(&self) -> Option<&str> {
        let applied = self.applied.as_ref()?;
        self.error
            .as_ref()
            .filter(|(filters, _)| filters == applied)
            .map(|(_, message)| message.as_str())
    }

    pub(crate) fn current_result(&self) -> Option<&ComparisonResult> {
        let applied = self.applied.as_ref()?;
        if self.current_error().is_some() {
            return None;
        }
        self.result
            .as_ref()
            .filter(|(filters, _)| filters == applied)
            .map(|(_, result)| result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gpui::comparison::{
        comparison_period_rows, delta_is_favorable, delta_summary, sort_comparison_table_rows,
        ComparisonTableRow, SortValue, TABLE_HEIGHT, TABLE_ROW_HEIGHT, VISIBLE_TABLE_ROWS,
    };
    use crate::gpui::helpers::DATE_FORMAT;
    use finance_core::{ComparisonRow, ComparisonTotal};
    use gpui_kit::component::table::ColumnSort;
    use rust_decimal::Decimal;
    use std::collections::HashMap;

    fn filters(from: &str, to: &str, b_from: &str, b_to: &str) -> ComparisonFilters {
        let parse = |value: &str| {
            (!value.is_empty()).then(|| NaiveDate::parse_from_str(value, DATE_FORMAT).unwrap())
        };
        ComparisonFilters {
            from: parse(from),
            to: parse(to),
            b_from: parse(b_from),
            b_to: parse(b_to),
            kind: TransactionKind::Expense,
            mode: ComparisonMode::Periods,
            category_id: Some(4),
            currency: Currency::Rub,
            granularity: ComparisonGranularity::Month,
            horizon: 3,
        }
    }

    #[test]
    fn comparison_filter_requires_both_bounded_periods_in_period_mode() {
        let no_a = parse_filters(&filters("", "01.02.2027", "", ""));
        assert!(no_a.unwrap_err().contains("периода A"));
        let no_b = parse_filters(&filters("01.01.2027", "31.01.2027", "", ""));
        assert!(no_b.unwrap_err().contains("периода B"));
        let reversed_b = parse_filters(&filters(
            "01.01.2027",
            "31.01.2027",
            "01.12.2026",
            "30.11.2026",
        ));
        assert!(reversed_b.unwrap_err().contains("периода B"));
    }

    #[test]
    fn comparison_filter_rejects_reversed_period_a() {
        let parsed = parse_filters(&filters(
            "01.02.2027",
            "31.01.2027",
            "01.12.2026",
            "31.12.2026",
        ));
        assert!(parsed
            .unwrap_err()
            .contains("Начало периода не может быть позже"));
    }

    #[test]
    fn comparison_filter_parses_dates_category_and_currency() {
        let mut raw = filters("01.01.2027", "31.01.2027", "01.12.2026", "31.12.2026");
        raw.mode = ComparisonMode::Forecast;
        raw.category_id = Some(7);
        raw.currency = Currency::Usd;
        raw.horizon = 6;
        let parsed = parse_filters(&raw).unwrap();

        assert!(parsed.from == NaiveDate::from_ymd_opt(2027, 1, 1).unwrap());
        assert!(parsed.to == NaiveDate::from_ymd_opt(2027, 1, 31).unwrap());
        assert!(parsed.b.is_none());
        assert!(parsed.category_id == Some(7));
        assert!(parsed.currency == Currency::Usd);
        assert!(parsed.horizon == 6);
    }

    #[test]
    fn stale_comparison_result_does_not_replace_current() {
        let mut tracker = RequestTracker::default();
        let previous = filters("01.01.2027", "31.01.2027", "01.12.2026", "31.12.2026");
        let previous_generation = tracker.start(previous.clone());
        let current = filters("01.02.2027", "28.02.2027", "01.01.2027", "31.01.2027");
        tracker.start(current);
        let stale = ComparisonResult {
            period: None,
            dynamics: Vec::new(),
            forecast: Ok(Vec::new()),
            currencies: vec![Currency::Rub],
        };

        let accepted = tracker.accept(previous_generation, previous, Ok(stale));
        assert!(!accepted);
        assert!(tracker.current_result().is_none());
        assert!(tracker.loading);
    }

    #[test]
    fn comparison_delta_direction_depends_on_transaction_kind() {
        let total = ComparisonTotal {
            amount_a: Decimal::from(120),
            amount_b: Decimal::from(100),
            count_a: 2,
            count_b: 1,
            delta: Decimal::from(20),
            delta_percent: Some(Decimal::from(20)),
        };
        assert!(
            delta_summary(TransactionKind::Income, &total)
                == "Доходы: 20% к прошлому периоду (Δ 20)"
        );
        assert!(!delta_is_favorable(TransactionKind::Expense, total.delta));
        assert!(delta_is_favorable(TransactionKind::Income, total.delta));
    }

    #[test]
    fn table_rows_sort_by_exact_values_and_total_stays_last() {
        let row = |id: &str, amount: i64, total| ComparisonTableRow {
            id: id.to_owned(),
            cells: vec![id.to_owned(), amount.to_string()],
            values: vec![
                SortValue::Text(id.to_owned()),
                SortValue::Amount(Decimal::from(amount)),
            ],
            is_total: total,
        };
        let mut rows = vec![
            row("a", 5, false),
            row("b", 20, false),
            row("total", 0, true),
        ];

        sort_comparison_table_rows(&mut rows, Some((1, ColumnSort::Descending)));

        assert!(rows[0].id == "b");
        assert!(rows[1].id == "a");
        assert!(rows[2].id == "total");
    }

    #[test]
    fn comparison_table_viewport_contains_ten_rows_and_a_header() {
        assert_eq!(VISIBLE_TABLE_ROWS, 10);
        assert_eq!(TABLE_HEIGHT, TABLE_ROW_HEIGHT * 11.0);
    }

    #[test]
    fn period_report_rows_are_materialized_with_total_last() {
        let report = PeriodComparisonReport {
            rows: vec![ComparisonRow {
                category_id: 7,
                category_name: "Продукты".to_owned(),
                amount_a: Decimal::from(120),
                amount_b: Decimal::from(100),
                count_a: 2,
                count_b: 1,
                delta: Decimal::from(20),
                delta_percent: Some(Decimal::from(20)),
                share_a_percent: Decimal::from(100),
                share_b_percent: Decimal::from(100),
            }],
            total: ComparisonTotal {
                amount_a: Decimal::from(120),
                amount_b: Decimal::from(100),
                count_a: 2,
                count_b: 1,
                delta: Decimal::from(20),
                delta_percent: Some(Decimal::from(20)),
            },
        };

        let labels = HashMap::from([(7, "Продукты > Сыр".to_owned())]);
        let rows = comparison_period_rows(&report, Currency::Rub, &labels);

        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].cells[0], "Продукты > Сыр");
        assert!(matches!(
            &rows[0].values[0],
            SortValue::Text(label) if label == "Продукты > Сыр"
        ));
        assert_eq!(rows[0].cells[1], "120.00");
        assert!(!rows[0].is_total);
        assert!(rows[1].is_total);
        assert_eq!(rows[1].cells[0], "Итого");
    }

    #[test]
    fn unmapped_comparison_category_keeps_historical_name() {
        let report = PeriodComparisonReport {
            rows: vec![ComparisonRow {
                category_id: 99,
                category_name: "Удалённая категория".to_owned(),
                amount_a: Decimal::from(10),
                amount_b: Decimal::from(5),
                count_a: 1,
                count_b: 1,
                delta: Decimal::from(5),
                delta_percent: Some(Decimal::from(100)),
                share_a_percent: Decimal::from(100),
                share_b_percent: Decimal::from(100),
            }],
            total: ComparisonTotal {
                amount_a: Decimal::from(10),
                amount_b: Decimal::from(5),
                count_a: 1,
                count_b: 1,
                delta: Decimal::from(5),
                delta_percent: Some(Decimal::from(100)),
            },
        };

        let rows = comparison_period_rows(&report, Currency::Rub, &HashMap::new());

        assert_eq!(rows[0].cells[0], "Удалённая категория");
        assert!(matches!(
            &rows[0].values[0],
            SortValue::Text(label) if label == "Удалённая категория"
        ));
    }
}
