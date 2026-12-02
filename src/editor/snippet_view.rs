//! Inserting snippets: a trigger followed by Tab, a completion proposal, or
//! a choice from Insert Snippet. GtkSourceView's snippet engine then lets Tab
//! move between the places to type.

use super::snippets::{self, Library, Snippet};
use super::EditorView;
use gtk4::prelude::*;
use sourceview5::prelude::*;
use sourceview5::subclass::prelude::*;
use glib::subclass::prelude::*;
use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::Rc;

thread_local! {
    static LIBRARY: RefCell<Option<Library>> = const { RefCell::new(None) };
    static LIBRARY_PATH: RefCell<PathBuf> = RefCell::new(snippets::library_path());
}

pub fn library_path() -> PathBuf {
    LIBRARY_PATH.with(|p| p.borrow().clone())
}

/// Keep snippets in `path` instead (for tests).
#[cfg(test)]
pub fn use_library_path(path: PathBuf) {
    LIBRARY_PATH.with(|p| p.replace(path));
    LIBRARY.with(|l| l.replace(None));
}

/// The snippets in use.
pub fn library() -> Library {
    LIBRARY.with(|l| {
        l.borrow_mut()
            .get_or_insert_with(|| {
                Library::load(&library_path()).unwrap_or_else(|e| {
                    log::warn!("Using the built-in snippets: {}", e);
                    Library::builtin()
                })
            })
            .clone()
    })
}

/// Read the snippets file again (after it is saved). On an error the
/// snippets in use stay.
pub fn reload() -> Result<usize, String> {
    let library = Library::load(&library_path())?;
    let count = library.snippets.len();
    LIBRARY.with(|l| l.replace(Some(library)));
    Ok(count)
}

/// Add `snippet` to the user's snippets, and save them.
pub fn add(snippet: Snippet) -> Result<(), String> {
    let mut library = library();
    library.snippets.push(snippet);
    library.save(&library_path()).map_err(|e| e.to_string())?;
    LIBRARY.with(|l| l.replace(Some(library)));
    Ok(())
}

/// Write the snippets file (from the built-in ones) if there is none yet,
/// so it can be opened and edited.
pub fn ensure_file() -> Result<PathBuf, String> {
    let path = library_path();
    if !path.exists() {
        library().save(&path).map_err(|e| e.to_string())?;
    }
    Ok(path)
}

/// A snippet whose text is `text` taken literally.
pub fn from_text(name: &str, trigger: &str, language: Option<&str>, text: &str) -> Snippet {
    Snippet {
        name: name.to_string(),
        trigger: trigger.to_string(),
        languages: language.map(|l| vec![l.to_string()]).unwrap_or_default(),
        description: String::new(),
        body: snippets::escape(text),
    }
}

/// Insert `snippet` at the cursor, in place of the selection (which
/// `$SELECTION` brings back), so Tab moves between its places to type.
pub fn insert(editor: &EditorView, snippet: &Snippet) {
    let Some(buffer) = editor.text_buffer() else { return };
    let selection = buffer.selection_bounds().map(|(a, b)| buffer.text(&a, &b, false).to_string()).unwrap_or_default();
    buffer.begin_user_action();
    buffer.delete_selection(true, true);
    let mut at = buffer.iter_at_mark(&buffer.get_insert());
    push(editor, &snippet.body, &selection, &mut at);
    buffer.end_user_action();
}

/// Insert `body`, written in snippet syntax, at `at`: its variables filled
/// in, indented like the line, with places to Tab between.
pub fn push(editor: &EditorView, body: &str, selection: &str, at: &mut gtk4::TextIter) {
    let (Some(view), Some(buffer)) = (editor.source_view(), editor.text_buffer()) else { return };
    let filename = editor
        .file_path()
        .and_then(|p| p.file_name().map(|n| n.to_string_lossy().to_string()))
        .unwrap_or_default();
    let (use_tabs, width) = editor.indentation();
    let indent = if use_tabs { "\t".to_string() } else { " ".repeat(width as usize) };
    let mut line_start = *at;
    line_start.set_line_offset(0);
    let line_indent: String =
        buffer.text(&line_start, at, false).chars().take_while(|c| *c == ' ' || *c == '\t').collect();
    let text = snippets::prepare(
        body,
        &snippets::Fill {
            selection,
            filename: &filename,
            indent: &indent,
            line_indent: &line_indent,
            comment: &editor.line_comment(),
        },
    );
    let snippet = build(&snippets::parse(&text));
    // Tab and Escape then work in it (see `setup`).
    view.set_enable_snippets(true);
    view.push_snippet(&snippet, Some(at));
    editor.imp().active_snippets.borrow_mut().push(snippet);
}

/// A GtkSourceView snippet of `parts`. Built here rather than by its own
/// parser, which has no way to write a `$` as text, drops the text of
/// `${0:text}`, and takes `$1` alone for no place to type.
fn build(parts: &[snippets::Part]) -> sourceview5::Snippet {
    use snippets::Part;
    let snippet = sourceview5::Snippet::new(None, None);
    for part in parts {
        let chunk = sourceview5::SnippetChunk::new();
        match part {
            Part::Text(text) => {
                chunk.set_text(text);
                chunk.set_text_set(true);
            }
            Part::Stop(number, text) => {
                chunk.set_text(text);
                chunk.set_text_set(true);
                chunk.set_focus_position(*number as i32);
            }
            // Filled in from the place's text as it changes.
            Part::Mirror(number) => chunk.set_spec(&format!("${}", number)),
            Part::End => {
                chunk.set_spec("");
                chunk.set_focus_position(0);
            }
        }
        snippet.add_chunk(&chunk);
    }
    snippet
}

/// Whether a snippet inserted in `editor` still has places to Tab to.
/// GtkSourceView lets go of a snippet's buffer once it is finished (Tab past
/// its last place, or the cursor moved out of it).
pub fn in_snippet(editor: &EditorView) -> bool {
    let mut active = editor.imp().active_snippets.borrow_mut();
    active.retain(|s| s.property::<Option<gtk4::TextBuffer>>("buffer").is_some());
    !active.is_empty()
}

/// Tab was pressed in `editor`: expand the trigger before the cursor if
/// there is one, unless snippets are off, Vim is not inserting, or a snippet
/// is being filled in (Tab then goes to its next place). Returns whether it
/// expanded one.
pub fn tab(editor: &EditorView) -> bool {
    editor.imp().snippets_on.get() && editor.vim_inserting() && !in_snippet(editor) && expand_at_cursor(editor)
}

/// If a snippet's trigger is just before the cursor, replace it with the
/// snippet. Returns whether it did.
pub fn expand_at_cursor(editor: &EditorView) -> bool {
    let Some(buffer) = editor.text_buffer() else { return false };
    if buffer.has_selection() {
        return false;
    }
    let cursor = buffer.iter_at_mark(&buffer.get_insert());
    let mut start = cursor;
    while start.backward_char() {
        if !snippets::is_trigger_char(start.char()) {
            start.forward_char();
            break;
        }
    }
    let word = buffer.text(&start, &cursor, false).to_string();
    if word.is_empty() {
        return false;
    }
    let Some(snippet) = library().find(editor.language_id().as_deref(), &word).cloned() else { return false };
    buffer.begin_user_action();
    let (mut from, mut to) = (start, cursor);
    buffer.delete(&mut from, &mut to);
    insert(editor, &snippet);
    buffer.end_user_action();
    true
}

/// Tab expands triggers in `editor`'s text while `enabled` says so.
pub fn setup(editor: &EditorView, view: &sourceview5::View, enabled: Rc<Cell<bool>>) {
    let keys = gtk4::EventControllerKey::new();
    // On the editor, in the capture phase, so it comes ahead of the text
    // view's own key handling (which would insert a tab, or expand
    // GtkSourceView's own snippets).
    keys.set_propagation_phase(gtk4::PropagationPhase::Capture);
    let target = editor.downgrade();
    keys.connect_key_pressed(move |_, key, _, state| {
        use gtk4::gdk::{Key, ModifierType};
        if !matches!(key, Key::Tab | Key::KP_Tab | Key::ISO_Left_Tab) {
            return glib::Propagation::Proceed;
        }
        let Some(editor) = target.upgrade() else { return glib::Propagation::Proceed };
        let Some(view) = editor.source_view() else { return glib::Propagation::Proceed };
        // The key is for the text, not the editor's search bar or the like.
        if !view.is_focus() {
            return glib::Propagation::Proceed;
        }
        // The view moves between a snippet's places only with its snippets
        // on, and then also expands its own built-in snippets, which are not
        // the user's: on only while one of ours is being filled in.
        let filling_in = in_snippet(&editor);
        view.set_enable_snippets(filling_in);
        let plain = !state.intersects(
            ModifierType::SHIFT_MASK | ModifierType::CONTROL_MASK | ModifierType::ALT_MASK | ModifierType::SUPER_MASK,
        );
        if key != Key::ISO_Left_Tab && plain && tab(&editor) {
            return glib::Propagation::Stop;
        }
        glib::Propagation::Proceed
    });
    editor.add_controller(keys);
    let provider = SnippetProvider::new(editor, enabled);
    sourceview5::prelude::ViewExt::completion(view).add_provider(&provider);
}

/// The snippets whose triggers start with `word`, for `language`.
pub fn matching(language: Option<&str>, word: &str) -> Vec<Snippet> {
    let word = word.to_lowercase();
    library()
        .for_language(language)
        .into_iter()
        .filter(|s| !s.trigger.is_empty() && s.trigger.to_lowercase().starts_with(&word))
        .cloned()
        .collect()
}

// ------------------------------------------------- in the completion list --

glib::wrapper! {
    pub struct SnippetProposal(ObjectSubclass<proposal_imp::SnippetProposal>)
        @implements sourceview5::CompletionProposal;
}

impl SnippetProposal {
    fn new(snippet: Snippet) -> Self {
        let proposal: Self = glib::Object::new();
        proposal.imp().snippet.replace(snippet);
        proposal
    }
}

mod proposal_imp {
    use super::*;

    #[derive(Default)]
    pub struct SnippetProposal {
        pub snippet: RefCell<Snippet>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for SnippetProposal {
        const NAME: &'static str = "IndiEditSnippetProposal";
        type Type = super::SnippetProposal;
        type Interfaces = (sourceview5::CompletionProposal,);
    }

    impl ObjectImpl for SnippetProposal {}
    impl CompletionProposalImpl for SnippetProposal {}
}

glib::wrapper! {
    pub struct SnippetProvider(ObjectSubclass<provider_imp::SnippetProvider>)
        @implements sourceview5::CompletionProvider;
}

impl SnippetProvider {
    fn new(editor: &EditorView, enabled: Rc<Cell<bool>>) -> Self {
        let provider: Self = glib::Object::new();
        provider.imp().editor.set(Some(editor));
        provider.imp().enabled.replace(enabled);
        provider
    }

    /// The snippets for `context`: once two letters of a trigger are typed,
    /// or as soon as completion is asked for.
    fn proposals(&self, context: &sourceview5::CompletionContext) -> gio::ListStore {
        let store = gio::ListStore::new::<SnippetProposal>();
        let editor = self.imp().editor.upgrade();
        let word = context.word();
        let asked = context.activation() == sourceview5::CompletionActivation::UserRequested;
        let long_enough = word.chars().count() >= 2 || (asked && !word.is_empty());
        if self.imp().enabled.borrow().get() && long_enough {
            if let Some(editor) = editor {
                let found: Vec<SnippetProposal> =
                    matching(editor.language_id().as_deref(), &word).into_iter().map(SnippetProposal::new).collect();
                store.extend_from_slice(&found);
            }
        }
        store
    }
}

mod provider_imp {
    use super::*;

    #[derive(Default)]
    pub struct SnippetProvider {
        pub editor: glib::WeakRef<EditorView>,
        pub enabled: RefCell<Rc<Cell<bool>>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for SnippetProvider {
        const NAME: &'static str = "IndiEditSnippetProvider";
        type Type = super::SnippetProvider;
        type Interfaces = (sourceview5::CompletionProvider,);
    }

    impl ObjectImpl for SnippetProvider {}

    impl CompletionProviderImpl for SnippetProvider {
        fn title(&self) -> Option<glib::GString> {
            None
        }

        /// Ahead of the language server's (a snippet's trigger is typed on
        /// purpose, and there are few of them).
        fn priority(&self, _context: &sourceview5::CompletionContext) -> i32 {
            200
        }

        fn is_trigger(&self, _iter: &gtk4::TextIter, _c: char) -> bool {
            false
        }

        fn key_activates(
            &self,
            _context: &sourceview5::CompletionContext,
            _proposal: &sourceview5::CompletionProposal,
            _keyval: gtk4::gdk::Key,
            _state: gtk4::gdk::ModifierType,
        ) -> bool {
            false
        }

        fn list_alternates(
            &self,
            _context: &sourceview5::CompletionContext,
            _proposal: &sourceview5::CompletionProposal,
        ) -> Vec<sourceview5::CompletionProposal> {
            Vec::new()
        }

        fn populate(&self, context: &sourceview5::CompletionContext) -> Result<gio::ListModel, glib::Error> {
            Ok(self.obj().proposals(context).upcast())
        }

        fn populate_future(
            &self,
            context: &sourceview5::CompletionContext,
        ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<gio::ListModel, glib::Error>>>> {
            let model = self.obj().proposals(context).upcast::<gio::ListModel>();
            Box::pin(async move { Ok(model) })
        }

        fn refilter(&self, context: &sourceview5::CompletionContext, _model: &gio::ListModel) {
            let model = self.obj().proposals(context);
            context.set_proposals_for_provider(&*self.obj(), Some(&model));
        }

        fn display(
            &self,
            _context: &sourceview5::CompletionContext,
            proposal: &sourceview5::CompletionProposal,
            cell: &sourceview5::CompletionCell,
        ) {
            let Some(proposal) = proposal.downcast_ref::<super::SnippetProposal>() else { return };
            let snippet = proposal.imp().snippet.borrow();
            match cell.column() {
                sourceview5::CompletionColumn::Icon => cell.set_icon_name("completion-snippet-symbolic"),
                sourceview5::CompletionColumn::TypedText => cell.set_text(Some(&snippet.trigger)),
                sourceview5::CompletionColumn::After => cell.set_text(Some(&snippet.name)),
                sourceview5::CompletionColumn::Details => {
                    cell.set_text(Some(&snippets::plain(&snippets::parse(&snippet.body))))
                }
                _ => cell.set_text(None),
            }
        }

        fn activate(&self, context: &sourceview5::CompletionContext, proposal: &sourceview5::CompletionProposal) {
            let Some(editor) = self.editor.upgrade() else { return };
            let Some(proposal) = proposal.downcast_ref::<super::SnippetProposal>() else { return };
            let Some((mut begin, mut end)) = context.bounds() else { return };
            let Some(buffer) = editor.text_buffer() else { return };
            let snippet = proposal.imp().snippet.borrow().clone();
            buffer.begin_user_action();
            buffer.delete(&mut begin, &mut end);
            insert(&editor, &snippet);
            buffer.end_user_action();
        }
    }
}
