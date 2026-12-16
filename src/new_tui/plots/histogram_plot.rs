use anyhow::{anyhow, bail};
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use itertools::Itertools;
use ratatui::{
    buffer::Buffer,
    layout::{Alignment, Direction, Rect},
    text::Line,
    widgets::{Bar, BarChart, BarGroup, Block, Clear, Paragraph, Widget},
};
use unicode_width::UnicodeWidthStr;

use crate::{
    AppResult,
    handler::message::Message,
    misc::config::theme,
    new_tui::{
        app_default::{AppDefault, AppTitle},
        component::{Component, FocusState},
        icons,
        layouts::plot::PlotLayout,
        tag_line::{Tag, TagLine},
    },
    sql::{
        Query, Value,
        ops::{
            Next, Receiver,
            fetchers::{
                continuous_histogram::{self, ContinuousHistogram},
                discrete_histogram::{self, DiscreteHistogram},
            },
        },
    },
};

const MAX_LABEL_WIDTH: usize = 24;

#[derive(Debug)]
pub struct HistogramPlot {
    offset: usize,
    state: State,
}

#[derive(Debug)]
enum State {
    Continuous(Receiver<ContinuousHistogram>),
    Discrete(Receiver<DiscreteHistogram>),
    Bars {
        bars: Vec<Bar<'static>>,
        max_value: u64,
    },
    Failed(String),
}

impl HistogramPlot {
    pub fn continuous(query: Query, column: &str, buckets: usize) -> Self {
        Self {
            offset: 0,
            state: State::Continuous(
                continuous_histogram::Fetcher::new(query, column, buckets).run(),
            ),
        }
    }

    pub fn discrete(query: Query, column: &str) -> Self {
        Self {
            offset: 0,
            state: State::Discrete(discrete_histogram::Fetcher::new(query, column).run()),
        }
    }

    fn refresh(&mut self) {
        let data = match &self.state {
            State::Continuous(recv) => received(recv, continuous_data),
            State::Discrete(recv) => received(recv, discrete_data),
            State::Bars { .. } | State::Failed(_) => None,
        };
        match data {
            Some(Ok(data)) => {
                self.state = State::Bars {
                    max_value: data.iter().map(|(_, count)| *count).max().unwrap_or(0),
                    bars: bars_from_data(data),
                }
            }
            Some(Err(err)) => self.state = State::Failed(err.to_string()),
            None => {}
        }
    }
}

impl Component for HistogramPlot {
    fn render(&mut self, _area: Rect, buf: &mut Buffer, _focus_state: FocusState) {
        self.refresh();
        let area = PlotLayout::default().area(buf.area);
        Clear.render(area, buf);
        let block = Block::app_default()
            .app_title("Histogram Plot")
            .title_alignment(Alignment::Center)
            .title_bottom(TagLine::default().mono_color().centered().tag(Tag::new(
                icons::HEIGHT.str("Scroll"),
                "Shift+\u{2193}\u{2191}/JK",
            )));
        let inner = block.inner(area);
        block.render(area, buf);

        match &self.state {
            State::Continuous(_) | State::Discrete(_) => Paragraph::new("Fetching…")
                .style(theme().text())
                .centered()
                .render(inner, buf),
            State::Failed(message) => Paragraph::new(message.as_str())
                .style(theme().error())
                .render(inner, buf),
            State::Bars { bars, max_value } => {
                let height = usize::from(inner.height);
                self.offset = self.offset.min(bars.len().saturating_sub(height));
                let end = (self.offset + height).min(bars.len());
                BarChart::default()
                    .style(theme().text())
                    .bar_width(1)
                    .max(*max_value)
                    .direction(Direction::Horizontal)
                    .bar_gap(0)
                    .data(BarGroup::default().bars(&bars[self.offset..end]))
                    .render(inner, buf);
            }
        }
    }

    fn handle(&mut self, event: KeyEvent) -> bool {
        match (event.code, event.modifiers) {
            (KeyCode::Up | KeyCode::Char('K'), KeyModifiers::SHIFT) => {
                self.offset = self.offset.saturating_sub(1);
                true
            }
            (KeyCode::Down | KeyCode::Char('J'), KeyModifiers::SHIFT) => {
                self.offset = self.offset.saturating_add(1);
                true
            }
            (KeyCode::Esc | KeyCode::Char('q'), KeyModifiers::NONE) => {
                Message::PaneDismissModal.enqueue();
                true
            }
            (KeyCode::Enter, KeyModifiers::NONE) => true,
            _ => false,
        }
    }
}

fn received<T>(
    recv: &Receiver<T>,
    data: impl FnOnce(T) -> Vec<(String, u64)>,
) -> Option<AppResult<Vec<(String, u64)>>> {
    let data = match recv.recv() {
        Next::Value(value) => value.map(data),
        Next::Done => Err(anyhow!("the histogram was never fetched")),
        Next::Empty => return None,
    };
    Some(data.and_then(|data| match data.is_empty() {
        true => bail!("No value found"),
        false => Ok(data),
    }))
}

fn continuous_data(histogram: ContinuousHistogram) -> Vec<(String, u64)> {
    let width = histogram
        .buckets()
        .iter()
        .flat_map(|bucket| [bucket.start(), bucket.end()])
        .map(|edge| format!("{edge:.2}").len())
        .max()
        .unwrap_or(0);
    histogram
        .buckets()
        .iter()
        .map(|bucket| {
            let (start, end) = (bucket.start(), bucket.end());
            (
                format!("{start:>width$.2} - {end:>width$.2}"),
                bucket.count(),
            )
        })
        .collect()
}

fn discrete_data(histogram: DiscreteHistogram) -> Vec<(String, u64)> {
    histogram
        .categories()
        .iter()
        .map(|category| {
            let label = match category.value() {
                Value::Null => "null".to_owned(),
                value => value.to_string(),
            };
            (label, category.count())
        })
        .collect()
}

fn bars_from_data(data: Vec<(String, u64)>) -> Vec<Bar<'static>> {
    let label_len = data
        .iter()
        .map(|(label, _)| label.trim().width())
        .max()
        .unwrap_or_default()
        .min(MAX_LABEL_WIDTH);
    let value_len = data
        .iter()
        .map(|(_, value)| value.to_string().len())
        .max()
        .unwrap_or_default();
    data.iter()
        .enumerate()
        .map(|(idx, (label, value))| {
            let label = label.trim().chars().take(label_len).collect::<String>();
            Bar::default()
                .value(*value)
                .text_value(format!("{value:>value_len$} "))
                .label(Line::styled(
                    format!("{label:>label_len$}"),
                    theme().graph(idx),
                ))
                .style(theme().graph(idx))
        })
        .collect_vec()
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use super::*;

    fn query(sql: &str) -> Query {
        Query::new(sql).unwrap()
    }

    fn settled(mut plot: HistogramPlot) -> String {
        let area = Rect::new(0, 0, 100, 30);
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            let mut buf = Buffer::empty(area);
            plot.render(area, &mut buf, FocusState::Focused);
            match plot.state {
                State::Bars { .. } | State::Failed(_) => {
                    return (0..area.height)
                        .map(|y| (0..area.width).map(|x| buf[(x, y)].symbol()).collect())
                        .collect::<Vec<String>>()
                        .join("\n");
                }
                State::Continuous(_) | State::Discrete(_) => {}
            }
            assert!(Instant::now() < deadline, "timed out waiting for the plot");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn numbers_are_put_into_buckets() {
        let query = query("SELECT range AS n FROM range(100)");
        let frame = settled(HistogramPlot::continuous(query, "n", 3));
        for label in [" 0.00 - 33.00", "33.00 - 66.00", "66.00 - 99.00"] {
            assert!(
                frame.contains(label.trim()),
                "{label} is missing from\n{frame}"
            );
        }
    }

    #[test]
    fn text_is_counted_by_value() {
        let query = query("SELECT unnest(['apple', 'apple', 'pear', NULL]) AS fruit");
        let frame = settled(HistogramPlot::discrete(query, "fruit"));
        for label in ["apple", "pear", "null"] {
            assert!(frame.contains(label), "{label} is missing from\n{frame}");
        }
    }

    #[test]
    fn empty_and_broken_plots_explain_themselves() {
        let empty = query("SELECT 1 AS n WHERE false");
        let frame = settled(HistogramPlot::continuous(empty, "n", 3));
        assert!(frame.contains("No value found"), "{frame}");
        let broken = query("SELECT 1 AS n");
        let frame = settled(HistogramPlot::discrete(broken, "missing"));
        assert!(frame.contains("missing"), "{frame}");
    }
}
