use anyhow::{anyhow, bail};
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use itertools::Itertools;
use ratatui::{
    buffer::Buffer,
    layout::{Alignment, Constraint, Rect},
    symbols::Marker,
    text::Span,
    widgets::{
        Axis, Block, Chart, Clear, Dataset, GraphType, LegendPosition, Padding, Paragraph, Widget,
    },
};

use crate::{
    AppResult,
    handler::message::Message,
    misc::config::theme,
    new_tui::{
        app_default::{AppDefault, AppTitle},
        component::{Component, FocusState},
        layouts::plot::PlotLayout,
    },
    sql::{
        Query, Value,
        ops::{Next, Receiver, fetchers::scatter_plot},
    },
};

#[derive(Debug)]
pub struct ScatterPlot {
    x_label: String,
    y_label: String,
    state: State,
}

#[derive(Debug)]
enum State {
    Fetching(Receiver<scatter_plot::ScatterPlot>),
    Value(Data),
    Failed(String),
}

#[derive(Debug)]
struct Data {
    plot: scatter_plot::ScatterPlot,
    names: Vec<Option<String>>,
    x_bounds: [f64; 2],
    y_bounds: [f64; 2],
}

impl ScatterPlot {
    pub fn new(query: Query, x_label: &str, y_label: &str, group_by: Option<&str>) -> Self {
        let fetcher = scatter_plot::Fetcher::new(query, x_label, y_label);
        let fetcher = match group_by {
            Some(group_by) => fetcher.with_group(group_by),
            None => fetcher,
        };
        Self {
            x_label: x_label.to_owned(),
            y_label: y_label.to_owned(),
            state: State::Fetching(fetcher.run()),
        }
    }

    fn refresh(&mut self) {
        let next = match &self.state {
            State::Fetching(recv) => recv.recv(),
            State::Value(_) | State::Failed(_) => return,
        };
        let data = match next {
            Next::Value(plot) => plot.and_then(Data::new),
            Next::Done => Err(anyhow!("the scatter plot was never fetched")),
            Next::Empty => return,
        };
        self.state = match data {
            Ok(data) => State::Value(data),
            Err(err) => State::Failed(err.to_string()),
        };
    }
}

impl Data {
    fn new(plot: scatter_plot::ScatterPlot) -> AppResult<Self> {
        let points = || plot.groups().iter().flat_map(|group| group.points());
        let (Some(x_bounds), Some(y_bounds)) = (
            bounds(points().map(|(x, _)| *x)),
            bounds(points().map(|(_, y)| *y)),
        ) else {
            bail!("Empty dimension(s)")
        };
        let names = plot
            .groups()
            .iter()
            .map(|group| {
                group.key().map(|key| match key {
                    Value::Null => "null".to_owned(),
                    value => value.to_string(),
                })
            })
            .collect();
        Ok(Self {
            plot,
            names,
            x_bounds,
            y_bounds,
        })
    }
}

impl Component for ScatterPlot {
    fn render(&mut self, _area: Rect, buf: &mut Buffer, _focus_state: FocusState) {
        self.refresh();
        let area = PlotLayout::default().area(buf.area);
        Clear.render(area, buf);
        let block = Block::app_default()
            .app_title("Scatter Plot")
            .title_alignment(Alignment::Center)
            .padding(Padding::new(1, 2, 0, 0));
        let data = match &self.state {
            State::Value(data) => data,
            State::Fetching(_) => {
                Paragraph::new("Fetching…")
                    .style(theme().text())
                    .centered()
                    .block(block)
                    .render(area, buf);
                return;
            }
            State::Failed(message) => {
                Paragraph::new(Span::styled(message.as_str(), theme().error()))
                    .style(theme().text())
                    .block(block)
                    .render(area, buf);
                return;
            }
        };
        let datasets = data
            .plot
            .groups()
            .iter()
            .zip(&data.names)
            .enumerate()
            .map(|(idx, (group, name))| {
                let dataset = Dataset::default()
                    .marker(Marker::Dot)
                    .graph_type(GraphType::Scatter)
                    .style(theme().graph(idx))
                    .data(group.points());
                match name {
                    Some(name) => dataset.name(name.as_str()),
                    None => dataset,
                }
            })
            .collect_vec();
        Chart::new(datasets)
            .x_axis(axis(&self.x_label, data.x_bounds))
            .y_axis(axis(&self.y_label, data.y_bounds))
            .style(theme().text())
            .block(block)
            .legend_position(Some(LegendPosition::TopRight))
            .hidden_legend_constraints((Constraint::Min(0), Constraint::Min(0)))
            .render(area, buf);
    }

    fn handle(&mut self, event: KeyEvent) -> bool {
        match (event.code, event.modifiers) {
            (KeyCode::Esc | KeyCode::Char('q'), KeyModifiers::NONE) => {
                Message::PaneDismissModal.enqueue();
                true
            }
            (KeyCode::Enter, KeyModifiers::NONE) => true,
            _ => false,
        }
    }
}

fn axis(label: &str, bounds: [f64; 2]) -> Axis<'_> {
    Axis::default()
        .title(Span::styled(label, theme().text()))
        .bounds(bounds)
        .style(theme().text())
        .labels(bounds.map(|bound| Span::styled(format!("{bound:.2}"), theme().text())))
}

fn bounds(values: impl Iterator<Item = f64>) -> Option<[f64; 2]> {
    values
        .minmax()
        .into_option()
        .map(|(lowest, highest)| [lowest, highest])
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use super::*;

    fn settled(sql: &str, group_by: Option<&str>) -> String {
        let mut plot = ScatterPlot::new(Query::new(sql).unwrap(), "x", "y", group_by);
        let area = Rect::new(0, 0, 100, 30);
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            let mut buf = Buffer::empty(area);
            plot.render(area, &mut buf, FocusState::Focused);
            if !matches!(plot.state, State::Fetching(_)) {
                return (0..area.height)
                    .map(|y| (0..area.width).map(|x| buf[(x, y)].symbol()).collect())
                    .collect::<Vec<String>>()
                    .join("\n");
            }
            assert!(Instant::now() < deadline, "timed out waiting for the plot");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn points_are_drawn_between_their_bounds() {
        let frame = settled("SELECT range AS x, range * 10 AS y FROM range(6)", None);
        for text in ["•", "0.00", "5.00", "50.00", "x", "y"] {
            assert!(frame.contains(text), "{text} is missing from\n{frame}");
        }
    }

    #[test]
    fn groups_are_named_in_the_legend() {
        let frame = settled(
            "SELECT * FROM (VALUES (1, 2, 'red'), (3, 4, 'blue'), (5, 6, NULL)) v(x, y, color)",
            Some("color"),
        );
        for name in ["red", "blue", "null"] {
            assert!(frame.contains(name), "{name} is missing from\n{frame}");
        }
    }

    #[test]
    fn empty_plots_explain_themselves() {
        let frame = settled("SELECT 1 AS x, 2 AS y WHERE false", None);
        assert!(frame.contains("Empty dimension(s)"), "{frame}");
    }
}
