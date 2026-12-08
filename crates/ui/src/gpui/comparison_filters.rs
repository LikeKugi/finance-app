//! Черновик сравнения, нормализованный запрос и состояние загрузки.

use std::{collections::HashMap, rc::Rc};

use chrono::{Datelike, Days, Months, NaiveDate};
use finance_core::{
    ComparisonGranularity, Currency, DynamicsRow, ForecastRow, PeriodComparisonReport,
    TransactionKind,
};

pub(crate) const HORIZONS: [u32; 4] = [1, 3, 6, 12];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ComparisonMode {
    Periods,
    Dynamics,
    Forecast,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Period {
    pub(crate) from: NaiveDate,
    pub(crate) to: NaiveDate,
}

impl Period {
    pub(crate) fn new(from: NaiveDate, to: NaiveDate) -> Option<Self> {
        (from <= to).then_some(Self { from, to })
    }

    pub(crate) fn days(self) -> i64 {
        (self.to - self.from).num_days() + 1
    }

    pub(crate) fn overlaps(self, other: Self) -> bool {
        self.from <= other.to && other.from <= self.to
    }
}

pub(crate) fn completed_months(today: NaiveDate, months: u32) -> Option<(Period, Period)> {
    if months == 0 {
        return None;
    }
    let current = today.with_day(1)?;
    let a_from = current.checked_sub_months(Months::new(months))?;
    let b_from = a_from.checked_sub_months(Months::new(months))?;

    Some((
        Period::new(a_from, current.pred_opt()?)?,
        Period::new(b_from, a_from.pred_opt()?)?,
    ))
}

pub(crate) fn previous_period(a: Period) -> Option<Period> {
    let days = u64::try_from(a.days()).ok().filter(|days| *days > 0)?;
    Period::new(
        a.from.checked_sub_days(Days::new(days))?,
        a.from.pred_opt()?,
    )
}

pub(crate) fn year_back(a: Period) -> Option<Period> {
    Period::new(
        a.from.checked_sub_months(Months::new(12))?,
        a.to.checked_sub_months(Months::new(12))?,
    )
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Scope {
    Periods { b: Period },
    Dynamics { granularity: ComparisonGranularity },
    Forecast { horizon: u32 },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ParsedComparisonFilters {
    pub(crate) a: Period,
    pub(crate) scope: Scope,
    pub(crate) kind: TransactionKind,
    pub(crate) category_id: Option<i64>,
    pub(crate) currency: Currency,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FilterIssue {
    MissingA,
    ReversedA,
    MissingB,
    ReversedB,
    Identical,
    InvalidHorizon,
}

impl FilterIssue {
    pub(crate) fn message(self) -> &'static str {
        match self {
            Self::MissingA => "Укажите обе даты основного периода.",
            Self::ReversedA => "Начало основного периода позже окончания.",
            Self::MissingB => "Укажите обе даты периода B.",
            Self::ReversedB => "Начало периода B позже окончания.",
            Self::Identical => "Периоды A и B совпадают. Выберите другие даты B.",
            Self::InvalidHorizon => "Выберите допустимый горизонт прогноза.",
        }
    }
}

pub(crate) fn parse_filters(
    filters: &ComparisonFilters,
) -> Result<ParsedComparisonFilters, FilterIssue> {
    let (Some(from), Some(to)) = (filters.from, filters.to) else {
        return Err(FilterIssue::MissingA);
    };
    let a = Period::new(from, to).ok_or(FilterIssue::ReversedA)?;
    let scope = match filters.mode {
        ComparisonMode::Periods => {
            let (Some(from), Some(to)) = (filters.b_from, filters.b_to) else {
                return Err(FilterIssue::MissingB);
            };
            let b = Period::new(from, to).ok_or(FilterIssue::ReversedB)?;
            if a == b {
                return Err(FilterIssue::Identical);
            }
            Scope::Periods { b }
        }
        ComparisonMode::Dynamics => Scope::Dynamics {
            granularity: filters.granularity,
        },
        ComparisonMode::Forecast if HORIZONS.contains(&filters.horizon) => Scope::Forecast {
            horizon: filters.horizon,
        },
        ComparisonMode::Forecast => return Err(FilterIssue::InvalidHorizon),
    };

    Ok(ParsedComparisonFilters {
        a,
        scope,
        kind: filters.kind,
        category_id: filters.category_id,
        currency: filters.currency,
    })
}

pub(crate) enum ComparisonResult {
    Periods(PeriodComparisonReport),
    Dynamics {
        rows: Vec<DynamicsRow>,
        operations: usize,
    },
    Forecast {
        history: Vec<DynamicsRow>,
        estimates: Result<Vec<ForecastRow>, String>,
    },
}

#[derive(Clone)]
pub(crate) struct Request {
    pub(crate) filters: ParsedComparisonFilters,
    // Используется только в UI: смена справочника в черновике не меняет старый отчёт.
    pub(crate) category_labels: Rc<HashMap<i64, String>>,
}

#[derive(Default)]
pub(crate) struct RequestTracker {
    generation: u64,
    pub(crate) requested: Option<Request>,
    pub(crate) shown: Option<(Request, ComparisonResult)>,
    pub(crate) loading: bool,
    pub(crate) error: Option<String>,
}

impl RequestTracker {
    pub(crate) fn start(&mut self, request: Request) -> u64 {
        self.generation = self.generation.wrapping_add(1);
        self.requested = Some(request);
        self.loading = true;
        self.error = None;
        self.generation
    }

    pub(crate) fn accept(
        &mut self,
        generation: u64,
        result: Result<ComparisonResult, String>,
    ) -> bool {
        if !self.loading || generation != self.generation {
            return false;
        }
        let Some(request) = self.requested.as_ref() else {
            return false;
        };

        self.loading = false;
        match result {
            Ok(report) => self.shown = Some((request.clone(), report)),
            Err(error) => self.error = Some(error),
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn date(y: i32, m: u32, d: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(y, m, d).unwrap()
    }

    fn draft() -> ComparisonFilters {
        let (a, b) = completed_months(date(2026, 12, 8), 1).unwrap();
        ComparisonFilters {
            from: Some(a.from),
            to: Some(a.to),
            b_from: Some(b.from),
            b_to: Some(b.to),
            kind: TransactionKind::Income,
            mode: ComparisonMode::Periods,
            category_id: None,
            currency: Currency::Rub,
            granularity: ComparisonGranularity::Month,
            horizon: 3,
        }
    }

    fn request(filters: &ComparisonFilters) -> Request {
        Request {
            filters: parse_filters(filters).unwrap(),
            category_labels: Rc::new(HashMap::new()),
        }
    }

    fn result() -> ComparisonResult {
        ComparisonResult::Dynamics {
            rows: Vec::new(),
            operations: 0,
        }
    }

    #[test]
    fn comparison_defaults_use_completed_months_and_handle_leap_year() {
        let (a, b) = completed_months(date(2026, 12, 8), 1).unwrap();
        assert_eq!((a.from, a.to), (date(2026, 11, 1), date(2026, 11, 30)));
        assert_eq!((b.from, b.to), (date(2026, 10, 1), date(2026, 10, 31)));

        let (a, _) = completed_months(date(2028, 3, 1), 1).unwrap();
        assert_eq!(a.to, date(2028, 2, 29));
        assert_eq!(a.days(), 29);

        let b = previous_period(a).unwrap();
        assert_eq!(a.days(), b.days());
        assert_eq!(b.to.succ_opt(), Some(a.from));
    }

    #[test]
    fn comparison_blocks_missing_reversed_and_equal_ranges() {
        let mut raw = draft();
        raw.b_from = raw.from;
        raw.b_to = raw.to;
        assert_eq!(parse_filters(&raw), Err(FilterIssue::Identical));

        raw.b_from = raw.to;
        raw.b_to = raw.from;
        assert_eq!(parse_filters(&raw), Err(FilterIssue::ReversedB));

        raw.from = None;
        assert_eq!(parse_filters(&raw), Err(FilterIssue::MissingA));
    }

    #[test]
    fn comparison_dynamics_ignores_hidden_fields() {
        let mut raw = draft();
        raw.mode = ComparisonMode::Dynamics;
        let original = parse_filters(&raw).unwrap();
        raw.b_from = None;
        raw.b_to = None;
        raw.horizon = 0;
        assert_eq!(parse_filters(&raw), Ok(original));
    }

    #[test]
    fn comparison_keeps_last_success_after_new_query_fails() {
        let mut tracker = RequestTracker::default();
        let mut raw = draft();
        raw.mode = ComparisonMode::Dynamics;
        let first = tracker.start(request(&raw));
        assert!(tracker.accept(first, Ok(result())));

        raw.currency = Currency::Usd;
        let second = tracker.start(request(&raw));
        assert!(tracker.loading);
        assert!(!tracker.accept(first, Ok(result())));
        assert!(tracker.accept(second, Err("Ошибка чтения".into())));
        assert_eq!(
            tracker.shown.as_ref().unwrap().0.filters.currency,
            Currency::Rub
        );
        assert_eq!(tracker.error.as_deref(), Some("Ошибка чтения"));
        assert!(!tracker.accept(second, Ok(result())));
    }

    #[test]
    fn comparison_ignores_stale_errors_after_newer_result() {
        let mut tracker = RequestTracker::default();
        let mut raw = draft();
        raw.mode = ComparisonMode::Dynamics;
        let first = tracker.start(request(&raw));
        raw.currency = Currency::Usd;
        let second = tracker.start(request(&raw));

        assert!(tracker.accept(second, Ok(result())));
        assert!(!tracker.accept(first, Err("Устаревшая ошибка".into())));
        assert_eq!(
            tracker.shown.as_ref().unwrap().0.filters.currency,
            Currency::Usd
        );
        assert!(tracker.error.is_none());
    }
}
