use std::sync::{
    LazyLock, Mutex,
    mpsc::{Receiver, Sender, channel},
};

use url::Url;

use crate::{
    AppResult,
    new_tui::{pane::TableDescription, popups::importers::Import},
    sql::Query,
};

static SHARED_CHANNEL: LazyLock<(Sender<Message>, Mutex<Receiver<Message>>)> =
    LazyLock::new(|| {
        let (send, recv) = channel();
        (send, Mutex::new(recv))
    });

#[derive(Debug)]
pub enum Message {
    AppDismissOverlay,
    AppShowAbout,
    AppShowCommandPicker,
    AppShowError(String),
    AppShowToast(String),
    AppShowThemeSelector,
    AppShowFpPrecisionPicker,
    AppShowSchema,
    AppShowImporter,
    AppShowArrowImporter,
    AppShowAvroImporter,
    AppShowCsvImporter,
    AppShowExcelImporter,
    AppShowFwfImporter,
    AppShowHtmlImporter,
    AppShowJsonImporter,
    AppShowJsonlImporter,
    AppShowLogfmtImporter,
    AppShowMarkdownImporter,
    AppShowParquetImporter,
    AppShowSqliteImporter,
    AppShowTsvImporter,
    AppDismissSchema,
    AppShowSqlQuery,
    AppDownloadTable(Url, Import),
    AppReloadConfig,
    TabsSelect(usize),
    TabsDismissSwitcher,
    TabsAddPane(Query, TableDescription),
    TabsCloseSelected,
    TabsRemove(usize),
    PaneEditInExternalEditor,
    PaneShowExporter,
    PaneShowAvroExporter,
    PaneShowCsvExporter,
    PaneShowJsonExporter,
    PaneShowJsonlExporter,
    PaneShowParquetExporter,
    PaneShowTsvExporter,
    PaneShowFuzzySearch,
    PaneShowInlineFilter,
    PaneShowInlineOrder,
    PaneShowHistogram(String, usize),
    PaneShowHistogramBuilder,
    PaneShowScatterPlot(String, String, Option<String>),
    PaneShowScatterPlotBuilder,
    PaneShowSearch,
    PaneDismissModal,
    PaneDismissSheet,
    PanePushQuery(Query, TableDescription),
    PanePopQuery,
    PaneTableSelect(usize),
    PaneShowInlineSelect,
    PaneShowTableRegisterer,
    PaneShowTableInfo,
    PaneShowColumnCaster,
    Quit,
}

impl Message {
    pub fn enqueue(self) {
        let _ = SHARED_CHANNEL.0.send(self);
    }
    pub fn dequeue() -> Option<Message> {
        SHARED_CHANNEL.1.try_lock().ok()?.try_recv().ok()?.into()
    }
}

pub trait UnwrapOrEnqueueError {
    fn unwrap_or_enqueue_error(&self) -> bool;
}

impl UnwrapOrEnqueueError for AppResult<()> {
    fn unwrap_or_enqueue_error(&self) -> bool {
        match self {
            Ok(_) => true,
            Err(err) => {
                Message::AppShowError(err.to_string()).enqueue();
                false
            }
        }
    }
}
