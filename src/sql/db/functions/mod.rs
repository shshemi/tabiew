mod html;
mod markdown;
mod read_arrow_ipc;
mod read_fwf;
mod read_logfmt;

use duckdb::Connection;

use crate::AppResult;

pub(super) fn register(conn: &Connection) -> AppResult<()> {
    conn.register_table_function::<read_arrow_ipc::ReadArrowIpc>("read_arrow_ipc")?;
    conn.register_table_function::<read_fwf::ReadFwf>("read_fwf")?;
    conn.register_table_function::<read_logfmt::ReadLogfmt>("read_logfmt")?;
    conn.register_table_function::<markdown::ReadMarkdown>("read_markdown")?;
    conn.register_table_function::<markdown::MarkdownTables>("markdown_tables")?;
    conn.register_table_function::<html::ReadHtml>("read_html")?;
    conn.register_table_function::<html::HtmlTables>("html_tables")?;
    Ok(())
}
