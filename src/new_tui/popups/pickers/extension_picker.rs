use std::fmt::Debug;

use anyhow::anyhow;

use crate::{
    AppResult,
    handler::message::Message,
    new_tui::{
        component::Component, icons, popups::pickers::yes_no_picker::YesNoPicker,
        popups::waiting::Waiting,
    },
    sql::ops::{
        Next, Receiver,
        extensions::{Extension, Install, IsInstalled, Token},
    },
};

#[derive(Debug)]
pub struct ExtensionPicker<E> {
    state: State<E>,
    waiting: Waiting,
}

#[derive(Debug)]
enum State<E> {
    Checking(Receiver<Option<Token<E>>>),
    Missing(YesNoPicker),
    Installing(Receiver<()>),
    Ready(Token<E>),
}

impl<E: Extension + Debug + Copy> ExtensionPicker<E> {
    pub fn token(&mut self) -> AppResult<Option<Token<E>>> {
        match &self.state {
            State::Checking(recv) => match recv.recv() {
                Next::Value(token) => {
                    self.state = match token? {
                        Some(token) => State::Ready(token),
                        None => State::Missing(question::<E>()),
                    }
                }
                Next::Done => return Err(anyhow!("the extension was never checked")),
                Next::Empty => {}
            },
            State::Installing(recv) => match recv.recv() {
                Next::Value(result) => {
                    result?;
                    self.state = State::Checking(IsInstalled::new().run());
                }
                Next::Done => return Err(anyhow!("the extension was never installed")),
                Next::Empty => {}
            },
            State::Missing(_) | State::Ready(_) => {}
        }
        match &self.state {
            State::Ready(token) => Ok(Some(*token)),
            State::Checking(_) | State::Missing(_) | State::Installing(_) => Ok(None),
        }
    }

    pub fn answer(&mut self) {
        match &self.state {
            State::Missing(picker) => match picker.value() {
                Some(true) => {
                    self.waiting = Waiting::new("Downloading the extension…");
                    self.state = State::Installing(Install::new().run::<E>());
                }
                Some(false) | None => {
                    Message::PaneDismissModal.enqueue();
                    Message::AppDismissOverlay.enqueue();
                }
            },
            State::Checking(_) | State::Installing(_) | State::Ready(_) => {}
        }
    }

    pub fn responder(&mut self) -> &mut dyn Component {
        match &mut self.state {
            State::Missing(picker) => picker,
            State::Checking(_) | State::Installing(_) | State::Ready(_) => &mut self.waiting,
        }
    }
}

impl<E: Extension + Debug + Copy> Default for ExtensionPicker<E> {
    fn default() -> Self {
        Self {
            state: State::Checking(IsInstalled::new().run()),
            waiting: Waiting::new("Checking the extension…"),
        }
    }
}

fn question<E: Extension>() -> YesNoPicker {
    YesNoPicker::default().with_title(icons::GLOBE.title(format!(
        "DuckDB's '{}' extension is needed. Download it?",
        E::as_sql()
    )))
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use super::*;
    use crate::sql::ops::extensions::Json;

    #[test]
    fn built_in_extensions_are_ready_without_asking() {
        let mut picker = ExtensionPicker::<Json>::default();
        let deadline = Instant::now() + Duration::from_secs(30);
        while picker.token().unwrap().is_none() {
            assert!(matches!(picker.state, State::Checking(_)));
            assert!(
                Instant::now() < deadline,
                "timed out checking the extension"
            );
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn missing_extensions_are_asked_for() {
        let mut picker = ExtensionPicker::<Json>::default();
        picker.state = State::Missing(question::<Json>());
        assert!(picker.token().unwrap().is_none());
        assert!(matches!(picker.state, State::Missing(_)));
    }
}
