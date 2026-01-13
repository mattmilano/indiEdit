mod app;
mod config;
mod editor;
mod ui;
mod utils;

use app::IndiTextApp;
use gtk4::prelude::*;
use gtk4::glib;

const APP_ID: &str = "com.indomitusgroup.inditext";

fn main() -> glib::ExitCode {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("warn")).init();

    let app = IndiTextApp::new(APP_ID);
    app.run()
}
