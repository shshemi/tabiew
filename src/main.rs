use clap::Parser;
use crossterm::event::KeyEventKind;
use serde_json::json;
use tabiew::{
    AppResult,
    args::{Args, CtlArgs, SubCommand},
    ctl::{self, shutdown_shared_ipc_channel},
    handler::{
        event::{Event, read_event},
        message::Message,
    },
    misc::{
        config, osc52::flush_osc52_buffer, unwrap_or_graceful_shutdown::UnwrapOrGracefulShutdown,
    },
    new_app::{App, loader},
    new_tui::{
        component::Component,
        tabs::Tabs,
        terminal::{draw, start_tui, stop_tui},
    },
    sql,
};

fn main() {
    let args = Args::parse();
    if let Some(SubCommand::Ctl(args)) = args.sub_command {
        let result = run_ctl(args);
        shutdown_shared_ipc_channel();
        if let Err(err) = result {
            eprintln!("{}", json!({ "error": format!("{err:#}") }));
            std::process::exit(1);
        }
        return;
    }

    config::init().unwrap_or_graceful_shutdown();
    let panes = loader::load(&args).unwrap_or_graceful_shutdown();

    start_tui().unwrap_or_graceful_shutdown();
    start_app(App::new(Tabs::new(panes))).unwrap_or_graceful_shutdown();
    let _ = stop_tui();
    shutdown_shared_ipc_channel();
    sql::clean_up();
}

fn run_ctl(args: CtlArgs) -> AppResult<()> {
    match args {
        CtlArgs::Ps => print_json(&ctl::ops::fetch_other_process()?)?,
        CtlArgs::Sql { pid, query } => print_json(&ctl::ops::send_sql_query(pid, query)?)?,
        CtlArgs::Schema { pid } => print_json(&ctl::ops::fetch_sql_backend(pid)?)?,
        CtlArgs::Tabs { pid } => print_json(&ctl::ops::fetch_tabs(pid)?)?,
        CtlArgs::TabSwitch { pid, tab_idx } => {
            print_json(&json!({ "tab_idx": ctl::ops::switch_tab(pid, tab_idx)? }))?
        }
        CtlArgs::Filter { pid, filter } => print_json(&ctl::ops::send_filter(pid, filter)?)?,
        CtlArgs::Select { pid, columns } => print_json(&ctl::ops::send_select(pid, columns)?)?,
        CtlArgs::Order { pid, order_by } => print_json(&ctl::ops::send_order(pid, order_by)?)?,
        CtlArgs::Export { args } => {
            print_json(&json!({ "path": ctl::ops::send_export(args.pid(), &args)? }))?
        }
        CtlArgs::RowSelect { pid, row_idx } => {
            print_json(&json!({ "row_idx": ctl::ops::select_row(pid, row_idx)? }))?
        }
        CtlArgs::Rows { pid, offset, count } => {
            print_json(&ctl::ops::fetch_rows(pid, offset, count)?.to_json()?)?
        }
        CtlArgs::RmTab { pid, tab_idx } => {
            print_json(&json!({ "removed_tab_idx": ctl::ops::remove_tab(pid, tab_idx)? }))?
        }
        CtlArgs::Import { args } => {
            print_json(&json!({ "tables": ctl::ops::send_import(args.pid(), &args)? }))?
        }
    }
    Ok(())
}

fn print_json(value: &impl serde::Serialize) -> AppResult<()> {
    println!("{}", serde_json::to_string_pretty(value)?);
    Ok(())
}

fn start_app(mut app: App) -> AppResult<()> {
    while app.running() {
        draw(&mut app)?;
        flush_osc52_buffer();

        match read_event()? {
            Event::Tick => app.tick(),
            Event::Key(event) => {
                if matches!(event.kind, KeyEventKind::Press | KeyEventKind::Repeat) {
                    app.handle(event);
                }
            }
            Event::Mouse(_)
            | Event::Resize(_, _)
            | Event::FocusGained
            | Event::FocusLost
            | Event::Paste(_) => {}
        }

        apply_queued_messages(&mut app);
        flush_osc52_buffer();
        apply_ipc_messages(&mut app);
    }
    Ok(())
}

fn apply_queued_messages(app: &mut App) {
    while let Some(message) = Message::dequeue() {
        app.update(&message);
    }
}

fn apply_ipc_messages(app: &mut App) {
    for message in ctl::Message::recv_iter() {
        apply_queued_messages(app);
        ctl::Reply::new(message).with_app(app).send();
    }
}
