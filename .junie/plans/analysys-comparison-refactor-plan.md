## 1. План изменений

Вкладка сейчас смешивает **то, что пользователь редактирует**, и **то, по чему уже рассчитан отчёт**. Из-за этого первый запуск и сброс приводят к ошибке обязательных дат, ожидающий запрос скрывает предыдущий результат, а смена валюты или режима в форме может поменять подписи старого отчёта. Это нужно исправить до переделки графика: иначе даже хорошо оформленный график будет показывать данные в неверном контексте.

### Шаг 1. При первом открытии сразу показывать полезный отчёт

По умолчанию открыть режим **«Период к периоду»**, вид операций **«Доходы»**, валюту **RUB**, категорию **«Все категории»**. Период A — последний завершённый календарный месяц; B — календарный месяц перед ним. Например, при открытии 8 декабря 2026 года:

| Параметр | Значение |
|---|---|
| Период A | 01.11.2026–30.11.2026 |
| Период B | 01.10.2026–31.10.2026 |
| Действие | Параметры заполняются и применяются автоматически |

Завершённые месяцы нужны, чтобы не сравнивать первые несколько дней текущего месяца с полным предыдущим. При этом **месяцы могут иметь разную длину**. Отчёт показывает суммы за выбранные даты, не пересчитывает их на день и предупреждает о разной продолжительности.

**«Сбросить фильтры»** возвращает этот стартовый отчёт, а не очищает даты. Очистка отдельной даты — редактирование черновика: предыдущий отчёт остаётся виден, под соответствующей группой дат появляется пояснение, кнопка «Применить» недоступна до исправления.

Если операций нет, не нужно автоматически переключать пользователя на другую валюту, другой вид операций или всю историю. Вместо пустого контейнера показывается: **«По выбранным условиям операций нет»**, применённые даты и подсказка выбрать **«12 полных месяцев»**, другую валюту или все категории. Это не утверждение, что база пуста: пустой была именно текущая выборка.

### Шаг 2. Развести фильтры, запрос и показанный отчёт

| Состояние | Что видит пользователь |
|---|---|
| Фильтры изменены, но не применены | Прежний отчёт с прежними датами, валютой и режимом; сообщение «Настройки изменены» |
| Запрос выполняется | Статус загрузки над прежним отчётом. При первом открытии — статус загрузки без пустой таблицы |
| Запрос завершился | Карточки, график и таблица одновременно переключаются на новый результат |
| Запрос завершился ошибкой | Понятное сообщение и «Повторить запрос»; последний успешный отчёт сохраняется |
| Пришёл устаревший ответ | Ни данные, ни ошибка от старого запроса не попадают на экран |

В коде для этого нужны три отдельных объекта: черновик формы, параметры последнего запущенного запроса и последний успешно рассчитанный отчёт со своими параметрами. Валидация выполняется **до** регистрации запроса. Фоновое обновление повторяет последний запущенный запрос, а не применяет правки, которые пользователь ещё не подтвердил.

В форме остаются только относящиеся к режиму поля:

| Режим | Поля после общих фильтров |
|---|---|
| Период к периоду | A, B, быстрые действия «Предыдущие N дней» и «Год назад» |
| Динамика во времени | A и группировка |
| Прогноз | A и горизонт; факт для этого режима всегда группируется по месяцам |

Одинаковые A и B блокируются. Пересечение разрешено, но явно отмечается. Действие «Предыдущие N дней» берёт непосредственно предшествующий A диапазон той же длительности, а «Год назад» сдвигает обе границы календарно. Отчёт всегда подписывает разницу как **A − B**, а не «к прошлому периоду»: B может быть произвольным. Категория выбирается по ID, не по названию. При смене вида операций выбор категории сбрасывается, даже если в двух справочниках есть одинаковые ID.

### Шаг 3. Переделать графики под три разных вопроса

**«Период к периоду» — какие категории дали разницу?** Вверху три карточки: сумма и число операций A, сумма и число операций B, абсолютная и процентная разница. Ниже — до восьми категорий с наибольшей суммой в одном из двух периодов. У каждой категории **две горизонтальные полосы на одной шкале от нуля**: A сверху, B снизу. Справа от пары — \( \Delta = A - B \). Вместо удвоенного набора вертикальных подписей появляется одна подпись на категорию. Подсказка и панель деталей показывают полный путь категории, обе суммы, число операций и разницу. Остальные категории не исчезают: они доступны в полной таблице. График прямо указывает, сколько категорий показано.

Если в B не было операций, процент подписывается **«не рассчитан: в B нет операций»**. Если операции были, но сумма B равна нулю, причина другая: **«сумма B равна нулю»**. Абсолютная разница доступна в обоих случаях. Рост расходов или доходов не окрашивается автоматически как «хорошо» или «плохо».

**«Динамика во времени» — когда изменилась сумма?** Здесь нужны столбцы по интервалам, а не категории и не линия, которая визуально интерполирует потоки между неделями. Каждый столбец — сумма за интервал. При большой выборке отображается до 10 интервалов за раз, с кнопками перехода; шкала при перелистывании не меняется. Подсказка показывает полный интервал, сумму, число операций и изменение к предыдущему интервалу. В таблице даты сортируются по хронологическому порядку результата, а не по тексту подписи. Если граница A обрезает календарную неделю или месяц, об этом есть предупреждение: такой интервал нельзя интерпретировать как полный.

**«Прогноз» — как оценка соотносится с уже внесёнными суммами?** Два графика с независимыми шкалами заменяются **одной панелью с общей шкалой**. До четырёх последних интервалов истории показываются сплошными столбцами; оценка — контурными. У точек есть полные подписи в деталях и в таблице. На графике история и оценка — отдельные группы, без соединяющей линии и без утверждения, что между группами нет календарного разрыва. В таблице остаётся вся история и весь прогноз. Если оценку построить нельзя, видна фактическая часть и причина, а не пустая вкладка. Формула из `finance_core` не меняется. Подпись `веса 1..{base_weight_sum}` исправляется: это **сумма весов**, а не последний вес.

### Шаг 4. Реализовать средствами GPUI и сохранить единый источник данных

Графики ниже построены из нативных элементов GPUI через существующий `gpui_kit`: полосы, шкала, кнопки, подсказки и область деталей. Новый фреймворк, WebView и внешняя библиотека графиков не нужны. Точное значение доступно не только при наведении: его можно открыть кнопкой детали или прочитать в `DataTable`. У таблиц сохраняются изменение ширины колонок и ограниченная высота, необходимая для виртуализации.

Агрегация выполняется в фоне **только для выбранного режима**. Деньги и проценты остаются в `Decimal`; `f64` используется только для вычисления пропорций на экране. RUB и USD не смешиваются и не конвертируются. Сравнение работает с записями доходов и расходов; переводы, остатки, кредитные лимиты и `is_regular` не подмешиваются в отчёт. **Схема V16 не меняется.**

По предоставленным файлам можно переделать UI и управление запросами. Три вещи требуют проверки в остальном репозитории:

- **Единый снимок A и B.** Ниже сохранён существующий вызов загрузчика отдельно для каждого диапазона. Это не гарантия одного снимка SQLite при параллельной записи. Если такая гарантия нужна, в `finance_db` следует читать A и B в одной read-only транзакции. Для больших наборов там же стоит проверить план запросов по дате, виду операции, валюте и категории, прежде чем добавлять индексы.
- **Типизированные границы интервалов.** В присланном коде видны только подписи `bucket.label` и `ForecastRow.label`. Замена не пытается восстановить даты разбором этих строк. Чтобы ставить отметку «неполный» на конкретном столбце и показать календарные разрывы на числовой оси времени, нужны даты начала и конца из `finance_core`.
- **Экспорт.** Если у вкладки есть внешний обработчик экспорта, он должен получать **показанный отчёт и его параметры**, а не черновик и не восемь видимых категорий. Исходник обработчика не предоставлен, поэтому его изменения ниже не изображены.

### Приёмка

Проверить первый вход и сброс на пустой и заполненной базе; пустой A или B по отдельности; одинаковые и пересекающиеся диапазоны; сумму B, равную нулю при наличии операций; переход RUB → USD и смену режима без применения; два запроса с обратным порядком завершения; ошибку нового запроса при уже открытом отчёте. Отдельно проверить длинные пути категорий, недельную группировку, прогноз без достаточной базы, светлую и тёмную темы, клавиатуру и размер окна **1280×720**. В Windows release-сборке измерить открытие вкладки и применение фильтров на синтетической базе до **100 000 операций**. Цель — **до 1 секунды** в согласованном окружении; сам код ниже не подтверждает достижение этой цели.

## 2. Изменённые файлы

Ниже — полное содержимое двух заменяемых файлов и одного нового. `comparison_chart.rs` положите рядом с `comparison.rs`: он подключён из него через `#[path]`, менять родительский `mod.rs` не нужно. `v-16.md`, миграции и `Cargo.toml` остаются без изменений. Я не применял замену к репозиторию и не запускал сборку; методы GPUI и `gpui_kit` нужно сверить с версиями в вашем `Cargo.lock`.

### `comparison_filters.rs` — заменить

```rust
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
```

### `comparison_chart.rs` — новый файл

```rust
//! Нативные графики GPUI. Decimal переводится в геометрию только здесь.

use finance_core::Currency;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::tooltip::Tooltip as ComponentTooltip;
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Sizable as _};
use gpui_kit::*;
use rust_decimal::{prelude::ToPrimitive, Decimal};

use super::{decimal_text, ComparisonPage};

const TOP: usize = 8;
const TIME_PAGE: usize = 10;
const FORECAST_PAGE: usize = 16;
const PLOT_HEIGHT: f32 = 128.0;
const LABEL_WIDTH: f32 = 218.0;
const DELTA_WIDTH: f32 = 136.0;

pub(super) struct Pair {
    pub(super) id: i64,
    pub(super) label: String,
    pub(super) a: Decimal,
    pub(super) b: Decimal,
    pub(super) delta_label: String,
    pub(super) detail: String,
}

pub(super) struct Point {
    pub(super) label: String,
    pub(super) amount: Decimal,
    pub(super) count: Option<usize>,
    pub(super) estimate: bool,
    pub(super) detail: String,
}

pub(super) enum Chart {
    Pairs { items: Vec<Pair>, total: usize, max: Decimal },
    Time { items: Vec<Point>, max: Decimal, per_page: usize, forecast: bool },
    Unavailable,
}

fn fraction(value: Decimal, max: Decimal) -> Option<f32> {
    if value < Decimal::ZERO || value > max {
        return None;
    }
    if max.is_zero() {
        return Some(0.0);
    }
    let ratio = value.to_f64()? / max.to_f64()?;
    ratio.is_finite().then_some(ratio as f32)
}

fn short(text: &str, limit: usize) -> String {
    let mut chars = text.chars();
    let mut result: String = chars.by_ref().take(limit).collect();
    if chars.next().is_some() {
        result.push('…');
    }
    result
}

fn axis_value(value: Decimal) -> String {
    for (scale, unit) in [(1_000_000_000, "млрд"), (1_000_000, "млн"), (1_000, "тыс.")] {
        let scale = Decimal::from(scale);
        if value >= scale {
            return format!("{} {unit}", (value / scale).round_dp(2).normalize());
        }
    }
    decimal_text(value)
}

fn choose(
    index: usize,
    label: String,
    detail: String,
    selected: Option<usize>,
    cx: &mut Context<ComparisonPage>,
) -> Button {
    let button = Button::new(format!("comparison-chart-select-{index}"))
        .small()
        .compact()
        .label(label)
        .tooltip(detail)
        .on_click(cx.listener(move |page, _, _, cx| {
            page.chart_selected = Some(index);
            cx.notify();
        }));
    if selected == Some(index) {
        button.primary()
    } else {
        button
    }
}

fn details(detail: Option<&str>) -> Div {
    div().w_full().p_2().text_size(px(12.0)).child(
        detail
            .unwrap_or("Выберите категорию или интервал, чтобы открыть точные значения.")
            .to_owned(),
    )
}

fn band(name: &'static str, ratio: f32, color: Hsla, track: Hsla) -> Div {
    let mut bar = div().w_full().h(px(9.0)).bg(track);
    if ratio > 0.0 {
        bar = bar.child(div().h_full().w(relative(ratio)).bg(color));
    }
    div()
        .flex()
        .items_center()
        .gap_1()
        .child(div().w(px(16.0)).flex_shrink_0().text_size(px(11.0)).child(name))
        .child(div().flex_1().min_w_0().child(bar))
}

impl Chart {
    pub(super) fn pairs(mut items: Vec<Pair>) -> Self {
        if items.iter().any(|item| item.a < Decimal::ZERO || item.b < Decimal::ZERO) {
            return Self::Unavailable;
        }
        let total = items.len();
        items.sort_by(|a, b| {
            b.a.max(b.b)
                .cmp(&a.a.max(a.b))
                .then_with(|| a.id.cmp(&b.id))
        });
        let max = items.first().map_or(Decimal::ZERO, |item| item.a.max(item.b));
        items.truncate(TOP);
        Self::Pairs { items, total, max }
    }

    pub(super) fn time(items: Vec<Point>, forecast: bool) -> Self {
        if items.iter().any(|item| item.amount < Decimal::ZERO) {
            return Self::Unavailable;
        }
        let max = items.iter().map(|item| item.amount).max().unwrap_or(Decimal::ZERO);
        let per_page = if forecast { FORECAST_PAGE } else { TIME_PAGE };
        Self::Time { items, max, per_page, forecast }
    }

    pub(super) fn render(
        &self,
        currency: Currency,
        page: usize,
        selected: Option<usize>,
        cx: &mut Context<ComparisonPage>,
    ) -> Div {
        let theme = cx.theme();
        let primary = if theme.is_dark() { theme.info } else { theme.chart_3 };
        let secondary = theme.warning;
        let track = theme.muted;
        let grid_color = theme.border;
        let mut root = div().w_full().flex().flex_col().gap_2()
            .p_2().border_1().border_color(grid_color);

        match self {
            Self::Unavailable => {
                root.child("Не удалось построить шкалу для этих сумм. Значения доступны в таблице.")
            }
            Self::Pairs { items, total, max } => {
                root = root.child(div().font_weight(FontWeight::BOLD).child(format!(
                    "Сравнение по категориям · показано {} из {total} · {}",
                    items.len(), currency.code()
                )));
                root = root.child(div().text_size(px(12.0)).child(
                    "A — верхняя полоса, B — нижняя. Порядок — по большей из двух сумм.",
                ));

                let scale = if max.is_zero() {
                    div().child("Все показанные суммы равны нулю.")
                } else {
                    div().flex().justify_between()
                        .child("0")
                        .child(axis_value(*max))
                };
                root = root.child(
                    div().flex().gap_2().text_size(px(11.0))
                        .child(div().w(px(LABEL_WIDTH)).flex_shrink_0())
                        .child(div().flex_1().min_w_0().pl(px(20.0)).child(scale))
                        .child(div().w(px(DELTA_WIDTH)).flex_shrink_0().child("Δ A − B")),
                );

                for (index, item) in items.iter().enumerate() {
                    let (Some(a), Some(b)) = (fraction(item.a, *max), fraction(item.b, *max)) else {
                        return root.child("Часть графика недоступна. См. точные суммы в таблице.");
                    };
                    let tooltip = item.detail.clone();
                    root = root.child(
                        div().flex().items_center().gap_2()
                            .child(
                                div().w(px(LABEL_WIDTH)).flex_shrink_0().overflow_hidden()
                                    .child(choose(
                                        index, short(&item.label, 24), item.detail.clone(), selected, cx,
                                    )),
                            )
                            .child(
                                div().id(format!("comparison-pair-{index}"))
                                    .flex_1().min_w_0().flex().flex_col().gap_1()
                                    .tooltip(move |window, cx| {
                                        ComponentTooltip::new(tooltip.clone()).build(window, cx)
                                    })
                                    .child(band("A", a, primary, track))
                                    .child(band("B", b, secondary, track)),
                            )
                            .child(
                                div().w(px(DELTA_WIDTH)).flex_shrink_0().overflow_hidden()
                                    .text_size(px(12.0)).child(item.delta_label.clone()),
                            ),
                    );
                }
                root.child(details(
                    selected.and_then(|ix| items.get(ix)).map(|item| item.detail.as_str()),
                ))
            }
            Self::Time { items, max, per_page, forecast } => {
                if items.is_empty() {
                    return root.child("Нет интервалов для графика.");
                }
                let page_count = (items.len() - 1) / per_page + 1;
                let page = page.min(page_count - 1);
                let start = page * per_page;
                let end = (start + per_page).min(items.len());
                let visible = &items[start..end];

                root = root.child(div().font_weight(FontWeight::BOLD).child(format!(
                    "{} · {}",
                    if *forecast { "История и оценка" } else { "Сумма по интервалам" },
                    currency.code()
                )));
                root = root.child(div().text_size(px(12.0)).child(if *forecast {
                    "Сплошные столбцы — внесённые суммы; контурные — оценка. \
                     Календарный разрыв между группами не масштабируется."
                } else {
                    "Один столбец — один интервал. Шкала одинакова на всех страницах."
                }));
                root = root.child(div().text_size(px(12.0)).child(format!(
                    "Интервалы {}–{} из {}: {} → {}",
                    start + 1, end, items.len(), items[start].label, items[end - 1].label
                )));

                let ticks = if max.is_zero() {
                    vec!["0".to_owned()]
                } else {
                    vec![axis_value(*max), axis_value(*max / Decimal::from(2)), "0".to_owned()]
                };
                let tick_count = ticks.len();
                let mut axis = div().w(px(100.0)).flex_shrink_0().h(px(PLOT_HEIGHT))
                    .flex().flex_col().items_end().text_size(px(11.0));
                let mut grid = div().absolute().top_0().left_0().right_0()
                    .h(px(PLOT_HEIGHT)).flex().flex_col();
                if tick_count == 1 {
                    axis = axis.justify_end();
                    grid = grid.justify_end();
                } else {
                    axis = axis.justify_between();
                    grid = grid.justify_between();
                }
                axis = axis.children(ticks.into_iter().map(|tick| div().child(tick)));
                grid = grid.children(
                    (0..tick_count).map(|_| div().w_full().h(px(1.0)).bg(grid_color)),
                );

                let mut columns = div().w_full().flex().gap_1();
                for (offset, item) in visible.iter().enumerate() {
                    let index = start + offset;
                    let Some(height) = fraction(item.amount, *max) else {
                        return root.child("Часть графика недоступна. См. точные суммы в таблице.");
                    };
                    let color = if item.estimate { secondary } else { primary };
                    let tooltip = item.detail.clone();
                    let mut plot = div().id(format!("comparison-point-{index}"))
                        .h(px(PLOT_HEIGHT)).w_full().flex().items_end().justify_center()
                        .tooltip(move |window, cx| {
                            ComponentTooltip::new(tooltip.clone()).build(window, cx)
                        });
                    if height > 0.0 {
                        let bar = div().w(relative(0.62)).h(px(PLOT_HEIGHT * height));
                        plot = plot.child(if item.estimate {
                            bar.border_1().border_color(color)
                        } else {
                            bar.bg(color)
                        });
                    } else if item.count != Some(0) && item.amount.is_zero() {
                        // Маркер на нулевой линии, а не столбец ненулевой суммы.
                        plot = plot.child(div().w(px(8.0)).h(px(2.0)).bg(color));
                    }
                    columns = columns.child(
                        div().flex_1().min_w_0().flex().flex_col().items_center()
                            .child(plot)
                            .child(
                                div().max_w_full().overflow_hidden().child(choose(
                                    index,
                                    short(&item.label, if *forecast { 7 } else { 10 }),
                                    item.detail.clone(),
                                    selected,
                                    cx,
                                )),
                            ),
                    );
                }

                root = root.child(
                    div().flex().items_start().gap_2()
                        .child(axis)
                        .child(div().relative().flex_1().min_w_0().child(grid).child(columns)),
                );
                if page_count > 1 {
                    root = root.child(
                        div().flex().items_center().gap_2()
                            .child(
                                Button::new("comparison-chart-earlier").small().label("Раньше")
                                    .disabled(page == 0)
                                    .on_click(cx.listener(move |view, _, _, cx| {
                                        view.chart_page = page.saturating_sub(1);
                                        view.chart_selected = None;
                                        cx.notify();
                                    })),
                            )
                            .child(format!("{} / {page_count}", page + 1))
                            .child(
                                Button::new("comparison-chart-later").small().label("Позже")
                                    .disabled(page + 1 >= page_count)
                                    .on_click(cx.listener(move |view, _, _, cx| {
                                        view.chart_page = (page + 1).min(page_count - 1);
                                        view.chart_selected = None;
                                        cx.notify();
                                    })),
                            ),
                    );
                }
                root.child(details(
                    selected.filter(|ix| (start..end).contains(ix))
                        .and_then(|ix| items.get(ix))
                        .map(|item| item.detail.as_str()),
                ))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn comparison_chart_zero_and_out_of_range_are_distinct() {
        assert_eq!(fraction(Decimal::ZERO, Decimal::ZERO), Some(0.0));
        assert_eq!(fraction(Decimal::ONE, Decimal::ZERO), None);
        assert_eq!(fraction(Decimal::ONE, Decimal::from(2)), Some(0.5));
        assert_eq!(fraction(-Decimal::ONE, Decimal::from(2)), None);
    }
}
```

### `comparison.rs` — заменить

```rust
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
    "Выбрать шаблон", "Текущая неделя", "Текущий месяц", "Текущий квартал", "Текущий год",
];
const PRESETS: [Option<DatePeriod>; 5] = [
    None, Some(DatePeriod::Week), Some(DatePeriod::Month),
    Some(DatePeriod::Quarter), Some(DatePeriod::Year),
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
        let id = self.id.map_or_else(|| "all".to_owned(), |id| id.to_string());
        div().id(format!("comparison-category-{id}")).w_full()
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
            headers: &["Категория", "Период A", "Период B", "Δ A − B", "Δ % к B", "Доля A", "Доля B"],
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
        && widths.iter().zip(spec.minimums).all(|(width, minimum)| {
            width.is_finite() && (*minimum..=600.0).contains(width)
        })
}

fn load_widths(database: &Database, kind: TableKind) -> Vec<f32> {
    let spec = table_spec(kind);
    if let Ok(Some(value)) = finance_db::get_app_setting(database, spec.key) {
        let parsed = value.split(',').map(|part| part.trim().parse::<f32>())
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
        Self { id, cells, values, total: false }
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
        let cmp = if direction == ColumnSort::Descending { cmp.reverse() } else { cmp };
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
        let direction = self.sort.filter(|(column, _)| *column == ix)
            .map_or(ColumnSort::Default, |(_, direction)| direction);
        Column::new(spec.headers[ix], spec.headers[ix])
            .width(px(self.widths[ix]))
            .min_width(px(spec.minimums[ix]))
            .resizable(true)
            .movable(false)
            .sort(direction)
    }

    fn perform_sort(
        &mut self, column: usize, sort: ColumnSort, _: &mut Window,
        _: &mut Context<TableState<Self>>,
    ) {
        self.sort = (sort != ColumnSort::Default).then_some((column, sort));
        sort_rows(&mut self.rows, self.sort);
    }

    fn render_tr(
        &mut self, row: usize, _: &mut Window, _: &mut Context<TableState<Self>>,
    ) -> Stateful<Div> {
        if let Some(row) = self.rows.get(row) {
            let element = div().id(format!("comparison-row-{}", row.id));
            if row.total { element.font_weight(FontWeight::BOLD) } else { element }
        } else {
            div().id(format!("comparison-filler-{row}"))
        }
    }

    fn render_td(
        &mut self, row: usize, col: usize, _: &mut Window, _: &mut Context<TableState<Self>>,
    ) -> impl IntoElement {
        let Some(row) = self.rows.get(row) else { return div().into_any_element() };
        let Some(value) = row.cells.get(col).cloned() else { return div().into_any_element() };

        if col == 0 || (matches!(self.kind, TableKind::Forecast) && (col == 1 || col == 3)) {
            selectable_table_cell("comparison", &row.id, col, value).into_any_element()
        } else {
            selectable_right_aligned_table_cell("comparison", &row.id, col, value)
                .into_any_element()
        }
    }

    fn cell_label(&self, row: usize, col: usize, _: &App) -> Option<SharedString> {
        self.rows.get(row)?.cells.get(col).map(|value| value.clone().into())
    }

    fn render_empty(&mut self, _: &mut Window, _: &mut Context<TableState<Self>>) -> impl IntoElement {
        div().size_full().flex().items_center().justify_center()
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
            let sign = if signed && value > Decimal::ZERO { "+" } else { "" };
            format!("{sign}{} %", value.round_dp(2).normalize())
        },
    )
}

fn denominator(value: Decimal, count: usize, percent: Option<Decimal>) -> Option<Decimal> {
    if count == 0 || value.is_zero() { None } else { percent }
}

fn amount_cell(value: Decimal, count: usize) -> String {
    if count == 0 { "—".to_owned() } else { decimal_text(value) }
}

fn counted(value: Decimal, count: usize, currency: Currency) -> String {
    if count == 0 {
        "нет операций".to_owned()
    } else {
        format!("{} · операций: {count}", money(value, currency))
    }
}

fn period_label(period: Period) -> String {
    format!("{} – {}", period.from.format(DATE_FORMAT), period.to.format(DATE_FORMAT))
}

fn selected_date(state: &DatePickerState) -> Option<NaiveDate> {
    match state.date() {
        Date::Single(date) => date,
        Date::Range(_, _) => None,
    }
}

fn index(choice: &Choice, cx: &App) -> usize {
    choice.read(cx).selected_index(cx).map_or(0, |selection| selection.row)
}

fn select_row(choice: &Choice, row: usize, window: &mut Window, cx: &mut App) {
    choice.update(cx, |state, cx| {
        state.set_selected_index(Some(IndexPath::default().row(row)), window, cx);
    });
}

fn write_period(
    first: &Entity<DatePickerState>, last: &Entity<DatePickerState>,
    period: Period, window: &mut Window, cx: &mut App,
) {
    first.update(cx, |state, cx| state.set_date(Date::Single(Some(period.from)), window, cx));
    last.update(cx, |state, cx| state.set_date(Date::Single(Some(period.to)), window, cx));
}

// Только чтение. A и B пока используют две операции существующего загрузчика,
// а не одну SQLite-транзакцию: новый контракт finance_db здесь не предполагается.
fn build_result(
    path: &Path, query: ParsedComparisonFilters, today: NaiveDate,
) -> Result<ComparisonResult, String> {
    let (income_id, expense_id) = match query.kind {
        TransactionKind::Income => (query.category_id, None),
        TransactionKind::Expense => (None, query.category_id),
    };
    let load = |period: Period, message: &'static str| {
        finance_db::load_dated_analysis_transactions_by_category(
            path, Some(period.from), Some(period.to), income_id, expense_id,
        ).map_err(|_| message.to_owned())
    };
    let a = load(query.a, "Не удалось прочитать операции основного периода.")?;
    let count = || a.iter().filter(|entry| {
        entry.transaction.kind == query.kind && entry.transaction.currency == query.currency
    }).count();
    let calculate_buckets = |granularity| {
        let buckets = bucket_transactions(
            &a, query.kind, query.currency, query.a.from, query.a.to, granularity,
        ).map_err(|_| "Не удалось посчитать суммы по интервалам.".to_owned())?;
        dynamics_rows(&buckets).map_err(|_| "Не удалось рассчитать изменения по интервалам.".to_owned())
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
            let rows = if operations == 0 { Vec::new() } else { calculate_buckets(granularity)? };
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
                &a, query.kind, query.currency, query.a.from, query.a.to, horizon, today,
            ).map_err(|error| error.to_string());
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
        let path = database.path().filter(|path| !path.is_empty()).map(PathBuf::from);
        let make_choice = |items: Vec<SharedString>, window: &mut Window, cx: &mut Context<Self>| {
            cx.new(|cx| SelectState::new(items, Some(IndexPath::default().row(0)), window, cx))
        };
        let kind = make_choice(
            vec![TransactionKind::Income.title().into(), TransactionKind::Expense.title().into()],
            window, cx,
        );
        let mode = make_choice(MODE_LABELS.into_iter().map(SharedString::from).collect(), window, cx);
        let preset = make_choice(PRESET_LABELS.into_iter().map(SharedString::from).collect(), window, cx);
        let currency = make_choice(Currency::ALL.iter().map(|item| item.code().into()).collect(), window, cx);
        let granularity = make_choice(
            ComparisonGranularity::ALL.iter().map(|item| item.title().into()).collect(), window, cx,
        );
        let horizon = make_choice(HORIZON_LABELS.into_iter().map(SharedString::from).collect(), window, cx);
        let dates = std::array::from_fn(|_| {
            cx.new(|cx| DatePickerState::new(window, cx).date_format(DATE_FORMAT))
        });
        let category = cx.new(|cx| {
            SelectState::new(
                vec![CategoryItem { id: None, label: ALL_CATEGORIES.to_owned() }],
                Some(IndexPath::default().row(0)), window, cx,
            )
        });
        let make_table = |kind, window: &mut Window, cx: &mut Context<Self>| {
            let widths = load_widths(&database, kind);
            cx.new(|cx| {
                TableState::new(
                    ComparisonTable {
                        kind, widths, rows: Vec::new(), sort: Some((0, ColumnSort::Ascending)),
                    },
                    window, cx,
                ).col_movable(false)
            })
        };
        let period_table = make_table(TableKind::Periods, window, cx);
        let dynamics_table = make_table(TableKind::Dynamics, window, cx);
        let forecast_table = make_table(TableKind::Forecast, window, cx);
        let mut subscriptions = Vec::new();

        for picker in &dates {
            subscriptions.push(cx.subscribe_in(
                picker, window, |_, _, _: &DatePickerEvent, _, cx| cx.notify(),
            ));
        }
        for select in [&mode, &currency, &granularity, &horizon] {
            subscriptions.push(cx.subscribe_in(
                select, window, |_, _, _: &SelectEvent<Vec<SharedString>>, _, cx| cx.notify(),
            ));
        }
        subscriptions.push(cx.subscribe_in(
            &kind, window,
            |page: &mut Self, _, event: &SelectEvent<Vec<SharedString>>, window, cx| {
                let SelectEvent::Confirm(Some(label)) = event else { return };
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
            &category, window,
            |page: &mut Self, _, event: &SelectEvent<Vec<CategoryItem>>, _, cx| {
                let SelectEvent::Confirm(value) = event;
                page.category_id = (*value).flatten();
                cx.notify();
            },
        ));
        subscriptions.push(cx.subscribe_in(
            &preset, window,
            |page: &mut Self, _, event: &SelectEvent<Vec<SharedString>>, window, cx| {
                let SelectEvent::Confirm(Some(label)) = event else { return };
                let Some(position) = PRESET_LABELS.iter().position(|text| *text == label.as_ref())
                    else { return };
                let Some(preset) = PRESETS[position] else { return };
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
                table, window, move |page: &mut Self, _, event: &TableEvent, _, cx| {
                    if let TableEvent::ColumnWidthsChanged(widths) = event {
                        page.save_widths(kind, widths, cx);
                    }
                },
            ));
        }

        let mut page = Self {
            database, path, kind, kind_value: TransactionKind::Income, mode, preset, currency,
            granularity, horizon, dates, category, category_id: None,
            category_labels: Rc::new(HashMap::new()), tracker: RequestTracker::default(),
            period_table, dynamics_table, forecast_table, chart: None, chart_page: 0,
            chart_selected: None, notice: None, _subscriptions: subscriptions,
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
        &mut self, tree: Vec<(i64, String)>, window: &mut Window, cx: &mut Context<Self>,
    ) {
        let mut items = vec![CategoryItem { id: None, label: ALL_CATEGORIES.to_owned() }];
        items.extend(tree.iter().map(|(id, label)| CategoryItem {
            id: Some(*id), label: label.clone(),
        }));
        let row = items.iter().position(|item| item.id == self.category_id).unwrap_or(0);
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
            Ok(categories) => self.install_categories(category_tree_labels(&categories), window, cx),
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
            currency: Currency::ALL.get(index(&self.currency, cx)).copied().unwrap_or(Currency::Rub),
            granularity: ComparisonGranularity::ALL.get(index(&self.granularity, cx))
                .copied().unwrap_or(ComparisonGranularity::Month),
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
        let shifted = raw.from.zip(raw.to).and_then(|(from, to)| Period::new(from, to))
            .and_then(|a| if by_year { year_back(a) } else { previous_period(a) });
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
        let rub = Currency::ALL.iter().position(|item| *item == Currency::Rub).unwrap_or(0);
        select_row(&self.currency, rub, window, cx);
        let month = ComparisonGranularity::ALL.iter()
            .position(|item| *item == ComparisonGranularity::Month).unwrap_or(0);
        select_row(&self.granularity, month, window, cx);
        select_row(&self.horizon, 1, window, cx);
        self.install_categories(Vec::new(), window, cx);
        self.reload_categories(window, cx);
        if self.fill_months(1, window, cx) {
            self.apply(window, cx);
        }
    }

    fn can_apply(&self, query: ParsedComparisonFilters) -> bool {
        let same = self.tracker.requested.as_ref().is_some_and(|request| request.filters == query);
        !same || (!self.tracker.loading && self.tracker.error.is_some())
    }

    fn apply(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Ok(filters) = parse_filters(&self.draft(cx)) else { return };
        if self.can_apply(filters) {
            self.start(
                Request { filters, category_labels: Rc::clone(&self.category_labels) },
                window, cx,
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
            self.tracker.accept(generation, Err("Не определён путь к локальной базе.".to_owned()));
            cx.notify();
            return;
        };

        let today = Local::now().date_naive();
        let window_handle = window.window_handle();
        let task = cx.background_executor().spawn(async move { build_result(&path, query, today) });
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
        }).detach();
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
        let value = widths.iter().map(|width| width.round().to_string())
            .collect::<Vec<_>>().join(",");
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
        let Some((request, report)) = self.tracker.shown.as_ref() else { return };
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
        &self, title: &'static str, start: usize, error: Option<FilterIssue>, cx: &mut Context<Self>,
    ) -> Div {
        let mut fields = div().flex().gap_2();
        for (offset, label) in ["С", "По"].into_iter().enumerate() {
            let ix = start + offset;
            fields = fields.child(
                div().w(px(146.0)).flex().flex_col().gap_1()
                    .child(
                        div().flex().items_center().justify_between()
                            .child(div().text_size(px(12.0)).child(label))
                            .child(
                                Button::new(format!("comparison-clear-date-{ix}"))
                                    .small().compact().label("×").tooltip("Очистить дату")
                                    .on_click(cx.listener(move |page, _, window, cx| {
                                        page.dates[ix].update(cx, |state, cx| {
                                            state.set_date(Date::Single(None), window, cx)
                                        });
                                        cx.notify();
                                    })),
                            ),
                    )
                    .child(DatePicker::new(&self.dates[ix]).small().placeholder("Выбрать дату")),
            );
        }
        let mut group = div().flex().flex_col().gap_1().child(title).child(fields);
        if let Some(error) = error {
            group = group.child(
                div().w(px(300.0)).text_size(px(12.0))
                    .text_color(cx.theme().danger).child(error.message()),
            );
        }
        group
    }

    fn render_filters(&self, cx: &mut Context<Self>) -> Div {
        let draft = self.draft(cx);
        let parsed = parse_filters(&draft);
        let issue = parsed.err();
        let a_valid = draft.from.zip(draft.to).and_then(|(from, to)| Period::new(from, to)).is_some();
        let periods = draft.mode == ComparisonMode::Periods;
        let mut general = div().flex().flex_wrap().items_start().gap_2()
            .child(field("Вид операций", 128.0, Select::new(&self.kind).small()))
            .child(field("Режим", 180.0, Select::new(&self.mode).small()))
            .child(field("Валюта", 94.0, Select::new(&self.currency).small()))
            .child(field("Категория", 236.0, Select::new(&self.category).small()));
        match draft.mode {
            ComparisonMode::Periods => {}
            ComparisonMode::Dynamics => {
                general = general.child(field(
                    "Группировка", 136.0, Select::new(&self.granularity).small(),
                ));
            }
            ComparisonMode::Forecast => {
                general = general.child(field("Горизонт", 136.0, Select::new(&self.horizon).small()));
            }
        }

        let mut dates = div().flex().flex_wrap().items_start().gap_3()
            .child(self.date_group(
                if periods { "Период A" } else { "Период отчёта" }, 0,
                issue.filter(|issue| matches!(issue, FilterIssue::MissingA | FilterIssue::ReversedA)),
                cx,
            ));
        if periods {
            dates = dates.child(self.date_group(
                "Период B", 2,
                issue.filter(|issue| matches!(
                    issue, FilterIssue::MissingB | FilterIssue::ReversedB | FilterIssue::Identical
                )), cx,
            ));
        }
        dates = dates.child(field("Шаблон основного периода", 188.0, Select::new(&self.preset).small()));

        let mut quick = div().flex().flex_wrap().gap_2()
            .child(
                Button::new("comparison-full-month").small().label("Последний полный месяц")
                    .on_click(cx.listener(|page, _, window, cx| { page.fill_months(1, window, cx); })),
            )
            .child(
                Button::new("comparison-full-year").small().label("12 полных месяцев")
                    .on_click(cx.listener(|page, _, window, cx| { page.fill_months(12, window, cx); })),
            );
        if periods {
            quick = quick
                .child(
                    Button::new("comparison-previous").small().label("Предыдущие N дней")
                        .tooltip("Заполнить B диапазоном той же длины непосредственно перед A")
                        .disabled(!a_valid)
                        .on_click(cx.listener(|page, _, window, cx| page.shift_b(false, window, cx))),
                )
                .child(
                    Button::new("comparison-year-back").small().label("Год назад")
                        .disabled(!a_valid)
                        .on_click(cx.listener(|page, _, window, cx| page.shift_b(true, window, cx))),
                );
        }

        let dirty = self.tracker.requested.as_ref()
            .is_some_and(|request| parsed.ok() != Some(request.filters));
        let mut filters = div().flex().flex_col().gap_2().child(general).child(dates).child(quick);
        if issue == Some(FilterIssue::InvalidHorizon) {
            filters = filters.child(FilterIssue::InvalidHorizon.message());
        }
        if dirty {
            filters = filters.child(div().text_size(px(12.0)).child(
                "Настройки изменены. Отчёт обновится после нажатия «Применить».",
            ));
        }
        filters.child(
            div().flex().justify_end().gap_2()
                .child(
                    Button::new("comparison-reset").small().label("Сбросить фильтры")
                        .on_click(cx.listener(|page, _, window, cx| page.reset_filters(window, cx))),
                )
                .child(
                    Button::new("comparison-apply").small().primary().label("Применить")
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
        div().id(id).h(px(TABLE_HEIGHT)).min_h(px(TABLE_HEIGHT)).flex_shrink_0()
            .w_full().overflow_x_scrollbar()
            .child(DataTable::new(self.table(kind)).stripe(true).bordered(true))
    }

    fn render_report(
        &self, request: &Request, report: &ComparisonResult, cx: &mut Context<Self>,
    ) -> Div {
        let query = request.filters;
        let c = query.currency;
        let category = query.category_id.map_or_else(
            || ALL_CATEGORIES.to_owned(),
            |id| request.category_labels.get(&id).cloned()
                .unwrap_or_else(|| format!("Категория №{id}")),
        );
        let mut panel = div().flex().flex_col().gap_2().w_full()
            .child(div().font_weight(FontWeight::BOLD).child(format!(
                "{} · {} · {category}", query.kind.title(), c.code()
            )))
            .child(div().text_size(px(12.0)).child(format!("A: {}", period_label(query.a))));

        if let Scope::Periods { b } = query.scope {
            panel = panel.child(div().text_size(px(12.0)).child(format!("B: {}", period_label(b))));
            if query.a.overlaps(b) {
                panel = panel.child("Периоды пересекаются: операции на общих датах входят в A и B.");
            }
            if query.a.days() != b.days() {
                panel = panel.child(format!(
                    "Разная длительность: A — {} дн., B — {} дн. Сравниваются суммы за периоды.",
                    query.a.days(), b.days(),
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
                panel = panel.child(
                    div().flex().flex_wrap().gap_2()
                        .child(metric("Период A", counted(total.amount_a, total.count_a, c)))
                        .child(metric("Период B", counted(total.amount_b, total.count_b, c)))
                        .child(metric("Разница A − B", signed_money(total.delta, c))),
                ).child(b_desc);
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
            .child(div().font_weight(FontWeight::BOLD)
                .child(format!("Полная таблица · {}", c.code())))
            .child(div().text_size(px(12.0)).child(
                "«—» означает отсутствие операций или неприменимый показатель, а не нулевую сумму.",
            ))
            .child(self.table_frame(table_kind))
    }
}

fn field(label: &'static str, width: f32, control: impl IntoElement) -> Div {
    div().w(px(width)).flex().flex_col().gap_1()
        .child(div().text_size(px(12.0)).child(label))
        .child(control)
}

fn metric(title: &'static str, value: String) -> Div {
    div().flex_1().min_w(px(190.0)).flex().flex_col().gap_1().p_2()
        .child(div().text_size(px(12.0)).child(title))
        .child(div().font_weight(FontWeight::BOLD).child(value))
}

fn empty_report() -> Div {
    div().flex().flex_col().gap_1().p_2()
        .child(div().font_weight(FontWeight::BOLD).child("По выбранным условиям операций нет."))
        .child(
            "Можно выбрать «12 полных месяцев», другую валюту или все категории. \
             Затем нажмите «Применить».",
        )
}

fn boundary_note(period: Period, granularity: ComparisonGranularity) -> Option<&'static str> {
    let next = period.to.succ_opt();
    if granularity == ComparisonGranularity::Week
        && (period.from.weekday() != Weekday::Mon || next.is_some_and(|d| d.weekday() != Weekday::Mon))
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
    report: &PeriodComparisonReport, currency: Currency, labels: &HashMap<i64, String>,
) -> (Vec<TableRow>, Chart) {
    let mut rows = Vec::with_capacity(report.rows.len() + 1);
    let mut pairs = Vec::with_capacity(report.rows.len());
    let t = &report.total;
    for row in &report.rows {
        let label = labels.get(&row.category_id).cloned().unwrap_or_else(|| row.category_name.clone());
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
                percentage(share_a, false), percentage(share_b, false),
            ),
        });
        rows.push(TableRow::new(
            format!("category-{}-{}", currency.code(), row.category_id),
            vec![
                label.clone(), amount_cell(row.amount_a, row.count_a),
                amount_cell(row.amount_b, row.count_b), delta_label, percentage(percent, true),
                percentage(share_a, false), percentage(share_b, false),
            ],
            vec![
                SortValue::Text(label), SortValue::Amount(row.amount_a),
                SortValue::Amount(row.amount_b), SortValue::Amount(row.delta),
                SortValue::OptionalAmount(percent), SortValue::OptionalAmount(share_a),
                SortValue::OptionalAmount(share_b),
            ],
        ));
    }
    let total_percent = denominator(t.amount_b, t.count_b, t.delta_percent);
    let mut total = TableRow::new(
        format!("total-{}", currency.code()),
        vec![
            "Итого".to_owned(), amount_cell(t.amount_a, t.count_a), amount_cell(t.amount_b, t.count_b),
            signed_money(t.delta, currency), percentage(total_percent, true), String::new(), String::new(),
        ],
        vec![
            SortValue::Text("Итого".to_owned()), SortValue::Amount(t.amount_a),
            SortValue::Amount(t.amount_b), SortValue::Amount(t.delta),
            SortValue::OptionalAmount(total_percent),
            SortValue::OptionalAmount(None), SortValue::OptionalAmount(None),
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
            denominator(p.bucket.amount, p.bucket.transaction_count, row.delta_percent)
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
                bucket.label, counted(bucket.amount, bucket.transaction_count, currency)
            ),
        });
        table.push(TableRow::new(
            format!("interval-{ix}"),
            vec![
                bucket.label.clone(), bucket.transaction_count.to_string(),
                amount_cell(bucket.amount, bucket.transaction_count), delta, percentage(percent, true),
            ],
            vec![
                SortValue::Index(ix), SortValue::Count(bucket.transaction_count),
                SortValue::Amount(bucket.amount), SortValue::OptionalAmount(row.delta),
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
    history: &[DynamicsRow], estimates: &[ForecastRow], currency: Currency,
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
                    "{} · внесённые операции: {}", bucket.label,
                    counted(bucket.amount, bucket.transaction_count, currency)
                ),
            });
        }
        table.push(forecast_table_row(
            ix, &bucket.label, false,
            (bucket.transaction_count > 0).then_some(bucket.amount), base,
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
                "{} · оценка: {} · {base}", row.label, money(row.estimate, currency)
            ),
        });
        table.push(forecast_table_row(
            history.len() + ix, &row.label, true, Some(row.estimate), base,
        ));
    }
    (table, Chart::time(points, true))
}

fn forecast_table_row(
    index: usize, label: &str, estimate: bool, value: Option<Decimal>, base: String,
) -> TableRow {
    let kind = if estimate { "Оценка" } else { "Факт" };
    TableRow::new(
        format!("forecast-{index}"),
        vec![
            label.to_owned(), kind.to_owned(),
            value.map_or_else(|| "—".to_owned(), decimal_text), base.clone(),
        ],
        vec![
            SortValue::Index(index), SortValue::Text(kind.to_owned()),
            SortValue::OptionalAmount(value), SortValue::Text(base),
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
            body = body.child(selectable_message("comparison-notice", notice.clone(), danger));
        }
        if self.tracker.loading {
            body = body.child(if self.tracker.shown.is_some() {
                "Обновляем отчёт… Ниже последний успешно рассчитанный результат."
            } else {
                "Загружаем операции и рассчитываем отчёт…"
            });
        } else if let Some(error) = &self.tracker.error {
            body = body
                .child(selectable_message("comparison-error", error.clone(), danger))
                .child(
                    Button::new("comparison-retry").small().label("Повторить запрос")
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
        div().size_full().min_h_0().flex().flex_col().gap_2()
            .child(filters)
            .child(
                div().id("comparison-body-scroll").flex_1().min_h_0()
                    .overflow_y_scrollbar().child(body),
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
    use super::*;

    #[test]
    fn comparison_distinguishes_missing_operation_and_zero_amount() {
        assert_eq!(amount_cell(Decimal::ZERO, 0), "—");
        assert_eq!(amount_cell(Decimal::ZERO, 1), "0.00");
        assert_eq!(denominator(Decimal::ZERO, 1, Some(Decimal::ONE)), None);
    }

    #[test]
    fn comparison_sorts_numeric_values_and_keeps_total_last() {
        let row = |id: &str, value: i64| TableRow::new(
            id.to_owned(), vec![value.to_string()], vec![SortValue::Amount(Decimal::from(value))],
        );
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
```

После замены отформатируйте файлы через `cargo fmt --all`, затем запустите `cargo check --workspace --all-targets --locked` и тесты `cargo test --workspace --locked comparison`. Миграция и резервная копия **для этих изменений не требуются**: меняется вкладка, а не схема или финансовые записи.