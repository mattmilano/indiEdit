mod app;
mod config;
mod debug;
mod scripts;
mod editor;
mod execution;
mod lsp;
mod ui;
mod updates;
mod utils;

use app::IndiEditApp;
use gtk4::prelude::*;
use gtk4::glib;

const APP_ID: &str = "com.indomitusgroup.indiedit";

fn main() -> glib::ExitCode {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("warn")).init();

    execution::host::link_styles();
    let app = IndiEditApp::new(APP_ID);
    app.run()
}
