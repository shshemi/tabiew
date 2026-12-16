use ratatui::{
    buffer::Buffer,
    layout::Rect,
    widgets::{Block, Gauge, Paragraph, Widget},
};
use url::Url;

use crate::{
    AppResult,
    handler::message::Message,
    misc::config::theme,
    net::remote_file::{DownloadedFile, RemoteFile},
    new_tui::{
        app_default::{AppDefault, AppTitle},
        component::{Component, FocusState},
        popups::importers::{Import, import_job::ImportJob},
    },
};

#[derive(Debug)]
pub struct DownloadNotification {
    title: String,
    import: Import,
    state: State,
}

#[derive(Debug)]
enum State {
    Downloading(RemoteFile),
    Importing(DownloadedFile, ImportJob),
    Finished,
}

impl DownloadNotification {
    pub fn new(url: Url, import: Import) -> Self {
        Self {
            title: url.to_string(),
            import,
            state: State::Downloading(RemoteFile::new(url)),
        }
    }

    pub fn is_running(&self) -> bool {
        match self.state {
            State::Downloading(_) | State::Importing(..) => true,
            State::Finished => false,
        }
    }

    fn advance(&mut self) -> AppResult<()> {
        match std::mem::replace(&mut self.state, State::Finished) {
            State::Downloading(mut remote) => {
                self.state = match remote.poll() {
                    Some(file) => {
                        let file = file?;
                        let job = ImportJob::new(&self.import, file.path(), self.title.clone());
                        State::Importing(file, job)
                    }
                    None => State::Downloading(remote),
                };
            }
            State::Importing(file, mut job) => match job.poll() {
                Some(imported) => {
                    imported?.open()?;
                    if self.import.attaches_file() {
                        file.keep();
                    }
                }
                None => self.state = State::Importing(file, job),
            },
            State::Finished => {}
        }
        Ok(())
    }
}

impl Component for DownloadNotification {
    fn render(&mut self, area: Rect, buf: &mut Buffer, _focus_state: FocusState) {
        let block = Block::app_default().app_title(self.title.as_str());
        let message = match &self.state {
            State::Downloading(remote) => match remote.percent() {
                Some(percent) => {
                    Gauge::default()
                        .block(block)
                        .gauge_style(theme().block())
                        .percent(percent)
                        .render(area, buf);
                    return;
                }
                None => "Downloading…",
            },
            State::Importing(..) | State::Finished => "Importing…",
        };
        Paragraph::new(message).block(block).render(area, buf);
    }

    fn tick(&mut self) {
        if let Err(err) = self.advance() {
            Message::AppShowError(err.to_string()).enqueue();
        }
    }
}
