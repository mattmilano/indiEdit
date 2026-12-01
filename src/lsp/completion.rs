//! Completion from the language server, shown in GtkSourceView's completion
//! popup alongside word completion.
//!
//! The server is asked once, when completion starts; what the user types next
//! narrows its answer here (matching letters in order, as most editors do,
//! with matches at the start first) unless the server said its answer was
//! incomplete, in which case it is asked again.

use super::manager;
use super::protocol::{self, CompletionItem, Encoding};
use crate::editor::EditorView;
use gtk4::prelude::*;
use serde_json::json;
use sourceview5::prelude::*;
use glib::subclass::prelude::*;
use sourceview5::subclass::prelude::*;
use std::cell::{Cell, RefCell};
use std::rc::Rc;

/// A completion as the popup holds it.
#[derive(Debug)]
pub struct Proposal {
    pub item: CompletionItem,
    /// Where the server ranked it (lower first).
    pub rank: u32,
    /// The range the server said to replace, as character offsets in the
    /// text as it was when asked.
    pub edit: Option<(i32, i32)>,
    /// The cursor's character offset when the server was asked.
    pub asked_at: i32,
    pub encoding: Encoding,
}

glib::wrapper! {
    pub struct LspProposal(ObjectSubclass<imp::LspProposal>)
        @implements sourceview5::CompletionProposal;
}

impl LspProposal {
    fn new(proposal: Proposal) -> Self {
        let object: Self = glib::Object::new();
        object.imp().proposal.replace(Some(Rc::new(proposal)));
        object
    }

    pub fn proposal(&self) -> Rc<Proposal> {
        self.imp().proposal.borrow().clone().expect("proposal set at creation")
    }
}

glib::wrapper! {
    pub struct LspCompletionProvider(ObjectSubclass<imp::LspCompletionProvider>)
        @implements sourceview5::CompletionProvider;
}

impl LspCompletionProvider {
    pub fn new(editor: &EditorView) -> Self {
        let provider: Self = glib::Object::new();
        provider.imp().editor.set(Some(editor));
        provider
    }
}

/// Does `text` match what was typed (already lowercased)? The letters must
/// appear in order; `Some(0)` if they start it, `Some(1)` if not.
pub fn match_quality(text: &str, typed: &str) -> Option<u8> {
    if typed.is_empty() {
        return Some(0);
    }
    let lower = text.to_lowercase();
    if lower.starts_with(typed) {
        return Some(0);
    }
    let mut wanted = typed.chars().peekable();
    for c in lower.chars() {
        if wanted.peek() == Some(&c) {
            wanted.next();
        }
    }
    wanted.peek().is_none().then_some(1)
}

/// The proposals in `store` that match `word`, best first.
pub fn narrowed(store: &gio::ListStore, word: &str) -> gio::ListModel {
    let typed = word.to_lowercase();
    let quality = {
        let typed = typed.clone();
        move |object: &glib::Object| {
            let proposal = object.downcast_ref::<LspProposal>().map(LspProposal::proposal);
            proposal.and_then(|p| match_quality(&p.item.filter_text, &typed))
        }
    };
    let keep = quality.clone();
    let filter = gtk4::CustomFilter::new(move |object| keep(object).is_some());
    let sorter = gtk4::CustomSorter::new(move |a, b| {
        let key = |o: &glib::Object| (quality(o), o.downcast_ref::<LspProposal>().map(|p| p.proposal().rank));
        key(a).cmp(&key(b)).into()
    });
    let filtered = gtk4::FilterListModel::new(Some(store.clone()), Some(filter));
    gtk4::SortListModel::new(Some(filtered), Some(sorter)).upcast()
}

/// The full list behind a narrowed one.
fn store_of(model: &gio::ListModel) -> Option<gio::ListStore> {
    let sorted = model.downcast_ref::<gtk4::SortListModel>()?;
    let filtered = sorted.model()?.downcast::<gtk4::FilterListModel>().ok()?;
    filtered.model()?.downcast::<gio::ListStore>().ok()
}

/// Ask the server for completions for the word from character offset
/// `begin` to `end` (the cursor). Also says whether the server left some out.
pub async fn ask(editor: &EditorView, begin: i32, end: i32) -> Result<(gio::ListStore, bool), String> {
    let store = gio::ListStore::new::<LspProposal>();
    let Some(doc) = manager().document(editor) else { return Ok((store, false)) };
    let capabilities = doc.client.capabilities();
    let Some(buffer) = editor.text_buffer() else { return Ok((store, false)) };
    let (begin, end) = (buffer.iter_at_offset(begin), buffer.iter_at_offset(end));
    if !capabilities.completion {
        return Ok((store, false));
    }
    let encoding = doc.encoding();
    // Typing a trigger character (such as ".") is reported as such, since
    // servers answer it differently (members, not everything in scope).
    let mut before = begin;
    let trigger = (begin == end && before.backward_char())
        .then(|| before.char().to_string())
        .filter(|c| capabilities.completion_triggers.contains(c));
    let context_json = match &trigger {
        Some(c) => json!({ "triggerKind": 2, "triggerCharacter": c }),
        None => json!({ "triggerKind": 1 }),
    };
    let asked_at = end.offset();
    let (sender, receiver) = futures_channel::oneshot::channel();
    doc.client.request(
        "textDocument/completion",
        json!({
            "textDocument": doc.identifier(),
            "position": editor.lsp_position(&end, encoding).to_json(),
            "context": context_json,
        }),
        move |result| {
            let _ = sender.send(result);
        },
    );
    let result = receiver.await.unwrap_or_else(|_| Err("no answer".into()))?;
    let incomplete = result["isIncomplete"].as_bool().unwrap_or(false);
    let mut items = protocol::parse_completion(&result);
    items.sort_by(|a, b| a.sort_text.cmp(&b.sort_text));
    // Servers give every item the same range, as a rule; convert each
    // different one once.
    let mut converted: Vec<(protocol::Range, Option<(i32, i32)>)> = Vec::new();
    let mut proposals: Vec<glib::Object> = Vec::with_capacity(items.len());
    for (rank, item) in items.into_iter().enumerate() {
        let edit = item.edit_range.and_then(|range| {
            if let Some((_, offsets)) = converted.iter().find(|(r, _)| *r == range) {
                return *offsets;
            }
            let start = editor.iter_at_lsp(range.start, encoding);
            let end = editor.iter_at_lsp(range.end, encoding);
            let offsets = start.zip(end).map(|(s, e)| (s.offset(), e.offset()));
            converted.push((range, offsets));
            offsets
        });
        proposals.push(LspProposal::new(Proposal { item, rank: rank as u32, edit, asked_at, encoding }).upcast());
    }
    store.splice(0, 0, &proposals);
    Ok((store, incomplete))
}

/// Put `proposal` into the text in place of the word being typed, which runs
/// from `begin` to `end` (the cursor).
pub fn insert(editor: &EditorView, proposal: &Proposal, begin: &gtk4::TextIter, end: &gtk4::TextIter) {
    let (Some(buffer), Some(view)) = (editor.text_buffer(), editor.source_view()) else { return };
    let cursor = end.offset();
    let (start, stop) = match proposal.edit {
        Some((start, stop)) => {
            // Text typed since the server was asked moved the end of its
            // range, if the range reached past the cursor.
            let typed = cursor - proposal.asked_at;
            let stop = if stop >= proposal.asked_at { stop + typed } else { stop };
            (start.min(cursor), stop.max(cursor))
        }
        None => (begin.offset(), cursor),
    };
    let item = &proposal.item;
    buffer.begin_user_action();
    let mut from = buffer.iter_at_offset(start);
    let mut to = buffer.iter_at_offset(stop);
    buffer.delete(&mut from, &mut to);
    let mut at = buffer.iter_at_offset(start);
    // "$0", the final cursor position, is implied at the end when absent;
    // GtkSourceView needs it spelled out to leave the snippet cleanly.
    let snippet_text = if item.insert_text.contains("$0") || item.insert_text.contains("${0") {
        item.insert_text.clone()
    } else {
        format!("{}$0", item.insert_text)
    };
    let snippet = item.is_snippet.then(|| sourceview5::Snippet::new_parsed(&snippet_text).ok()).flatten();
    match snippet {
        // Tab then moves between the snippet's placeholders.
        Some(snippet) if item.insert_text.contains('$') => {
            view.push_snippet(&snippet, Some(&mut at));
        }
        _ => {
            let (text, cursor_at) = if item.is_snippet {
                protocol::snippet_to_plain(&item.insert_text)
            } else {
                (item.insert_text.clone(), None)
            };
            buffer.insert(&mut at, &text);
            if let Some(offset) = cursor_at {
                let place = buffer.iter_at_offset(start + offset as i32);
                buffer.place_cursor(&place);
            }
        }
    }
    // Such as adding an import at the top.
    if !item.additional_edits.is_empty() {
        editor.apply_lsp_edits(&item.additional_edits, proposal.encoding);
    }
    buffer.end_user_action();
    // A function's arguments come next: show what they are.
    if item.insert_text.contains('(') && !item.insert_text.ends_with("()") {
        editor.show_signature_hints();
    }
}

/// The first paragraph of `text`, on one line.
fn summary(text: &str) -> String {
    text.split("\n\n").next().unwrap_or("").split_whitespace().collect::<Vec<_>>().join(" ")
}

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct LspProposal {
        pub proposal: RefCell<Option<Rc<Proposal>>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for LspProposal {
        const NAME: &'static str = "IndiEditLspProposal";
        type Type = super::LspProposal;
        type Interfaces = (sourceview5::CompletionProposal,);
    }

    impl ObjectImpl for LspProposal {}
    impl CompletionProposalImpl for LspProposal {}

    #[derive(Default)]
    pub struct LspCompletionProvider {
        pub editor: glib::WeakRef<EditorView>,
        /// The last answer was incomplete: ask again as the word changes.
        pub incomplete: Cell<bool>,
        /// Counts requests, so only the latest answer is shown.
        pub generation: Cell<u64>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for LspCompletionProvider {
        const NAME: &'static str = "IndiEditLspCompletionProvider";
        type Type = super::LspCompletionProvider;
        type Interfaces = (sourceview5::CompletionProvider,);
    }

    impl ObjectImpl for LspCompletionProvider {}

    impl CompletionProviderImpl for LspCompletionProvider {
        fn title(&self) -> Option<glib::GString> {
            None
        }

        /// Ahead of word completion.
        fn priority(&self, _context: &sourceview5::CompletionContext) -> i32 {
            100
        }

        fn is_trigger(&self, _iter: &gtk4::TextIter, c: char) -> bool {
            let Some(editor) = self.editor.upgrade() else { return false };
            manager()
                .capabilities(&editor)
                .is_some_and(|caps| caps.completion && caps.completion_triggers.iter().any(|t| t.starts_with(c)))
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

        fn populate(&self, _context: &sourceview5::CompletionContext) -> Result<gio::ListModel, glib::Error> {
            Err(glib::Error::new(gio::IOErrorEnum::NotSupported, "completion is asynchronous"))
        }

        fn populate_future(
            &self,
            context: &sourceview5::CompletionContext,
        ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<gio::ListModel, glib::Error>>>> {
            let editor = self.editor.upgrade();
            let context = context.clone();
            let bounds = context.bounds().map(|(b, e)| (b.offset(), e.offset()));
            let provider = self.obj().clone();
            let generation = self.generation.get() + 1;
            self.generation.set(generation);
            Box::pin(async move {
                let (Some(editor), Some((begin, end))) = (editor, bounds) else {
                    return Ok(gio::ListStore::new::<super::LspProposal>().upcast());
                };
                let (store, incomplete) = ask(&editor, begin, end)
                    .await
                    .map_err(|e| glib::Error::new(gio::IOErrorEnum::Failed, &e))?;
                provider.imp().incomplete.set(incomplete);
                // The user may have typed on while the server thought.
                Ok(narrowed(&store, &context.word()))
            })
        }

        fn refilter(&self, context: &sourceview5::CompletionContext, model: &gio::ListModel) {
            let provider = self.obj();
            if let Some(store) = store_of(model) {
                context.set_proposals_for_provider(&*provider, Some(&narrowed(&store, &context.word())));
            }
            if !self.incomplete.get() {
                return;
            }
            // The server left things out: ask again for this word.
            let Some(editor) = self.editor.upgrade() else { return };
            let Some((begin, end)) = context.bounds() else { return };
            let (begin, end) = (begin.offset(), end.offset());
            let generation = self.generation.get() + 1;
            self.generation.set(generation);
            let context = context.clone();
            let provider = provider.clone();
            glib::MainContext::default().spawn_local(async move {
                let Ok((store, incomplete)) = ask(&editor, begin, end).await else { return };
                if provider.imp().generation.get() != generation {
                    return;
                }
                provider.imp().incomplete.set(incomplete);
                context.set_proposals_for_provider(&provider, Some(&narrowed(&store, &context.word())));
            });
        }

        fn display(
            &self,
            context: &sourceview5::CompletionContext,
            proposal: &sourceview5::CompletionProposal,
            cell: &sourceview5::CompletionCell,
        ) {
            let Some(proposal) = proposal.downcast_ref::<super::LspProposal>() else { return };
            let proposal = proposal.proposal();
            let item = &proposal.item;
            match cell.column() {
                sourceview5::CompletionColumn::Icon => match protocol::completion_icon(item.kind) {
                    Some(icon) => cell.set_icon_name(icon),
                    None => cell.set_text(None),
                },
                sourceview5::CompletionColumn::TypedText => {
                    let typed = context.word().to_lowercase();
                    match sourceview5::Completion::fuzzy_highlight(&item.label, &typed) {
                        Some(attributes) => cell.set_text_with_attributes(&item.label, &attributes),
                        None => cell.set_text(Some(&item.label)),
                    }
                }
                sourceview5::CompletionColumn::After => cell.set_text(item.detail.as_deref()),
                sourceview5::CompletionColumn::Comment => {
                    cell.set_text(item.documentation.as_deref().map(summary).as_deref())
                }
                sourceview5::CompletionColumn::Details => {
                    let details = match (&item.detail, &item.documentation) {
                        (Some(detail), Some(doc)) => Some(format!("{}\n\n{}", detail, doc)),
                        (detail, doc) => detail.clone().or_else(|| doc.clone()),
                    };
                    cell.set_text(details.as_deref());
                }
                _ => cell.set_text(None),
            }
        }

        fn activate(&self, context: &sourceview5::CompletionContext, proposal: &sourceview5::CompletionProposal) {
            let Some(editor) = self.editor.upgrade() else { return };
            let Some(proposal) = proposal.downcast_ref::<super::LspProposal>() else { return };
            let Some((begin, end)) = context.bounds() else { return };
            insert(&editor, &proposal.proposal(), &begin, &end);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn typed_letters_match_in_order() {
        assert_eq!(match_quality("printf", "pri"), Some(0));
        assert_eq!(match_quality("PrintLine", "pri"), Some(0), "case does not matter");
        assert_eq!(match_quality("pthread_rwlock_init", "pri"), Some(1));
        assert_eq!(match_quality("puts", "pri"), None);
        assert_eq!(match_quality("anything", ""), Some(0));
    }

    #[test]
    fn summaries_are_the_first_paragraph() {
        assert_eq!(summary("Prints a line.\nTo stdout.\n\nMore here."), "Prints a line. To stdout.");
        assert_eq!(summary(""), "");
    }
}
