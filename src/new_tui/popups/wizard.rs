use crossterm::event::{KeyCode, KeyModifiers};

use crate::{handler::message::Message, new_tui::component::Component};

pub trait WizardStep {
    fn next(self) -> Self;
    fn responder(&mut self) -> &mut dyn Component;
    fn tick(&mut self) {}
}

#[derive(Debug)]
pub struct Wizard<W: WizardStep> {
    state: Option<W>,
}

impl<W> Wizard<W>
where
    W: WizardStep,
{
    pub fn new(state: W) -> Self {
        Self { state: Some(state) }
    }
}

impl<W> Component for Wizard<W>
where
    W: WizardStep,
{
    fn render(
        &mut self,
        area: ratatui::prelude::Rect,
        buf: &mut ratatui::prelude::Buffer,
        focus_state: crate::new_tui::component::FocusState,
    ) {
        if let Some(responder) = self.state.as_mut().map(|s| s.responder()) {
            responder.render(area, buf, focus_state);
        }
    }

    fn handle(&mut self, event: crossterm::event::KeyEvent) -> bool {
        self.state
            .as_mut()
            .map(|s| s.responder().handle(event))
            .unwrap_or(false)
            || match (event.code, event.modifiers) {
                (KeyCode::Esc, KeyModifiers::NONE) => {
                    Message::PaneDismissModal.enqueue();
                    Message::AppDismissOverlay.enqueue();
                    true
                }
                (KeyCode::Enter, KeyModifiers::NONE) => {
                    self.state = self.state.take().map(|s| s.next());
                    true
                }
                _ => false,
            }
    }

    fn tick(&mut self) {
        if let Some(state) = &mut self.state {
            state.tick();
        }
    }
}

impl<State> Default for Wizard<State>
where
    State: Default + WizardStep,
{
    fn default() -> Self {
        Self::new(Default::default())
    }
}
