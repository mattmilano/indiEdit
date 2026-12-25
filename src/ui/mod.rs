pub(crate) mod build_panel;
pub(crate) mod file_dialogs;
mod main_window;
mod box_picker;
mod window_boxes;
mod sidebar;
mod tabs;
mod terminal;
mod search;
mod preferences;
mod statusbar;
pub(crate) mod references;
pub(crate) mod symbol_search;
pub(crate) mod picker;
pub(crate) mod outline;
pub(crate) mod problems;
pub(crate) mod snippet_picker;
pub(crate) mod go_to_file;
pub(crate) mod project_dialog;
pub(crate) mod debug_panel;
pub(crate) mod language_picker;
pub(crate) mod shortcuts_page;
pub(crate) mod window_place;
#[cfg(test)]
pub(crate) mod test_support;
#[cfg(test)]
mod widget_tests;
#[cfg(test)]
mod lsp_tests;
#[cfg(test)]
mod project_tests;
#[cfg(test)]
mod macro_tests;
#[cfg(test)]
mod remote_tests;
#[cfg(test)]
mod cursor_tests;
#[cfg(test)]
mod debug_tests;
#[cfg(test)]
mod script_tests;
#[cfg(test)]
mod box_tests;

pub use main_window::MainWindow;
#[cfg(test)]
pub(crate) use main_window::remember_filter;
#[cfg(test)]
pub(crate) use search::find_in_files;
pub use sidebar::Sidebar;
pub use tabs::TabView;
pub use terminal::TerminalPanel;
pub use search::{SearchBar, SearchDialog};
pub use preferences::PreferencesDialog;
pub use statusbar::StatusBar;
