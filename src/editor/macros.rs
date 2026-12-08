//! Macros: record what is typed and done in a document, then play it back,
//! once, a number of times, or down to the end of the document.
//!
//! GTK cannot replay key presses, so a macro is a list of steps it can carry
//! out: text typed (closing brackets as typing does), text inserted as it
//! is (from an input method), editing and movement keys (Return, Tab,
//! Backspace, arrows with Shift and Ctrl...), and editing commands from the
//! menus (Toggle Comment, Duplicate Line, Text and Markup commands...).
//! Saved macros are kept in `macros.toml` in the configuration folder.

use super::EditorView;
use gtk4::prelude::*;
use sourceview5::prelude::*;
use std::future::Future;
use serde::{Deserialize, Serialize};
use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Step {
    /// Typed, as from the keyboard: brackets and quotes close themselves.
    Type {
        #[serde(rename = "type")]
        typed: String,
    },
    /// Inserted as it is.
    Text { text: String },
    /// An editing or movement key, such as "Return" or "Ctrl+Shift+Left".
    Key { key: String },
    /// A command from the menus, by its action name, with its parameter in
    /// GVariant text form if it has one.
    Action {
        action: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        parameter: Option<String>,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Macro {
    pub name: String,
    #[serde(default)]
    pub steps: Vec<Step>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Library {
    #[serde(default, rename = "macro")]
    pub macros: Vec<Macro>,
}

const HEADER: &str = "\
# indiEdit macros. Record one with Edit > Macros > Record Macro, then save it
# with Save Macro; saving this file puts changes to use at once.
#
# A macro's steps run in order:
#   { type = \"text\" }        typed, as from the keyboard
#   { text = \"text\" }        inserted as it is
#   { key = \"Ctrl+Left\" }    Return, Tab, Shift+Tab, Backspace, Delete, Left,
#                            Right, Up, Down, Home, End, PageUp, PageDown, with
#                            Shift (to select) and Ctrl (by word, or to the
#                            start or end of the document)
#   { action = \"toggle-comment\" }   a command from the Edit, Text or Markup
#                            menus

";

/// `text` as a TOML string on one line.
fn quote(text: &str) -> String {
    let mut out = String::from("\"");
    for c in text.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            '\r' => out.push_str("\\r"),
            c if c.is_control() => out.push_str(&format!("\\u{:04X}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

impl Library {
    pub fn load(path: &Path) -> Result<Library, String> {
        match std::fs::read_to_string(path) {
            Ok(text) => toml::from_str(&text).map_err(|e| e.message().to_string()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Library::default()),
            Err(e) => Err(e.to_string()),
        }
    }

    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        crate::config::write_file(path, &self.to_toml())
    }

    /// The file's text: each step on a line of its own, as the header
    /// shows them.
    pub fn to_toml(&self) -> String {
        let mut out = String::from(HEADER);
        for saved in &self.macros {
            out.push_str(&format!("[[macro]]\nname = {}\nsteps = [\n", quote(&saved.name)));
            for step in &saved.steps {
                let fields = match step {
                    Step::Type { typed } => format!("type = {}", quote(typed)),
                    Step::Text { text } => format!("text = {}", quote(text)),
                    Step::Key { key } => format!("key = {}", quote(key)),
                    Step::Action { action, parameter: None } => format!("action = {}", quote(action)),
                    Step::Action { action, parameter: Some(parameter) } => {
                        format!("action = {}, parameter = {}", quote(action), quote(parameter))
                    }
                };
                out.push_str(&format!("    {{ {} }},\n", fields));
            }
            out.push_str("]\n\n");
        }
        out
    }

    /// Add `steps` as `name`, in place of a macro of that name.
    pub fn put(&mut self, name: &str, steps: Vec<Step>) {
        match self.macros.iter_mut().find(|m| m.name == name) {
            Some(existing) => existing.steps = steps,
            None => self.macros.push(Macro { name: name.to_string(), steps }),
        }
    }

    pub fn get(&self, name: &str) -> Option<&Macro> {
        self.macros.iter().find(|m| m.name == name)
    }
}

thread_local! {
    static LIBRARY_PATH: RefCell<PathBuf> = RefCell::new(crate::config::Settings::config_dir().join("macros.toml"));
}

pub fn library_path() -> PathBuf {
    LIBRARY_PATH.with(|p| p.borrow().clone())
}

/// Keep macros in `path` instead (for tests).
#[cfg(test)]
pub fn use_library_path(path: PathBuf) {
    LIBRARY_PATH.with(|p| p.replace(path));
}

/// The saved macros (none if the file cannot be read).
pub fn library() -> Library {
    Library::load(&library_path()).unwrap_or_else(|e| {
        log::warn!("Ignoring the macros file: {}", e);
        Library::default()
    })
}

// ------------------------------------------------------------ recording --

/// Which editing commands (window actions) a macro records: those that
/// change or move in the document without asking anything.
pub fn records_action(name: &str) -> bool {
    const EDITING: &[&str] = &[
        "undo",
        "redo",
        "cut",
        "copy",
        "paste",
        "select-all",
        "duplicate-line",
        "delete-line",
        "move-line-up",
        "move-line-down",
        "toggle-comment",
        "indent",
        "unindent",
        "toggle-bookmark",
        "next-bookmark",
        "previous-bookmark",
        "fold-current",
        "unfold-all",
    ];
    const ASKING: &[&str] = &[
        "text-sort-dialog",
        "text-process-lines",
        "text-columns",
        "text-factory",
        "text-prefix-suffix",
        "markup-entities",
    ];
    EDITING.contains(&name)
        || ((name.starts_with("text-") || name.starts_with("markup-")) && !ASKING.contains(&name))
}

thread_local! {
    static RECORDING: Cell<bool> = const { Cell::new(false) };
    static PLAYING: Cell<bool> = const { Cell::new(false) };
    static STEPS: RefCell<Vec<Step>> = const { RefCell::new(Vec::new()) };
    static LAST: RefCell<Vec<Step>> = const { RefCell::new(Vec::new()) };
}

pub fn is_recording() -> bool {
    RECORDING.with(Cell::get)
}

pub fn is_playing() -> bool {
    PLAYING.with(Cell::get)
}

pub fn start_recording() {
    STEPS.with(|s| s.borrow_mut().clear());
    RECORDING.with(|r| r.set(true));
}

/// Stop recording; what was recorded becomes the macro Play Macro plays
/// (unless it is empty). Returns it.
pub fn stop_recording() -> Vec<Step> {
    RECORDING.with(|r| r.set(false));
    let steps = STEPS.with(|s| std::mem::take(&mut *s.borrow_mut()));
    if !steps.is_empty() {
        LAST.with(|l| l.replace(steps.clone()));
    }
    steps
}

/// The macro recorded last.
pub fn last() -> Vec<Step> {
    LAST.with(|l| l.borrow().clone())
}

#[cfg(test)]
pub fn set_last(steps: Vec<Step>) {
    LAST.with(|l| l.replace(steps));
}

/// Note `step`, while recording (and not playing a macro back).
pub fn record(step: Step) {
    if !is_recording() || is_playing() {
        return;
    }
    STEPS.with(|steps| {
        let mut steps = steps.borrow_mut();
        // Typing goes into one step until something else happens.
        match (steps.last_mut(), &step) {
            (Some(Step::Type { typed }), Step::Type { typed: more }) => typed.push_str(more),
            (Some(Step::Text { text }), Step::Text { text: more }) => text.push_str(more),
            _ => steps.push(step),
        }
    });
}

/// The name of an editing or movement key, as a macro step writes it, or
/// none for other keys.
pub fn key_name(key: gtk4::gdk::Key, state: gtk4::gdk::ModifierType) -> Option<String> {
    use gtk4::gdk::{Key, ModifierType};
    let base = match key {
        Key::Return | Key::KP_Enter | Key::ISO_Enter => "Return",
        Key::Tab | Key::KP_Tab => "Tab",
        Key::ISO_Left_Tab => "Shift+Tab",
        Key::BackSpace => "Backspace",
        Key::Delete | Key::KP_Delete => "Delete",
        Key::Left | Key::KP_Left => "Left",
        Key::Right | Key::KP_Right => "Right",
        Key::Up | Key::KP_Up => "Up",
        Key::Down | Key::KP_Down => "Down",
        Key::Home | Key::KP_Home => "Home",
        Key::End | Key::KP_End => "End",
        Key::Page_Up | Key::KP_Page_Up => "PageUp",
        Key::Page_Down | Key::KP_Page_Down => "PageDown",
        _ => return None,
    };
    // Alt and Super combinations are commands (Alt+Up moves a line), not
    // editing keys.
    if state.intersects(ModifierType::ALT_MASK | ModifierType::SUPER_MASK | ModifierType::META_MASK) {
        return None;
    }
    let mut name = String::new();
    if state.contains(ModifierType::CONTROL_MASK) {
        name.push_str("Ctrl+");
    }
    if state.contains(ModifierType::SHIFT_MASK) && base != "Shift+Tab" {
        name.push_str("Shift+");
    }
    name.push_str(base);
    Some(name)
}

/// What a key press means for recording.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pressed {
    /// A key that types text: the text inserted is recorded.
    Typing,
    /// An editing key (recorded by name) or a shortcut (recorded as its
    /// command, if at all): what it inserts is not recorded as text.
    Other,
}

/// Record `key`, pressed in a document: an editing key as a step; for
/// other keys, whether what follows in the text is typing.
pub fn key_pressed(key: gtk4::gdk::Key, state: gtk4::gdk::ModifierType) -> Pressed {
    use gtk4::gdk::ModifierType;
    if let Some(name) = key_name(key, state) {
        record(Step::Key { key: name });
        return Pressed::Other;
    }
    if state.intersects(ModifierType::CONTROL_MASK | ModifierType::ALT_MASK | ModifierType::SUPER_MASK) {
        Pressed::Other
    } else {
        Pressed::Typing
    }
}

// ------------------------------------------------------------- playing --

/// Carry out `key` (a step's key name) in `editor`, as pressing it would.
pub fn press(editor: &EditorView, key: &str) -> Result<(), String> {
    let Some(view) = editor.source_view() else { return Err("no document".into()) };
    let buffer = view.buffer();
    let (ctrl, rest) = match key.strip_prefix("Ctrl+") {
        Some(rest) => (true, rest),
        None => (false, key),
    };
    let (shift, base) = match rest {
        "Shift+Tab" => (true, "Shift+Tab"),
        _ => match rest.strip_prefix("Shift+") {
            Some(rest) => (true, rest),
            None => (false, rest),
        },
    };
    use gtk4::{DeleteType, MovementStep};
    let movement = match (base, ctrl) {
        ("Left", false) => Some((MovementStep::VisualPositions, -1)),
        ("Right", false) => Some((MovementStep::VisualPositions, 1)),
        ("Left", true) => Some((MovementStep::Words, -1)),
        ("Right", true) => Some((MovementStep::Words, 1)),
        ("Up", false) => Some((MovementStep::DisplayLines, -1)),
        ("Down", false) => Some((MovementStep::DisplayLines, 1)),
        ("Up", true) => Some((MovementStep::Paragraphs, -1)),
        ("Down", true) => Some((MovementStep::Paragraphs, 1)),
        ("Home", false) => Some((MovementStep::DisplayLineEnds, -1)),
        ("End", false) => Some((MovementStep::DisplayLineEnds, 1)),
        ("Home", true) => Some((MovementStep::BufferEnds, -1)),
        ("End", true) => Some((MovementStep::BufferEnds, 1)),
        ("PageUp", _) => Some((MovementStep::Pages, -1)),
        ("PageDown", _) => Some((MovementStep::Pages, 1)),
        _ => None,
    };
    if let Some((step, count)) = movement {
        view.emit_move_cursor(step, count, shift);
        return Ok(());
    }
    match base {
        "Backspace" if ctrl => view.emit_delete_from_cursor(DeleteType::WordEnds, -1),
        "Backspace" => view.emit_backspace(),
        "Delete" if ctrl => view.emit_delete_from_cursor(DeleteType::WordEnds, 1),
        "Delete" => view.emit_delete_from_cursor(DeleteType::Chars, 1),
        "Return" => {
            // A new line, indented like this one, as the view does.
            buffer.begin_user_action();
            buffer.delete_selection(true, true);
            let at = buffer.iter_at_mark(&buffer.get_insert());
            let mut line_start = at;
            line_start.set_line_offset(0);
            let indent: String = if view.is_auto_indent() {
                buffer.text(&line_start, &at, false).chars().take_while(|c| *c == ' ' || *c == '\t').collect()
            } else {
                String::new()
            };
            buffer.insert_interactive_at_cursor(&format!("\n{}", indent), true);
            buffer.end_user_action();
            view.scroll_mark_onscreen(&buffer.get_insert());
        }
        "Tab" => {
            if super::snippet_view::tab(editor) {
                return Ok(());
            }
            let multiline = buffer.selection_bounds().is_some_and(|(a, b)| a.line() != b.line());
            if multiline {
                editor.indent();
            } else {
                let (use_tabs, width) = editor.indentation();
                let text = if use_tabs {
                    "\t".to_string()
                } else {
                    // To the next indentation stop.
                    let at = buffer.iter_at_mark(&buffer.get_insert());
                    let column = editor.line_string(at.line()).chars().take(at.line_offset() as usize).count() as u32;
                    " ".repeat((width - column % width.max(1)) as usize)
                };
                buffer.begin_user_action();
                buffer.delete_selection(true, true);
                buffer.insert_interactive_at_cursor(&text, true);
                buffer.end_user_action();
            }
        }
        "Shift+Tab" => editor.unindent(),
        other => return Err(format!("unknown key \u{201c}{}\u{201d}", other)),
    }
    Ok(())
}

/// Type `text` into `editor`, as the keyboard would (closing brackets).
pub fn type_text(editor: &EditorView, text: &str) {
    for c in text.chars() {
        if c == '\n' {
            let _ = press(editor, "Return");
        } else if c == '\t' {
            let _ = press(editor, "Tab");
        } else if !editor.type_bracket(c) {
            insert_text(editor, &c.to_string());
        }
    }
}

/// Insert `text` at the cursor, in place of the selection.
pub fn insert_text(editor: &EditorView, text: &str) {
    let Some(buffer) = editor.text_buffer() else { return };
    buffer.begin_user_action();
    buffer.delete_selection(true, true);
    buffer.insert_interactive_at_cursor(text, true);
    buffer.end_user_action();
    if let Some(view) = editor.source_view() {
        view.scroll_mark_onscreen(&buffer.get_insert());
    }
}

/// Play `steps` in `editor`; `run` carries out a menu command (a window
/// action) by name. Waits for pasting, which happens in the background.
/// Fails at a step that cannot be carried out.
pub async fn play(
    editor: &EditorView,
    steps: &[Step],
    run: &dyn Fn(&str, Option<&glib::Variant>) -> bool,
) -> Result<(), String> {
    let Some(buffer) = editor.text_buffer() else { return Err("no document".into()) };
    PLAYING.with(|p| p.set(true));
    let _done = PlayingGuard;
    for step in steps {
        match step {
            Step::Type { typed } => type_text(editor, typed),
            Step::Text { text } => insert_text(editor, text),
            Step::Key { key } => press(editor, key)?,
            Step::Action { action, parameter } => {
                let parameter = match parameter {
                    Some(text) => Some(
                        glib::Variant::parse(None, text)
                            .map_err(|e| format!("the parameter of {} cannot be read: {}", action, e))?,
                    ),
                    None => None,
                };
                if action == "paste" {
                    paste_and_wait(&buffer, || run(action, parameter.as_ref())).await;
                } else if !run(action, parameter.as_ref()) {
                    return Err(format!("there is no command \u{201c}{}\u{201d}", action));
                }
            }
        }
    }
    Ok(())
}

struct PlayingGuard;

impl Drop for PlayingGuard {
    fn drop(&mut self) {
        PLAYING.with(|p| p.set(false));
    }
}

/// Paste (with `paste`), and wait until the text is in (or a moment has
/// passed, if the clipboard is empty).
async fn paste_and_wait(buffer: &gtk4::TextBuffer, paste: impl FnOnce() -> bool) {
    let (sender, receiver) = futures_channel::oneshot::channel::<()>();
    let sender = RefCell::new(Some(sender));
    let handler = buffer.connect_paste_done(move |_, _| {
        if let Some(sender) = sender.take() {
            let _ = sender.send(());
        }
    });
    if paste() {
        let timeout = glib::timeout_future(std::time::Duration::from_millis(1000));
        first_of(receiver, timeout).await;
    }
    buffer.disconnect(handler);
}

/// Wait for whichever of the two finishes first.
async fn first_of(
    done: futures_channel::oneshot::Receiver<()>,
    timeout: impl std::future::Future<Output = ()>,
) {
    let done = std::pin::pin!(done);
    let timeout = std::pin::pin!(timeout);
    let mut done = done;
    let mut timeout = timeout;
    std::future::poll_fn(move |cx| {
        if done.as_mut().poll(cx).is_ready() || timeout.as_mut().poll(cx).is_ready() {
            std::task::Poll::Ready(())
        } else {
            std::task::Poll::Pending
        }
    })
    .await
}

/// How many times to play a macro.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Repeat {
    Times(u32),
    /// Until the cursor reaches the end of the document, or stops moving on.
    ToEnd,
}

/// The most times Play to the End plays, in case a macro never gets there.
const MOST_RUNS: u32 = 100_000;

/// Play `steps` as `repeat` says, as one change that Undo takes back.
/// Returns how many times they were played.
pub async fn play_repeatedly(
    editor: &EditorView,
    steps: &[Step],
    repeat: Repeat,
    run: &dyn Fn(&str, Option<&glib::Variant>) -> bool,
) -> Result<u32, String> {
    let Some(buffer) = editor.text_buffer() else { return Err("no document".into()) };
    if steps.is_empty() {
        return Ok(0);
    }
    buffer.begin_user_action();
    let mut played = 0;
    let result = loop {
        let limit = match repeat {
            Repeat::Times(n) => n,
            Repeat::ToEnd => MOST_RUNS,
        };
        if played >= limit {
            break Ok(played);
        }
        let before = buffer.iter_at_mark(&buffer.get_insert()).offset();
        if let Err(e) = play(editor, steps, run).await {
            break Err(e);
        }
        played += 1;
        if repeat == Repeat::ToEnd {
            let cursor = buffer.iter_at_mark(&buffer.get_insert());
            if cursor.is_end() || cursor.offset() <= before {
                break Ok(played);
            }
        }
    };
    buffer.end_user_action();
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn steps_in_the_file() {
        let mut library = Library::default();
        library.put(
            "Comment",
            vec![
                Step::Key { key: "Home".into() },
                Step::Type { typed: "// ".into() },
                Step::Text { text: "é".into() },
                Step::Action { action: "toggle-comment".into(), parameter: None },
                Step::Action { action: "spell-language".into(), parameter: Some("'en_US'".into()) },
            ],
        );
        let dir = std::env::temp_dir().join(format!("indiedit-macros-{}", std::process::id()));
        let path = dir.join("macros.toml");
        library.save(&path).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.starts_with("# indiEdit macros."));
        assert!(text.contains("{ key = \"Home\" }"), "{text}");
        assert!(text.contains("{ type = \"// \" }"), "{text}");
        let mut tricky = Library::default();
        tricky.put("Quotes \"and\" \\ lines", vec![Step::Text { text: "a\n\tb \"c\" \\ \u{7}".into() }]);
        tricky.save(&path).unwrap();
        assert_eq!(Library::load(&path).unwrap(), tricky);
        library.save(&path).unwrap();
        assert_eq!(Library::load(&path).unwrap(), library);
        // Saving under the same name replaces it.
        library.put("Comment", vec![]);
        assert_eq!(library.macros.len(), 1);
        assert!(library.get("Comment").unwrap().steps.is_empty());
        assert_eq!(Library::load(&dir.join("none.toml")).unwrap(), Library::default());
        std::fs::write(&path, "[[macro]]\nname = ").unwrap();
        assert!(Library::load(&path).is_err());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn recording() {
        use gtk4::gdk::{Key, ModifierType};
        start_recording();
        assert_eq!(key_pressed(Key::a, ModifierType::empty()), Pressed::Typing);
        record(Step::Type { typed: "a".into() });
        record(Step::Type { typed: "b".into() });
        assert_eq!(key_pressed(Key::Left, ModifierType::CONTROL_MASK | ModifierType::SHIFT_MASK), Pressed::Other);
        assert_eq!(key_pressed(Key::s, ModifierType::CONTROL_MASK), Pressed::Other);
        assert_eq!(key_pressed(Key::ISO_Left_Tab, ModifierType::SHIFT_MASK), Pressed::Other);
        assert_eq!(key_pressed(Key::Up, ModifierType::ALT_MASK), Pressed::Other, "Alt+Up is a command");
        record(Step::Type { typed: "c".into() });
        let steps = stop_recording();
        assert_eq!(
            steps,
            [
                Step::Type { typed: "ab".into() },
                Step::Key { key: "Ctrl+Shift+Left".into() },
                Step::Key { key: "Shift+Tab".into() },
                Step::Type { typed: "c".into() },
            ]
        );
        assert_eq!(last(), steps);
        // Nothing is recorded when not recording; an empty recording keeps
        // the last macro.
        record(Step::Type { typed: "x".into() });
        start_recording();
        assert!(stop_recording().is_empty());
        assert_eq!(last(), steps);
    }

    #[test]
    fn recorded_commands() {
        assert!(records_action("toggle-comment"));
        assert!(records_action("text-uppercase"));
        assert!(records_action("markup-bold"));
        assert!(!records_action("text-factory"), "asks first");
        assert!(!records_action("save-file"));
        assert!(!records_action("record-macro"));
    }
}
