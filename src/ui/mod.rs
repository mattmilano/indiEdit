pub(crate) mod build_panel;
mod main_window;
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
#[cfg(test)]
pub(crate) mod test_support;
#[cfg(test)]
mod widget_tests;
#[cfg(test)]
mod lsp_tests;

pub use main_window::MainWindow;
pub use sidebar::Sidebar;
pub use tabs::TabView;
pub use terminal::TerminalPanel;
pub use search::{SearchBar, SearchDialog};
pub use preferences::PreferencesDialog;
pub use statusbar::StatusBar;
