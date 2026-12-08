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
    Pairs {
        items: Vec<Pair>,
        total: usize,
        max: Decimal,
    },
    Time {
        items: Vec<Point>,
        max: Decimal,
        per_page: usize,
        forecast: bool,
    },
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
        .child(
            div()
                .w(px(16.0))
                .flex_shrink_0()
                .text_size(px(11.0))
                .child(name),
        )
        .child(div().flex_1().min_w_0().child(bar))
}

impl Chart {
    pub(super) fn pairs(mut items: Vec<Pair>) -> Self {
        if items
            .iter()
            .any(|item| item.a < Decimal::ZERO || item.b < Decimal::ZERO)
        {
            return Self::Unavailable;
        }
        let total = items.len();
        items.sort_by(|a, b| {
            b.a.max(b.b)
                .cmp(&a.a.max(a.b))
                .then_with(|| a.id.cmp(&b.id))
        });
        let max = items
            .first()
            .map_or(Decimal::ZERO, |item| item.a.max(item.b));
        items.truncate(TOP);
        Self::Pairs { items, total, max }
    }

    pub(super) fn time(items: Vec<Point>, forecast: bool) -> Self {
        if items.iter().any(|item| item.amount < Decimal::ZERO) {
            return Self::Unavailable;
        }
        let max = items
            .iter()
            .map(|item| item.amount)
            .max()
            .unwrap_or(Decimal::ZERO);
        let per_page = if forecast { FORECAST_PAGE } else { TIME_PAGE };
        Self::Time {
            items,
            max,
            per_page,
            forecast,
        }
    }

    pub(super) fn render(
        &self,
        currency: Currency,
        page: usize,
        selected: Option<usize>,
        cx: &mut Context<ComparisonPage>,
    ) -> Div {
        let theme = cx.theme();
        let primary = if theme.is_dark() {
            theme.info
        } else {
            theme.chart_3
        };
        let secondary = theme.warning;
        let track = theme.muted;
        let grid_color = theme.border;
        let mut root = div()
            .w_full()
            .flex()
            .flex_col()
            .gap_2()
            .p_2()
            .border_1()
            .border_color(grid_color);

        match self {
            Self::Unavailable => {
                root.child("Не удалось построить шкалу для этих сумм. Значения доступны в таблице.")
            }
            Self::Pairs { items, total, max } => {
                root = root.child(div().font_weight(FontWeight::BOLD).child(format!(
                    "Сравнение по категориям · показано {} из {total} · {}",
                    items.len(),
                    currency.code()
                )));
                root =
                    root.child(div().text_size(px(12.0)).child(
                        "A — верхняя полоса, B — нижняя. Порядок — по большей из двух сумм.",
                    ));

                let scale = if max.is_zero() {
                    div().child("Все показанные суммы равны нулю.")
                } else {
                    div()
                        .flex()
                        .justify_between()
                        .child("0")
                        .child(axis_value(*max))
                };
                root = root.child(
                    div()
                        .flex()
                        .gap_2()
                        .text_size(px(11.0))
                        .child(div().w(px(LABEL_WIDTH)).flex_shrink_0())
                        .child(div().flex_1().min_w_0().pl(px(20.0)).child(scale))
                        .child(div().w(px(DELTA_WIDTH)).flex_shrink_0().child("Δ A − B")),
                );

                for (index, item) in items.iter().enumerate() {
                    let (Some(a), Some(b)) = (fraction(item.a, *max), fraction(item.b, *max))
                    else {
                        return root.child("Часть графика недоступна. См. точные суммы в таблице.");
                    };
                    let tooltip = item.detail.clone();
                    root = root.child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(
                                div()
                                    .w(px(LABEL_WIDTH))
                                    .flex_shrink_0()
                                    .overflow_hidden()
                                    .child(choose(
                                        index,
                                        short(&item.label, 24),
                                        item.detail.clone(),
                                        selected,
                                        cx,
                                    )),
                            )
                            .child(
                                div()
                                    .id(format!("comparison-pair-{index}"))
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .flex_col()
                                    .gap_1()
                                    .tooltip(move |window, cx| {
                                        ComponentTooltip::new(tooltip.clone()).build(window, cx)
                                    })
                                    .child(band("A", a, primary, track))
                                    .child(band("B", b, secondary, track)),
                            )
                            .child(
                                div()
                                    .w(px(DELTA_WIDTH))
                                    .flex_shrink_0()
                                    .overflow_hidden()
                                    .text_size(px(12.0))
                                    .child(item.delta_label.clone()),
                            ),
                    );
                }
                root.child(details(
                    selected
                        .and_then(|ix| items.get(ix))
                        .map(|item| item.detail.as_str()),
                ))
            }
            Self::Time {
                items,
                max,
                per_page,
                forecast,
            } => {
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
                    if *forecast {
                        "История и оценка"
                    } else {
                        "Сумма по интервалам"
                    },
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
                    start + 1,
                    end,
                    items.len(),
                    items[start].label,
                    items[end - 1].label
                )));

                let ticks = if max.is_zero() {
                    vec!["0".to_owned()]
                } else {
                    vec![
                        axis_value(*max),
                        axis_value(*max / Decimal::from(2)),
                        "0".to_owned(),
                    ]
                };
                let tick_count = ticks.len();
                let mut axis = div()
                    .w(px(100.0))
                    .flex_shrink_0()
                    .h(px(PLOT_HEIGHT))
                    .flex()
                    .flex_col()
                    .items_end()
                    .text_size(px(11.0));
                let mut grid = div()
                    .absolute()
                    .top_0()
                    .left_0()
                    .right_0()
                    .h(px(PLOT_HEIGHT))
                    .flex()
                    .flex_col();
                if tick_count == 1 {
                    axis = axis.justify_end();
                    grid = grid.justify_end();
                } else {
                    axis = axis.justify_between();
                    grid = grid.justify_between();
                }
                axis = axis.children(ticks.into_iter().map(|tick| div().child(tick)));
                grid = grid
                    .children((0..tick_count).map(|_| div().w_full().h(px(1.0)).bg(grid_color)));

                let mut columns = div().w_full().flex().gap_1();
                for (offset, item) in visible.iter().enumerate() {
                    let index = start + offset;
                    let Some(height) = fraction(item.amount, *max) else {
                        return root.child("Часть графика недоступна. См. точные суммы в таблице.");
                    };
                    let color = if item.estimate { secondary } else { primary };
                    let tooltip = item.detail.clone();
                    let mut plot = div()
                        .id(format!("comparison-point-{index}"))
                        .h(px(PLOT_HEIGHT))
                        .w_full()
                        .flex()
                        .items_end()
                        .justify_center()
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
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .items_center()
                            .child(plot)
                            .child(div().max_w_full().overflow_hidden().child(choose(
                                index,
                                short(&item.label, if *forecast { 7 } else { 10 }),
                                item.detail.clone(),
                                selected,
                                cx,
                            ))),
                    );
                }

                root = root.child(
                    div().flex().items_start().gap_2().child(axis).child(
                        div()
                            .relative()
                            .flex_1()
                            .min_w_0()
                            .child(grid)
                            .child(columns),
                    ),
                );
                if page_count > 1 {
                    root = root.child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(
                                Button::new("comparison-chart-earlier")
                                    .small()
                                    .label("Раньше")
                                    .disabled(page == 0)
                                    .on_click(cx.listener(move |view, _, _, cx| {
                                        view.chart_page = page.saturating_sub(1);
                                        view.chart_selected = None;
                                        cx.notify();
                                    })),
                            )
                            .child(format!("{} / {page_count}", page + 1))
                            .child(
                                Button::new("comparison-chart-later")
                                    .small()
                                    .label("Позже")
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
                    selected
                        .filter(|ix| (start..end).contains(ix))
                        .and_then(|ix| items.get(ix))
                        .map(|item| item.detail.as_str()),
                ))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use rust_decimal::{prelude::ToPrimitive, Decimal};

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

    #[test]
    fn comparison_chart_zero_and_out_of_range_are_distinct() {
        assert_eq!(fraction(Decimal::ZERO, Decimal::ZERO), Some(0.0));
        assert_eq!(fraction(Decimal::ONE, Decimal::ZERO), None);
        assert_eq!(fraction(Decimal::ONE, Decimal::from(2)), Some(0.5));
        assert_eq!(fraction(-Decimal::ONE, Decimal::from(2)), None);
    }
}
