use anyhow::anyhow;
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::{buffer::Buffer, layout::Rect};

use crate::{
    AppResult,
    handler::message::Message,
    new_tui::{
        component::{Component, FocusState},
        icons,
        popups::pickers::text_picker::TextPicker,
    },
    sql::{
        Query,
        ops::{Next, Receiver, views::Create},
    },
};

#[derive(Debug)]
pub struct TableRegisterer {
    query: Query,
    picker: TextPicker,
    registering: Option<(String, Receiver<()>)>,
}

impl TableRegisterer {
    pub fn new(query: Query) -> Self {
        Self {
            query,
            picker: TextPicker::default().with_title(icons::TAG.title("Name")),
            registering: None,
        }
    }

    fn register(&mut self) {
        let name = self.picker.value().trim().to_owned();
        if name.is_empty() {
            Message::AppShowError("The name cannot be empty".to_owned()).enqueue();
        } else {
            let recv = Create::new(name.as_str(), self.query.clone()).run();
            self.registering = Some((name, recv));
        }
    }

    fn registered(&mut self) -> Option<AppResult<String>> {
        let (name, recv) = self.registering.take()?;
        match recv.recv() {
            Next::Value(result) => Some(result.map(|_| name)),
            Next::Done => Some(Err(anyhow!(
                "registering '{name}' stopped without an answer"
            ))),
            Next::Empty => {
                self.registering = Some((name, recv));
                None
            }
        }
    }
}

impl Component for TableRegisterer {
    fn render(&mut self, area: Rect, buf: &mut Buffer, focus_state: FocusState) {
        self.picker.render(area, buf, focus_state);
    }

    fn handle(&mut self, event: KeyEvent) -> bool {
        self.picker.handle(event)
            || match (event.code, event.modifiers) {
                (KeyCode::Enter, KeyModifiers::NONE) => {
                    if self.registering.is_none() {
                        self.register();
                    }
                    true
                }
                (KeyCode::Esc, KeyModifiers::NONE) => {
                    Message::PaneDismissModal.enqueue();
                    true
                }
                _ => false,
            }
    }

    fn tick(&mut self) {
        match self.registered() {
            Some(Ok(name)) => {
                Message::PaneDismissModal.enqueue();
                Message::AppShowToast(format!("Table registered with name '{name}'")).enqueue();
            }
            Some(Err(err)) => {
                Message::PaneDismissModal.enqueue();
                Message::AppShowError(err.to_string()).enqueue();
            }
            None => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use super::*;

    fn register(sql: &str, name: &str) -> Option<AppResult<String>> {
        let mut registerer = TableRegisterer::new(Query::new(sql).unwrap());
        for character in name.chars() {
            registerer.handle(KeyEvent::new(KeyCode::Char(character), KeyModifiers::NONE));
        }
        registerer.register();
        registerer.registering.as_ref()?;
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            if let Some(result) = registerer.registered() {
                return Some(result);
            }
            assert!(Instant::now() < deadline, "timed out registering {name}");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn names_are_registered_once() {
        let name = "table_registerer test view";
        assert_eq!(register("SELECT 1 AS a", name).unwrap().unwrap(), name);
        let err = register("SELECT 2 AS a", name).unwrap().unwrap_err();
        assert!(err.to_string().contains("already exists"), "{err}");
    }

    #[test]
    fn blank_names_are_not_registered() {
        assert!(register("SELECT 1 AS a", "  ").is_none());
    }
}
