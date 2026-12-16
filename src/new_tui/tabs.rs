use crossterm::event::{KeyCode, KeyModifiers};

use ratatui::{
    layout::{Constraint, Layout, Rect},
    text::Line,
    widgets::{Block, Clear, Paragraph, Widget, Wrap},
};

use crate::{
    handler::message::Message,
    misc::config::theme,
    new_tui::{
        app_default::AppDefault,
        component::{Component, FocusState},
        icons,
        pane::Pane,
        tab_switcher::TabSwitcher,
        widgets::tabiew_logo::TabiewLogo,
    },
};

#[derive(Debug)]
pub struct Tabs {
    panes: Vec<Pane>,
    switcher: Option<TabSwitcher>,
    idx: usize,
}

impl Tabs {
    pub fn new(panes: Vec<Pane>) -> Self {
        Self {
            panes,
            idx: 0,
            switcher: None,
        }
    }

    pub fn selected(&self) -> Option<&Pane> {
        self.panes.get(self.idx)
    }

    pub fn selected_mut(&mut self) -> Option<&mut Pane> {
        self.panes.get_mut(self.idx)
    }

    pub fn iter(&self) -> impl Iterator<Item = &Pane> {
        self.panes.iter()
    }

    fn add(&mut self, tabular: Pane) {
        self.panes.push(tabular);
        self.idx = self.panes.len().saturating_sub(1);
    }

    pub fn len(&self) -> usize {
        self.panes.len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn idx(&self) -> usize {
        self.idx
    }

    fn select(&mut self, idx: usize) {
        if let Some(switcher) = self.switcher.as_mut() {
            switcher.select(idx);
        }
        self.idx = idx;
    }

    fn close_selected(&mut self) {
        if !self.is_empty() {
            self.remove_selected();
        }
    }

    fn remove_selected(&mut self) {
        if self.idx < self.panes.len() {
            self.panes.remove(self.idx);
        }
        self.sync_switcher();
    }

    fn remove(&mut self, idx: usize) {
        if idx < self.panes.len() {
            self.panes.remove(idx);
            if idx < self.idx {
                self.idx = self.idx().saturating_sub(1);
            }
            self.idx = self.idx.min(self.len().saturating_sub(1));
            self.sync_switcher();
        }
    }

    fn select_prev(&mut self) {
        self.select(self.idx().saturating_sub(1));
    }

    fn select_next(&mut self) {
        self.select(
            self.idx()
                .saturating_add(1)
                .min(self.len().saturating_sub(1)),
        );
    }

    fn show_tab_switcher(&mut self) {
        self.switcher = Some(TabSwitcher::new(
            icons::TAB.title("Tabs"),
            self.panes
                .iter()
                .map(|pane| pane.title().to_owned())
                .collect(),
            self.idx,
        ));
    }

    fn sync_switcher(&mut self) {
        if let Some(switcher) = self.switcher.as_mut() {
            switcher.set_tabs(
                self.panes
                    .iter()
                    .map(|pane| pane.title().to_owned())
                    .collect(),
            );
            switcher.set_idx(self.idx);
        }
    }

    fn dismiss_tab_switcher(&mut self) {
        self.switcher.take();
    }
}

impl Component for Tabs {
    fn render(
        &mut self,
        area: ratatui::prelude::Rect,
        buf: &mut ratatui::prelude::Buffer,
        focus_state: super::component::FocusState,
    ) {
        self.idx = self.idx().min(self.len().saturating_sub(1));

        let (sw_area, pane_area) = if self.switcher.is_some() {
            let [tabs_area, table_area] = tabs_table_areas(area);
            (tabs_area, table_area)
        } else {
            (Default::default(), area)
        };

        if let Some(switcher) = self.switcher.as_mut() {
            switcher.render(sw_area, buf, focus_state);
        }

        if let Some(pane) = self.panes.get_mut(self.idx) {
            pane.render(
                pane_area,
                buf,
                if self.switcher.is_some() {
                    FocusState::NotFocused
                } else {
                    focus_state
                },
            );
        } else {
            render_empty(pane_area, buf);
        }
    }

    fn handle(&mut self, event: crossterm::event::KeyEvent) -> bool {
        if let Some(switcher) = self.switcher.as_mut() {
            switcher.handle(event)
                || match (event.code, event.modifiers) {
                    (KeyCode::Delete, KeyModifiers::NONE) => {
                        self.close_selected();
                        true
                    }
                    _ => false,
                }
        } else {
            self.panes
                .get_mut(self.idx)
                .map(|pane| pane.handle(event))
                .unwrap_or_default()
                || match (event.code, event.modifiers) {
                    (KeyCode::Char('q'), KeyModifiers::NONE) => {
                        if self.is_empty() {
                            Message::Quit.enqueue();
                        } else {
                            self.remove_selected();
                        }
                        true
                    }
                    (KeyCode::Char('t'), KeyModifiers::NONE) => {
                        self.show_tab_switcher();
                        true
                    }
                    (KeyCode::Char('H'), KeyModifiers::SHIFT)
                    | (KeyCode::Left, KeyModifiers::SHIFT) => {
                        self.select_prev();
                        true
                    }
                    (KeyCode::Char('L'), KeyModifiers::SHIFT)
                    | (KeyCode::Right, KeyModifiers::SHIFT) => {
                        self.select_next();
                        true
                    }
                    _ => false,
                }
        }
    }

    fn update(&mut self, action: &Message) {
        match action {
            Message::TabsAddPane(query, description) => {
                self.add(Pane::new(query.clone(), description.clone()));
            }
            Message::TabsSelect(idx) => self.select(*idx),
            Message::TabsDismissSwitcher => self.dismiss_tab_switcher(),
            Message::TabsCloseSelected => self.close_selected(),
            Message::TabsRemove(idx) => self.remove(*idx),
            _ => (),
        }
        if let Some(switcher) = self.switcher.as_mut() {
            switcher.update(action);
        }
        if let Some(pane) = self.panes.get_mut(self.idx) {
            pane.update(action);
        }
    }

    fn tick(&mut self) {
        if let Some(switcher) = self.switcher.as_mut() {
            switcher.tick();
        }
        for pane in self.panes.iter_mut() {
            pane.tick();
        }
    }
}

fn render_empty(area: Rect, buf: &mut ratatui::prelude::Buffer) {
    const GAP: u16 = 1;

    Clear.render(area, buf);
    let block = Block::app_default();
    let inner = block.inner(area);
    block.render(area, buf);
    let area = inner;

    let hints = Paragraph::new(vec![
        Line::from("Press : and choose Import to import and open a file".to_owned()),
        Line::from(format!(
            "or run `tw ctl import <FORMAT> --pid {} <PATH>` from another terminal",
            std::process::id()
        )),
    ])
    .style(theme().subtext())
    .centered()
    .wrap(Wrap { trim: true });
    let hints_height = hints.line_count(area.width) as u16;

    let logo = TabiewLogo::size(Rect {
        height: area.height.saturating_sub(hints_height + GAP),
        ..area
    });
    let (logo_width, logo_height, gap) = logo.map_or((0, 0, 0), |(w, h)| (w, h, GAP));
    let height = (logo_height + gap + hints_height).min(area.height);
    let top = area.y + (area.height - height) / 2;

    if logo.is_some() {
        TabiewLogo.render(
            Rect {
                x: area.x + (area.width - logo_width) / 2,
                y: top,
                width: logo_width,
                height: logo_height,
            },
            buf,
        );
    }
    hints.render(
        Rect {
            y: top + logo_height + gap,
            height: height - logo_height - gap,
            ..area
        },
        buf,
    );
}

fn tabs_table_areas(area: Rect) -> [Rect; 2] {
    const TABS_WIDTH: u16 = 34;
    Layout::horizontal([Constraint::Length(TABS_WIDTH), Constraint::Fill(1)]).areas(area)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{new_tui::pane::TableDescription, sql::Query};

    fn tabs(titles: &[&str]) -> Tabs {
        let mut tabs = Tabs::new(Vec::new());
        for title in titles {
            tabs.update(&Message::TabsAddPane(
                Query::new("SELECT 1 AS a").unwrap(),
                TableDescription::Table((*title).to_owned()),
            ));
        }
        tabs
    }

    fn title(tabs: &Tabs) -> Option<&str> {
        tabs.selected().map(Pane::title)
    }

    fn press(tabs: &mut Tabs, code: char, modifiers: KeyModifiers) {
        assert!(tabs.handle(crossterm::event::KeyEvent::new(
            KeyCode::Char(code),
            modifiers
        )));
    }

    #[test]
    fn new_panes_are_selected() {
        let mut tabs = tabs(&["a", "b", "c"]);
        assert_eq!((tabs.len(), title(&tabs)), (3, Some("c")));
        press(&mut tabs, 'H', KeyModifiers::SHIFT);
        assert_eq!(title(&tabs), Some("b"));
        press(&mut tabs, 'L', KeyModifiers::SHIFT);
        press(&mut tabs, 'L', KeyModifiers::SHIFT);
        assert_eq!(title(&tabs), Some("c"));
    }

    #[test]
    fn removing_a_pane_keeps_the_selected_one() {
        let mut tabs = tabs(&["a", "b", "c"]);
        tabs.update(&Message::TabsRemove(0));
        assert_eq!(title(&tabs), Some("c"));
        tabs.update(&Message::TabsRemove(1));
        assert_eq!(title(&tabs), Some("b"));
        press(&mut tabs, 'q', KeyModifiers::NONE);
        assert!(tabs.is_empty());
    }

    #[test]
    fn panes_are_drawn_next_to_the_switcher() {
        let mut tabs = tabs(&["a"]);
        press(&mut tabs, 't', KeyModifiers::NONE);
        let area = Rect::new(0, 0, 100, 10);
        let mut buf = ratatui::buffer::Buffer::empty(area);
        tabs.render(area, &mut buf, FocusState::Focused);
        let corner = |x: u16| buf[(x, 0)].symbol().to_owned();
        assert_eq!((corner(0), corner(34)), ("╭".to_owned(), "╭".to_owned()));
        tabs.update(&Message::TabsDismissSwitcher);
        assert!(tabs.switcher.is_none());
    }
}
