//! Keyboard shortcuts: indiEdit's own, those scripts and plugins ask for,
//! and the user's changes to them (Preferences ▸ Shortcuts), which are kept
//! in `shortcuts.toml` in the configuration folder. Shortcuts are written
//! as GTK writes them: `<Control><Shift>p`, `F5`.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

/// Every action's shortcuts, before the user changes any.
pub const DEFAULTS: &[(&str, &[&str])] = &[
    ("app.quit", &["<Control>q"]),
    ("app.new-window", &["<Control><Shift>n"]),
    ("app.preferences", &["<Control>comma"]),
    ("win.new-file", &["<Control>n"]),
    ("win.open-file", &["<Control>o"]),
    ("win.save-file", &["<Control>s"]),
    ("win.save-file-as", &["<Control><Shift>s"]),
    ("win.print", &["<Control>p"]),
    ("win.close-tab", &["<Control>w"]),
    ("win.find", &["<Control>f"]),
    ("win.find-replace", &["<Control>h"]),
    ("win.find-next", &["F3"]),
    ("win.find-previous", &["<Shift>F3"]),
    ("win.find-in-files", &["<Control><Shift>f"]),
    ("win.replace-in-files", &["<Control><Shift>h"]),
    ("win.show-completions", &["<Control>space"]),
    ("win.signature-help", &["<Control><Shift>space"]),
    ("win.quick-fix", &["<Control>period"]),
    ("win.show-problems", &["<Control><Shift>m"]),
    ("win.spell-check", &["<Shift>F7"]),
    ("win.insert-snippet", &["<Control><Shift>j"]),
    ("win.go-to-file", &["<Control>e"]),
    ("win.open-location", &["<Control>l"]),
    ("win.add-cursor-above", &["<Shift><Alt>Up"]),
    ("win.add-cursor-below", &["<Shift><Alt>Down"]),
    ("win.add-next-occurrence", &["<Alt>j"]),
    ("win.select-all-occurrences", &["<Shift><Alt>j"]),
    ("win.split-selection-into-lines", &["<Shift><Alt>i"]),
    ("win.record-macro", &["<Control><Alt>r"]),
    ("win.play-macro", &["<Control><Alt>k"]),
    ("win.command-palette", &["<Control><Shift>p"]),
    ("win.workspace-symbols", &["<Control>t"]),
    ("win.go-to-definition", &["F12"]),
    ("win.find-references", &["<Shift>F12"]),
    ("win.go-back", &["<Alt>Left"]),
    ("win.rename-symbol", &["<Control><Shift>r"]),
    ("win.format-document", &["<Control><Shift>i"]),
    ("win.goto-line", &["<Control>g"]),
    ("win.toggle-sidebar", &["F9"]),
    ("win.toggle-terminal", &["F4"]),
    ("win.split-horizontal", &["<Control><Alt>Right"]),
    ("win.split-vertical", &["<Control><Alt>Down"]),
    ("win.unsplit", &["<Control><Alt>u"]),
    ("win.focus-other-pane", &["<Control><Alt>o"]),
    ("win.move-to-other-pane", &["<Control><Alt>m"]),
    ("win.next-tab", &["<Control>Page_Down"]),
    ("win.prev-tab", &["<Control>Page_Up"]),
    ("win.undo", &["<Control>z"]),
    ("win.redo", &["<Control><Shift>z"]),
    ("win.cut", &["<Control>x"]),
    ("win.copy", &["<Control>c"]),
    ("win.copy-rich-text", &["<Control><Shift>c"]),
    ("win.paste", &["<Control>v"]),
    ("win.select-all", &["<Control>a"]),
    ("win.duplicate-line", &["<Control>d"]),
    ("win.delete-line", &["<Control><Shift>k"]),
    ("win.move-line-up", &["<Alt>Up"]),
    ("win.move-line-down", &["<Alt>Down"]),
    ("win.toggle-comment", &["<Control>slash"]),
    // Not Tab: as an application shortcut it took Tab away from every
    // text field in the window, and indented whole lines instead of
    // typing a tab at the cursor. GtkSourceView handles Tab itself.
    ("win.indent", &["<Control>bracketright"]),
    ("win.unindent", &["<Control>bracketleft"]),
    ("win.zoom-in", &["<Control>plus", "<Control>equal"]),
    ("win.zoom-out", &["<Control>minus"]),
    ("win.zoom-reset", &["<Control>0"]),

    // Text transformations. Case changes get Control+Shift; the option
    // dialogs and less frequent cleanups get Control+Alt.
    // UPPERCASE has none: Ctrl+Shift+U, the obvious one, types characters
    // by number (see RESERVED).
    ("win.text-lowercase", &["<Control><Shift>l"]),
    ("win.text-title-case", &["<Control><Shift>t"]),
    ("win.text-sort-dialog", &["<Control><Alt>s"]),
    ("win.text-process-lines", &["<Control><Alt>p"]),
    ("win.text-columns", &["<Control><Alt>c"]),
    ("win.text-factory", &["<Control><Alt>t"]),
    ("win.text-trim-trailing", &["<Control><Alt>w"]),
    ("win.text-hard-wrap", &["<Control><Alt>q"]),

    // Navigation and folding.
    ("win.goto-symbol", &["<Control><Shift>o"]),
    ("win.fold-current", &["<Control><Shift>bracketleft"]),
    ("win.unfold-all", &["<Control><Shift>bracketright"]),

    // Search and compare.
    ("win.find-differences", &["<Control><Shift>d"]),

    // Build and run, as in VS Code.
    ("win.build", &["<Control><Shift>b"]),
    ("win.run", &["F5"]),
    ("win.debug-start", &["F6"]),
    ("win.debug-stop", &["<Shift>F6"]),
    ("win.debug-step-over", &["F10"]),
    ("win.debug-step-in", &["F11"]),
    ("win.debug-step-out", &["<Shift>F11"]),
    ("win.toggle-breakpoint", &["<Control>F9"]),
    ("win.stop", &["<Shift>F5"]),
    ("win.next-error", &["F8"]),
    ("win.previous-error", &["<Shift>F8"]),

    // Bookmarks, on the F2 keys as in Visual Studio and Notepad++.
    ("win.toggle-bookmark", &["<Control>F2"]),
    ("win.next-bookmark", &["F2"]),
    ("win.previous-bookmark", &["<Shift>F2"]),

    // Preview joins the F4/F9 panel-toggle family.
    ("win.toggle-preview", &["F7"]),
    // Focus mode (F for focus; F11, full screen elsewhere, steps in when debugging).
    ("win.focus-mode", &["<Control><Alt>f"]),

    // Markup (web authoring).
    ("win.markup-bold", &["<Control>b"]),
    ("win.markup-italic", &["<Control>i"]),
    ("win.markup-anchor", &["<Control>k"]),
    ("win.markup-close-tag", &["<Control><Shift>period"]),
    ("win.markup-entities", &["<Control><Shift>e"]),
];

thread_local! {
    /// Shortcuts the scripts and plugins ask for, by their command's action.
    static REQUESTED: RefCell<BTreeMap<String, Vec<String>>> = RefCell::new(BTreeMap::new());
}

/// Give the scripts' and plugins' shortcuts (replacing those given before).
pub fn set_requested(requested: BTreeMap<String, Vec<String>>) {
    REQUESTED.with(|r| *r.borrow_mut() = requested);
}

/// Keys that type rather than command, which no command may take, with why.
/// A shortcut is seen before the text does, so given to a command it would
/// never reach the input method.
pub const RESERVED: &[(&str, &str)] = &[(
    "<Control><Shift>u",
    "Ctrl+Shift+U types a character by its number (Ctrl+Shift+U, 2014, Space types \u{2014}), so it stays free for that.",
)];

/// Why `accel` can't be a shortcut, if it's one of the [`RESERVED`] keys.
pub fn reserved(accel: &str) -> Option<&'static str> {
    RESERVED.iter().find(|(keys, _)| same_keys(keys, accel)).map(|(_, why)| *why)
}

/// An action's shortcuts before the user changes them.
pub fn default_for(action: &str) -> Vec<String> {
    if let Some((_, accels)) = DEFAULTS.iter().find(|(name, _)| *name == action) {
        return accels.iter().map(|a| a.to_string()).collect();
    }
    REQUESTED.with(|r| r.borrow().get(action).cloned().unwrap_or_default())
}

/// The modifiers and key of a shortcut, in a form two ways of writing the
/// same shortcut share (`<Shift><Control>P` and `<Control><Shift>p`).
fn keys(accel: &str) -> Option<(BTreeSet<&'static str>, String)> {
    let mut mods = BTreeSet::new();
    let mut rest = accel.trim();
    while let Some(after) = rest.strip_prefix('<') {
        let (name, tail) = after.split_once('>')?;
        mods.insert(match name.to_ascii_lowercase().as_str() {
            "control" | "ctrl" | "ctl" | "primary" => "control",
            "shift" | "shft" => "shift",
            "alt" | "mod1" => "alt",
            "super" => "super",
            "hyper" => "hyper",
            "meta" => "meta",
            _ => return None,
        });
        rest = tail;
    }
    (!rest.is_empty()).then(|| (mods, rest.to_lowercase()))
}

/// Whether `a` and `b` are the same keys.
pub fn same_keys(a: &str, b: &str) -> bool {
    match (keys(a), keys(b)) {
        (Some(a), Some(b)) => a == b,
        _ => false,
    }
}

/// The user's shortcuts: each action they changed, with the shortcuts it has
/// now (none, if they took its shortcut away).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Shortcuts {
    changed: BTreeMap<String, Vec<String>>,
}

const HEADER: &str = "\
# Keyboard shortcuts changed from indiEdit's own, written by Preferences >
# Shortcuts. Each command's shortcuts replace its usual ones; an empty list
# takes them away. Shortcuts are written as GTK writes them, such as
# \"<Control><Shift>p\" or \"F5\".

";

impl Shortcuts {
    fn path() -> PathBuf {
        crate::config::Settings::config_dir().join("shortcuts.toml")
    }

    /// The user's shortcuts, or none changed when there is no file (or it
    /// cannot be read).
    pub fn load() -> Self {
        let Ok(text) = std::fs::read_to_string(Self::path()) else { return Self::default() };
        match toml::from_str::<BTreeMap<String, Vec<String>>>(&text) {
            Ok(changed) => Shortcuts { changed },
            Err(e) => {
                log::warn!("Ignoring {}: {}", Self::path().display(), e);
                Self::default()
            }
        }
    }

    pub fn save(&self) -> std::io::Result<()> {
        let path = Self::path();
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let text = toml::to_string(&self.changed).map_err(std::io::Error::other)?;
        super::write_file(&path, &format!("{}{}", HEADER, text))
    }

    /// The shortcuts `action` has: those the user gave it before its usual
    /// ones, if it keeps any, as a menu shows only a command's first. Never a
    /// [`RESERVED`] key, whoever asked for it: a plugin, or a list saved when
    /// UPPERCASE still had Ctrl+Shift+U.
    pub fn for_action(&self, action: &str) -> Vec<String> {
        let usual = default_for(action);
        let accels: Vec<String> = match self.changed.get(action) {
            None => usual,
            Some(changed) => {
                let (kept, own): (Vec<String>, Vec<String>) =
                    changed.iter().cloned().partition(|a| usual.iter().any(|u| same_keys(u, a)));
                own.into_iter().chain(kept).collect()
            }
        };
        accels.into_iter().filter(|a| reserved(a).is_none()).collect()
    }

    /// Whether the user changed `action`'s shortcuts.
    pub fn is_changed(&self, action: &str) -> bool {
        self.changed.contains_key(action)
    }

    /// Give `action` the shortcuts `accels` (none takes its shortcuts away).
    pub fn set(&mut self, action: &str, accels: Vec<String>) {
        if accels == default_for(action) {
            self.changed.remove(action);
        } else {
            self.changed.insert(action.to_string(), accels);
        }
    }

    /// Give `action` its usual shortcuts back.
    pub fn reset(&mut self, action: &str) {
        self.changed.remove(action);
    }

    pub fn reset_all(&mut self) {
        self.changed.clear();
    }

    /// Every action with shortcuts, or whose shortcuts the user changed, and
    /// its shortcuts.
    pub fn all(&self) -> Vec<(String, Vec<String>)> {
        let mut actions: BTreeSet<String> = DEFAULTS.iter().map(|(name, _)| name.to_string()).collect();
        REQUESTED.with(|r| actions.extend(r.borrow().keys().cloned()));
        actions.extend(self.changed.keys().cloned());
        actions.into_iter().map(|action| {
            let accels = self.for_action(&action);
            (action, accels)
        }).collect()
    }

    /// The actions other than `except` that `accel` is a shortcut of.
    pub fn users_of(&self, accel: &str, except: &str) -> Vec<String> {
        self.all()
            .into_iter()
            .filter(|(action, accels)| action != except && accels.iter().any(|a| same_keys(a, accel)))
            .map(|(action, _)| action)
            .collect()
    }

    /// Take `accel` from `action`, keeping its other shortcuts.
    pub fn take_from(&mut self, action: &str, accel: &str) {
        let kept = self.for_action(action).into_iter().filter(|a| !same_keys(a, accel)).collect();
        self.set(action, kept);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_same_keys_written_differently() {
        assert!(same_keys("<Control><Shift>p", "<Shift><Control>P"));
        assert!(same_keys("<Primary>s", "<Control>s"));
        assert!(same_keys("<Ctrl><Alt>Down", "<Control><Mod1>down"));
        assert!(same_keys("F5", "F5"));
        assert!(!same_keys("<Control>s", "<Control><Shift>s"));
        assert!(!same_keys("<Control>plus", "<Control>equal"));
        assert!(!same_keys("<Bogus>x", "<Bogus>x"));
        assert!(!same_keys("<Control>", "<Control>"));
    }

    #[test]
    fn no_default_is_given_twice() {
        let mut seen: Vec<&str> = Vec::new();
        for (action, accels) in DEFAULTS {
            assert!(action.starts_with("win.") || action.starts_with("app."), "{action}");
            for accel in *accels {
                assert!(keys(accel).is_some(), "{action}: {accel}");
                assert!(!seen.iter().any(|s| same_keys(s, accel)), "{accel} is given twice");
                seen.push(accel);
            }
        }
        assert_eq!(DEFAULTS.iter().filter(|(a, _)| *a == "win.save-file").count(), 1);
    }

    #[test]
    fn keys_that_type_are_no_ones_shortcut() {
        assert!(reserved("<Control><Shift>u").is_some());
        assert!(reserved("<Shift><Control>U").is_some(), "however it's written");
        assert!(reserved("<Control>u").is_none());
        assert!(reserved("<Control><Alt><Shift>u").is_none());
        // Not a default...
        for (action, accels) in DEFAULTS {
            for accel in *accels {
                assert!(reserved(accel).is_none(), "{action} has {accel}");
            }
        }
        let mut shortcuts = Shortcuts::default();
        assert_eq!(shortcuts.users_of("<Control><Shift>u", ""), Vec::<String>::new());
        // ...nor kept from a list saved when UPPERCASE still had it, though
        // the shortcut added beside it is...
        shortcuts.changed.insert("win.text-uppercase".into(), vec!["<Control><Shift>u".into(), "<Control><Alt><Shift>u".into()]);
        assert_eq!(shortcuts.for_action("win.text-uppercase"), ["<Control><Alt><Shift>u"]);
        assert_eq!(shortcuts.users_of("<Shift><Control>u", ""), Vec::<String>::new());
        // ...nor a plugin's.
        set_requested(BTreeMap::from([("win.script-0".to_string(), vec!["<Control><Shift>u".to_string(), "F9".to_string()])]));
        assert_eq!(Shortcuts::default().for_action("win.script-0"), ["F9"]);
        set_requested(BTreeMap::new());
    }

    #[test]
    fn changes_are_kept_apart_from_the_defaults() {
        let mut shortcuts = Shortcuts::default();
        assert_eq!(shortcuts.for_action("win.save-file"), ["<Control>s"]);
        assert_eq!(shortcuts.users_of("<Control>d", ""), ["win.duplicate-line"]);

        // Ctrl+D moved from Duplicate Line to Save.
        shortcuts.take_from("win.duplicate-line", "<Control>d");
        shortcuts.set("win.save-file", vec!["<Control>d".into()]);
        assert_eq!(shortcuts.for_action("win.duplicate-line"), Vec::<String>::new());
        assert!(shortcuts.is_changed("win.duplicate-line"));
        assert_eq!(shortcuts.users_of("<Control>d", "win.save-file"), Vec::<String>::new());
        assert_eq!(shortcuts.users_of("<Control>s", ""), Vec::<String>::new());
        // A command without one by default can be given one.
        shortcuts.set("win.encoding::utf-8", vec!["<Control><Alt>8".into()]);
        assert!(shortcuts.all().contains(&("win.encoding::utf-8".to_string(), vec!["<Control><Alt>8".to_string()])));
        assert!(shortcuts.all().contains(&("win.duplicate-line".to_string(), vec![])));

        // Setting the usual shortcut again is no change.
        shortcuts.set("win.duplicate-line", vec!["<Control>d".into()]);
        assert!(!shortcuts.is_changed("win.duplicate-line"));
        shortcuts.reset("win.save-file");
        assert_eq!(shortcuts.for_action("win.save-file"), ["<Control>s"]);
        shortcuts.reset_all();
        assert_eq!(shortcuts, Shortcuts::default());
    }

    #[test]
    fn own_shortcuts_come_first() {
        // Ctrl+Y added to Redo's usual one: it is the one menus show.
        let mut shortcuts = Shortcuts::default();
        shortcuts.set("win.redo", vec!["<Control><Shift>z".into(), "<Control>y".into()]);
        assert_eq!(shortcuts.for_action("win.redo"), ["<Control>y", "<Control><Shift>z"]);
        assert!(shortcuts.all().contains(&("win.redo".to_string(), vec!["<Control>y".into(), "<Control><Shift>z".into()])));
        // Several of the user's own keep their order.
        shortcuts.set("win.save-file", vec!["<Control>d".into(), "<Control><Alt>F11".into()]);
        assert_eq!(shortcuts.for_action("win.save-file"), ["<Control>d", "<Control><Alt>F11"]);
    }

    #[test]
    fn scripts_shortcuts_are_their_defaults() {
        let mut requested = BTreeMap::new();
        requested.insert("win.run-script('sort.sh')".to_string(), vec!["<Control><Alt>o".to_string()]);
        set_requested(requested);
        let mut shortcuts = Shortcuts::default();
        assert_eq!(shortcuts.for_action("win.run-script('sort.sh')"), ["<Control><Alt>o"]);
        shortcuts.set("win.run-script('sort.sh')", vec![]);
        assert!(shortcuts.is_changed("win.run-script('sort.sh')"));
        set_requested(BTreeMap::new());
        assert_eq!(default_for("win.run-script('sort.sh')"), Vec::<String>::new());
    }

    #[test]
    fn the_file_holds_only_the_changes() {
        let mut shortcuts = Shortcuts::default();
        shortcuts.set("win.save-file", vec!["<Control><Alt>s".into()]);
        shortcuts.set("win.duplicate-line", vec![]);
        let text = toml::to_string(&shortcuts.changed).unwrap();
        let read: BTreeMap<String, Vec<String>> = toml::from_str(&format!("{}{}", HEADER, text)).unwrap();
        assert_eq!(read.len(), 2);
        assert_eq!(read["win.save-file"], ["<Control><Alt>s"]);
        assert!(read["win.duplicate-line"].is_empty());
    }
}
