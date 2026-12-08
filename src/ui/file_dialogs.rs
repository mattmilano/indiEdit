//! What indiEdit's file dialogs start with: the folder a file was last
//! opened from, and hidden files shown or not as the user last left them.
//!
//! A file chooser started in a hidden folder (inside `~/.config`, say) may
//! show hidden files by itself, and then keeps that as the user's choice
//! for every dialog after. So indiEdit doesn't start a dialog in a hidden
//! folder unless a file was opened from there, puts the user's own choice
//! back before each dialog, and takes the dialog's as the user's only after
//! one that started somewhere ordinary.

use crate::config::Settings;
use gtk4::gio;
use gtk4::glib;
use gtk4::prelude::*;
use std::path::{Component, Path, PathBuf};

/// The settings of GTK 4's file chooser (indiEdit's own dialogs) and of GTK
/// 3's (the desktop portal's, on desktops that show their own).
const CHOOSERS: [&str; 2] = ["org.gtk.gtk4.Settings.FileChooser", "org.gtk.Settings.FileChooser"];

/// Whether `path` is in a hidden folder (or is one): any part of it starts
/// with a dot.
pub fn is_hidden(path: &Path) -> bool {
    path.components().any(|c| matches!(c, Component::Normal(name) if name.to_string_lossy().starts_with('.')))
}

/// The file choosers' settings that this desktop has.
fn chooser_settings() -> Vec<gio::Settings> {
    let Some(source) = gio::SettingsSchemaSource::default() else { return Vec::new() };
    CHOOSERS
        .iter()
        .filter(|id| source.lookup(id, true).is_some_and(|schema| schema.has_key("show-hidden")))
        .map(|id| settings_for(id))
        .collect()
}

#[cfg(not(test))]
fn settings_for(id: &str) -> gio::Settings {
    gio::Settings::new(id)
}

/// Tests keep to settings of their own, never the desktop's.
#[cfg(test)]
fn settings_for(id: &str) -> gio::Settings {
    thread_local! {
        static BACKEND: gio::SettingsBackend = gio::memory_settings_backend_new();
    }
    BACKEND.with(|backend| gio::Settings::with_backend(id, backend))
}

/// Whether the file choosers show hidden files now, for tests.
#[cfg(test)]
pub fn choosers_show_hidden() -> Vec<bool> {
    chooser_settings().iter().map(|s| s.boolean("show-hidden")).collect()
}

/// Set the file choosers' "show hidden files", as a chooser would, for tests.
#[cfg(test)]
pub fn set_choosers_show_hidden(show: bool) {
    for settings in chooser_settings() {
        let _ = settings.set_boolean("show-hidden", show);
    }
}

/// Before a file dialog opens: hidden files shown, or not, as the user last
/// had them.
pub fn before() {
    let show = Settings::load().file_dialog_show_hidden;
    for settings in chooser_settings() {
        if settings.is_writable("show-hidden") && settings.boolean("show-hidden") != show {
            let _ = settings.set_boolean("show-hidden", show);
        }
    }
    // Where the portal's chooser, in another program, reads them.
    gio::Settings::sync();
}

/// After a file dialog that started in `start` has closed: whether it showed
/// hidden files is the user's choice from now on (Ctrl+H in it changes it),
/// unless it started in a hidden folder, where the chooser may have chosen.
pub fn after(start: Option<&Path>) {
    if start.is_some_and(is_hidden) {
        return;
    }
    // The chooser keeps its settings as it goes, which may be a moment after
    // it answers.
    glib::timeout_add_local_once(std::time::Duration::from_millis(400), take_choice);
}

fn take_choice() {
    let remembered = Settings::load().file_dialog_show_hidden;
    if chooser_settings().iter().any(|s| s.boolean("show-hidden") != remembered) {
        let mut settings = Settings::load();
        settings.file_dialog_show_hidden = !remembered;
        if let Err(e) = settings.save() {
            log::warn!("Could not save the settings: {}", e);
        }
    }
}

/// Take the dialog's choice now, for tests (rather than a moment after).
#[cfg(test)]
pub fn after_now(start: Option<&Path>) {
    if !start.is_some_and(is_hidden) {
        take_choice();
    }
}

/// Remember the folder `file` was opened from, for the next Open dialog.
pub fn remember_open_folder(file: &Path) {
    let Some(folder) = file.parent() else { return };
    let mut settings = Settings::load();
    if settings.last_open_folder.as_deref() == Some(folder) {
        return;
    }
    settings.last_open_folder = Some(folder.to_path_buf());
    if let Err(e) = settings.save() {
        log::warn!("Could not save the settings: {}", e);
    }
}

/// The folder a file was last opened from with the Open dialog, while it's
/// still there.
pub fn last_open_folder() -> Option<PathBuf> {
    Settings::load().last_open_folder.filter(|folder| folder.is_dir())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hidden_folders() {
        assert!(is_hidden(Path::new("/home/me/.config/indiedit/plugins")));
        assert!(is_hidden(Path::new("/home/me/.local")));
        assert!(!is_hidden(Path::new("/home/me/Documents/Articles")));
        assert!(!is_hidden(Path::new("/home/me/my.notes")));
        assert!(!is_hidden(Path::new("/")));
    }
}
