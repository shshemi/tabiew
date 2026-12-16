use std::borrow::Cow;

use ratatui::{
    buffer::Buffer,
    layout::{Constraint, Layout, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::Widget,
};
use unicode_width::UnicodeWidthStr;

use crate::{
    misc::config::theme,
    new_tui::{icons, misc::table::Fetch, pane::TableDescription, table::Table},
};

pub struct StatusBar<'a> {
    tags: Vec<Tag<'a>>,
    history: Option<History<'a>>,
}

impl<'a> StatusBar<'a> {
    pub fn new(
        table: &mut Table,
        descriptions: impl IntoIterator<Item = &'a TableDescription>,
    ) -> Self {
        let (shape, row_width) = match table.info() {
            Some(Fetch::Value(info)) => {
                let shape = info.shape();
                (
                    format!("{} x {}", shape.height(), shape.width()),
                    usize::from(info.gutter_width()),
                )
            }
            Some(Fetch::Fetching) => ("Fetching…".to_owned(), 0),
            None => ("?".to_owned(), 0),
        };
        let row_tag = (!table.gutter_visible()).then(|| {
            let row = table.selected().unwrap_or_default() + 1;
            Tag::new(
                icons::ROW_NUMBERS.str("Row"),
                format!("{row:>row_width$}"),
                2,
            )
        });
        let shape_tag = Tag::new(icons::GRID.str("Shape"), shape, 3);
        Self {
            tags: row_tag.into_iter().chain([shape_tag]).collect(),
            history: History::new(descriptions),
        }
    }
}

impl Widget for StatusBar<'_> {
    fn render(self, area: Rect, buf: &mut Buffer) {
        let areas = Layout::horizontal(
            std::iter::once(Constraint::Fill(3))
                .chain(self.tags.iter().map(|tag| Constraint::Length(tag.width()))),
        )
        .spacing(1)
        .split(area);

        for (tag, area) in self.tags.iter().zip(areas.iter().skip(1)) {
            tag.line().render(*area, buf);
        }

        if let Some(history) = self.history {
            let history_area = areas[0];
            history
                .fitted(history_area.width)
                .line()
                .render(history_area, buf);
        }
    }
}

fn summarized() -> &'static str {
    icons::ELLIPSIS.str("...")
}

fn separator() -> &'static str {
    icons::WEDGE.str("\u{25B6}")
}

struct History<'a> {
    first: HistoryItem<'a>,
    sibls: Vec<HistoryItem<'a>>,
    shrinked: bool,
}

impl<'a> History<'a> {
    fn new(t: impl IntoIterator<Item = &'a TableDescription>) -> Option<Self> {
        let mut iter = t
            .into_iter()
            .enumerate()
            .map(|(pos, td)| HistoryItem::new(td, pos));
        Some(Self {
            first: iter.next()?,
            sibls: iter.collect(),
            shrinked: false,
        })
    }

    fn required_width(&self) -> u16 {
        let separator = separator().width() as u16;
        let items = std::iter::once(&self.first)
            .chain(self.sibls.iter())
            .map(|item| item.width())
            .sum::<u16>();
        let separators = self.sibls.len() as u16 * separator;

        if self.shrinked {
            items + separators + summarized().width() as u16 + 2 + separator
        } else {
            items + separators
        }
    }

    fn shrink(&mut self) {
        if self.can_shrink() {
            self.sibls.remove(0);
            self.shrinked = true;
        }
    }

    fn can_shrink(&self) -> bool {
        self.sibls.len() > 1
    }

    fn fitted(mut self, width: u16) -> Self {
        while width < self.required_width() && self.can_shrink() {
            self.shrink();
        }
        self
    }

    fn line(self) -> Line<'a> {
        let mut prev = self.first.tail_style();
        let mut spans = self.first.spans().collect::<Vec<_>>();

        if self.shrinked {
            let style = theme().tag(1);
            spans.push(chevron(prev, style));
            spans.push(Span::styled(format!(" {} ", summarized()), style));
            prev = style;
        }

        for item in self.sibls {
            spans.push(chevron(prev, item.head_style()));
            prev = item.tail_style();
            spans.extend(item.spans());
        }

        Line::default().spans(spans)
    }
}

fn reversed(style: Style) -> Style {
    Style::default()
        .fg(style.bg.unwrap_or(Color::Reset))
        .bg(style.fg.unwrap_or(Color::Reset))
}

fn chevron(left: Style, right: Style) -> Span<'static> {
    Span::styled(
        separator(),
        Style::default()
            .fg(left.bg.unwrap_or(Color::Reset))
            .bg(right.bg.unwrap_or(Color::Reset)),
    )
}

struct HistoryItem<'a> {
    td: &'a TableDescription,
    pos: usize,
}

impl<'a> HistoryItem<'a> {
    fn new(td: &'a TableDescription, pos: usize) -> Self {
        Self { td, pos }
    }

    fn head_style(&self) -> Style {
        theme().tag(self.pos)
    }

    fn tail_style(&self) -> Style {
        if self.td.description().trim().is_empty() {
            self.head_style()
        } else {
            reversed(self.head_style())
        }
    }

    fn label(&self) -> &'static str {
        self.td.icon().str(self.td.variant())
    }

    fn width(&self) -> u16 {
        let description = self.td.description().trim();
        if description.is_empty() {
            (2 + self.label().width()) as u16
        } else {
            (4 + self.label().width() + description.width()) as u16
        }
    }

    fn spans(&self) -> impl Iterator<Item = Span<'a>> {
        let head = self.head_style();
        let tail = self.tail_style();
        let description = self.td.description().trim();
        [
            Some(Span::styled(" ", head)),
            Some(Span::styled(self.label(), head)),
            Some(Span::styled(" ", head)),
            (!description.is_empty()).then(|| Span::styled(" ", tail)),
            (!description.is_empty()).then(|| Span::styled(description, tail)),
            (!description.is_empty()).then(|| Span::styled(" ", tail)),
        ]
        .into_iter()
        .flatten()
    }
}

struct Tag<'a> {
    key: Cow<'a, str>,
    val: Cow<'a, str>,
    pos: usize,
}

impl<'a> Tag<'a> {
    fn new(key: impl Into<Cow<'a, str>>, val: impl Into<Cow<'a, str>>, pos: usize) -> Self {
        Self {
            key: key.into(),
            val: val.into(),
            pos,
        }
    }

    fn line(&self) -> Line<'_> {
        Line::default().spans([
            Span::styled(" ", theme().tag(self.pos)),
            Span::styled(self.key.as_ref(), theme().tag(self.pos)),
            Span::styled(" ", theme().tag(self.pos)),
            Span::styled(" ", theme().tag(self.pos).add_modifier(Modifier::REVERSED)),
            Span::styled(
                self.val.as_ref(),
                theme().tag(self.pos).add_modifier(Modifier::REVERSED),
            ),
            Span::styled(" ", theme().tag(self.pos).add_modifier(Modifier::REVERSED)),
        ])
    }

    fn width(&self) -> u16 {
        (4 + self.key.width() + self.val.width()) as u16
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use super::*;
    use crate::sql::Query;

    const WIDTH: u16 = 50;

    fn table(sql: &str) -> Table {
        Table::new(Query::new(sql).unwrap())
    }

    fn wait_for_info(table: &mut Table) {
        let deadline = Instant::now() + Duration::from_secs(30);
        while matches!(table.info(), Some(Fetch::Fetching)) {
            assert!(Instant::now() < deadline, "timed out waiting for the info");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn draw(table: &mut Table, descriptions: &[TableDescription]) -> String {
        let area = Rect::new(0, 0, WIDTH, 1);
        let mut buf = Buffer::empty(area);
        StatusBar::new(table, descriptions).render(area, &mut buf);
        (0..WIDTH).map(|x| buf[(x, 0)].symbol()).collect()
    }

    fn frame(left: &str, right: &str) -> String {
        let width = usize::from(WIDTH) - right.width();
        format!("{left:<width$}{right}")
    }

    #[test]
    fn shape_and_history_are_shown() {
        let mut table = table("SELECT range AS a, range AS b FROM range(12)");
        wait_for_info(&mut table);
        assert_eq!(
            draw(
                &mut table,
                &[
                    TableDescription::Table("people".to_owned()),
                    TableDescription::Filter("a > 1".to_owned()),
                ]
            ),
            frame(" Table  people \u{25B6} Filter  a > 1 ", " Shape  12 x 2 ")
        );
    }

    #[test]
    fn row_is_shown_when_the_gutter_is_hidden() {
        let mut table = table("SELECT range AS a FROM range(100)").with_selected(4);
        table.set_gutter_visibility(false);
        wait_for_info(&mut table);
        assert_eq!(
            draw(&mut table, &[]),
            frame("", " Row    5   Shape  100 x 1 ")
        );
    }

    #[test]
    fn shape_is_fetching_until_the_info_arrives() {
        let mut table = table("SELECT sum(range) AS s FROM range(20000000)");
        assert_eq!(draw(&mut table, &[]), frame("", " Shape  Fetching… "));
    }

    #[test]
    fn failed_shape_is_unknown() {
        let mut table = table("SELECT * FROM read_csv('/nonexistent/tabiew/missing.csv')");
        wait_for_info(&mut table);
        assert_eq!(draw(&mut table, &[]), frame("", " Shape  ? "));
    }
}
