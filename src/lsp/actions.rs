//! Asking the language server about the code: where a symbol is defined,
//! where it is used, renaming it everywhere, and formatting a document.
//!
//! These return what the server said, in the editor's terms (lines and
//! character columns); the window decides how to show it.

use super::manager::{self, Doc};
use super::client::Client;
use super::protocol::{self, CodeAction, Encoding, Location, OutlineSymbol, SignatureHelp, TextEdit, WorkspaceSymbol};
use crate::editor::EditorView;
use gtk4::prelude::*;
use serde_json::json;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;

/// A place in a file, as the editor counts: `line` and `column` from 0,
/// `column` in characters.
#[derive(Clone, Debug, PartialEq)]
pub struct Place {
    pub path: PathBuf,
    pub line: u32,
    pub column: u32,
    /// The whole line, for showing in a list.
    pub text: String,
}

/// The changes a rename or quick fix makes, by file.
#[derive(Debug, Default)]
pub struct WorkspaceChanges {
    /// Files to create first, empty.
    pub creates: Vec<PathBuf>,
    pub files: Vec<(PathBuf, Vec<TextEdit>)>,
    /// Changes indiEdit cannot or will not make: renaming files, emptying
    /// one that exists, or anything outside the server's folder.
    pub skipped: usize,
    pub encoding: Encoding,
}

impl WorkspaceChanges {
    /// The changes of a server's `WorkspaceEdit`, for the server working on
    /// the folder `root`. A server, perhaps reading a stranger's project,
    /// changes nothing outside that folder, and never empties a file.
    pub fn from_edit(edit: &serde_json::Value, encoding: Encoding, root: &Path) -> Self {
        let (mut files, mut skipped) = protocol::parse_workspace_edit(edit);
        let mut creates = Vec::new();
        for (path, overwrite) in protocol::workspace_edit_creates(edit) {
            if !inside(&path, root) || (overwrite && path.symlink_metadata().is_ok()) {
                // Nor its edits, which expected an empty file.
                files.retain(|(p, _)| *p != path);
                skipped += 1;
            } else {
                creates.push(path);
            }
        }
        let before = files.len();
        files.retain(|(path, _)| inside(path, root));
        skipped += before - files.len();
        WorkspaceChanges { creates, files, skipped, encoding }
    }

    pub fn edit_count(&self) -> usize {
        self.files.iter().map(|(_, edits)| edits.len()).sum()
    }
}

/// Which feature an action needs, to explain why it cannot be used.
#[derive(Clone, Copy)]
enum Feature {
    Definition,
    References,
    Rename,
    Formatting,
    CodeActions,
    SignatureHelp,
    DocumentSymbols,
}

/// The document's server, if it can do `feature`; otherwise why not.
fn server_for(editor: &EditorView, feature: Feature) -> Result<Rc<Doc>, String> {
    let manager = manager::manager();
    let Some(doc) = manager.document(editor) else {
        return Err(match editor.lsp_note() {
            Some(note) => note,
            None if !manager.enabled() => "Language servers are turned off in Preferences".to_string(),
            None => "No language server is following this document".to_string(),
        });
    };
    let caps = doc.client.capabilities();
    let (able, what) = match feature {
        Feature::Definition => (caps.definition, "find definitions"),
        Feature::References => (caps.references, "find references"),
        Feature::Rename => (caps.rename, "rename symbols"),
        Feature::Formatting => (caps.formatting, "format documents"),
        Feature::CodeActions => (caps.code_action, "offer quick fixes"),
        Feature::SignatureHelp => (caps.signature_help, "give signature hints"),
        Feature::DocumentSymbols => (caps.document_symbol, "outline documents"),
    };
    match doc.client.state() {
        super::client::State::Starting => Err(format!("{} is still starting", doc.client.server.name)),
        super::client::State::Stopped => Err(format!("{} has stopped", doc.client.server.name)),
        super::client::State::Ready if !able => Err(format!("{} cannot {}", doc.client.server.name, what)),
        super::client::State::Ready => Ok(doc),
    }
}

/// `{ textDocument, position }` for the cursor.
fn at_cursor(editor: &EditorView, doc: &Doc) -> serde_json::Value {
    let position = editor.cursor_iter().map(|i| editor.lsp_position(&i, doc.encoding())).unwrap_or_default();
    json!({ "textDocument": doc.identifier(), "position": position.to_json() })
}

/// The identifier the cursor is in or just after, if any.
pub fn word_at_cursor(editor: &EditorView) -> Option<String> {
    let cursor = editor.cursor_iter()?;
    let line = editor.line_string(cursor.line());
    let chars: Vec<char> = line.chars().collect();
    let at = (cursor.line_offset() as usize).min(chars.len());
    let is_word = |c: char| c.is_alphanumeric() || c == '_';
    let start = (0..at).rev().take_while(|&i| is_word(chars[i])).last().unwrap_or(at);
    let end = (at..chars.len()).take_while(|&i| is_word(chars[i])).last().map_or(at, |i| i + 1);
    (start < end).then(|| chars[start..end].iter().collect())
}

/// Turn the server's locations into places, reading the lines from open
/// documents, or from disk.
fn places(locations: &[Location], encoding: Encoding) -> Vec<Place> {
    let manager = manager::manager();
    let mut files: HashMap<PathBuf, Vec<String>> = HashMap::new();
    locations
        .iter()
        .map(|location| {
            let line_number = location.range.start.line;
            let text = match manager.editor_for(&location.path) {
                Some(editor) => editor.line_string(line_number as i32),
                None => files
                    .entry(location.path.clone())
                    .or_insert_with(|| {
                        let bytes = std::fs::read(&location.path).unwrap_or_default();
                        String::from_utf8_lossy(&bytes).lines().map(str::to_string).collect()
                    })
                    .get(line_number as usize)
                    .cloned()
                    .unwrap_or_default(),
            };
            let column = protocol::from_lsp_column(&text, location.range.start.character, encoding) as u32;
            Place { path: location.path.clone(), line: line_number, column, text }
        })
        .collect()
}

/// The locations that are in files of this computer. A server in a box also
/// names files only the box has, such as its own `/usr/include`: a file of
/// that name here would be another one. If there are only such ones, say
/// where the first is.
fn those_here(client: &super::client::Client, locations: Vec<Location>) -> Result<Vec<Location>, String> {
    let first = locations.first().cloned();
    let here: Vec<Location> = locations
        .into_iter()
        .filter_map(|l| Some(Location { path: client.name_here(crate::execution::here(&client.target, &l.path)?), ..l }))
        .collect();
    match first {
        Some(l) if here.is_empty() => {
            let place = format!("{}:{}", l.path.display(), l.range.start.line + 1);
            Err(match &client.target {
                crate::execution::Target::Host => format!("That is at {place}, which can\u{2019}t be opened from the Flatpak"),
                crate::execution::Target::Box { name, .. } => format!("That is in the box \u{201c}{name}\u{201d}, at {place}"),
            })
        }
        _ => Ok(here),
    }
}

/// Where the symbol at the cursor is defined (several places, for some
/// symbols in some languages).
pub async fn definition(editor: &EditorView) -> Result<Vec<Place>, String> {
    let doc = server_for(editor, Feature::Definition)?;
    let result = doc.client.call("textDocument/definition", at_cursor(editor, &doc)).await?;
    Ok(places(&those_here(&doc.client, protocol::parse_locations(&result))?, doc.encoding()))
}

/// Everywhere the symbol at the cursor is used, its definition included, in
/// file and line order.
pub async fn references(editor: &EditorView) -> Result<Vec<Place>, String> {
    let doc = server_for(editor, Feature::References)?;
    let mut params = at_cursor(editor, &doc);
    params["context"] = json!({ "includeDeclaration": true });
    let result = doc.client.call("textDocument/references", params).await?;
    let mut found = places(&those_here(&doc.client, protocol::parse_locations(&result))?, doc.encoding());
    found.sort_by(|a, b| (&a.path, a.line, a.column).cmp(&(&b.path, b.line, b.column)));
    found.dedup();
    Ok(found)
}

/// The changes renaming the symbol at the cursor to `new_name` makes.
pub async fn rename(editor: &EditorView, new_name: &str) -> Result<WorkspaceChanges, String> {
    let doc = server_for(editor, Feature::Rename)?;
    let mut params = at_cursor(editor, &doc);
    params["newName"] = json!(new_name);
    let text = editor.text();
    let result = doc.client.call("textDocument/rename", params).await?;
    if editor.text() != text {
        return Err("The document changed while the server was working; try again".to_string());
    }
    if result.is_null() {
        return Err("There is nothing to rename here".to_string());
    }
    Ok(WorkspaceChanges::from_edit(&result, doc.encoding(), &doc.client.root))
}

/// Whether `path` is in the folder `root`, once links and `..` are
/// followed. A path that does not exist yet is judged by the nearest folder
/// above it that does; a link that leads nowhere is never inside.
fn inside(path: &Path, root: &Path) -> bool {
    let Ok(root) = root.canonicalize() else { return false };
    if !path.is_absolute() || path.components().any(|c| c == std::path::Component::ParentDir) {
        return false;
    }
    let mut existing = path;
    loop {
        if let Ok(real) = existing.canonicalize() {
            return real.starts_with(&root);
        }
        if existing.symlink_metadata().is_ok() {
            return false;
        }
        match existing.parent() {
            Some(parent) => existing = parent,
            None => return false,
        }
    }
}

/// Make `changes`, each file's in the editor `open` gives for it (opening
/// it if need be), so they can be reviewed, undone, and saved. Returns the
/// files that could not be opened.
pub fn apply(changes: &WorkspaceChanges, open: impl Fn(&Path) -> Option<EditorView>) -> Vec<PathBuf> {
    let mut failed = Vec::new();
    for path in &changes.creates {
        // A file already there is left as it is; a new one is made without
        // following a link of the same name.
        let created = match path.symlink_metadata() {
            Ok(_) => Ok(()),
            Err(_) => path.parent().map_or(Ok(()), std::fs::create_dir_all).and_then(|_| {
                std::fs::OpenOptions::new().write(true).create_new(true).open(path).map(drop)
            }),
        };
        if created.is_err() {
            failed.push(path.clone());
        }
    }
    for (path, edits) in &changes.files {
        match open(path) {
            Some(editor) => editor.apply_lsp_edits(edits, changes.encoding),
            None => failed.push(path.clone()),
        }
    }
    failed
}

/// Format the document as the server's formatter would, changing only what
/// differs. Returns how many changes it made.
pub async fn format(editor: &EditorView) -> Result<usize, String> {
    let doc = server_for(editor, Feature::Formatting)?;
    let (use_tabs, width) = editor.indentation();
    let text = editor.text();
    let result = doc
        .client
        .call(
            "textDocument/formatting",
            json!({
                "textDocument": doc.identifier(),
                "options": { "tabSize": width, "insertSpaces": !use_tabs },
            }),
        )
        .await?;
    if editor.text() != text {
        return Err("The document changed while the server was formatting it; try again".to_string());
    }
    let edits = protocol::parse_text_edits(&result);
    // Keep the cursor on the same line and column, as near as can be.
    let cursor = editor.cursor_iter().map(|i| (i.line(), i.line_offset()));
    editor.apply_lsp_edits(&edits, doc.encoding());
    if let (Some((line, column)), Some(buffer)) = (cursor, editor.text_buffer()) {
        if let Some(mut iter) = buffer.iter_at_line(line) {
            let mut end = iter;
            if !end.ends_line() {
                end.forward_to_line_end();
            }
            iter.set_line_offset(column.min(end.line_offset()));
            buffer.place_cursor(&iter);
        }
    }
    Ok(edits.len())
}

/// The quick fixes, refactorings, and other changes the server offers for
/// the selection, or for the cursor's position and the problems there.
pub async fn code_actions(editor: &EditorView) -> Result<Vec<CodeAction>, String> {
    let doc = server_for(editor, Feature::CodeActions)?;
    let buffer = editor.text_buffer().ok_or("No document")?;
    let (start, end) = buffer.selection_bounds().unwrap_or_else(|| {
        let cursor = buffer.iter_at_mark(&buffer.get_insert());
        (cursor, cursor)
    });
    let encoding = doc.encoding();
    // The problems there, exactly as the server sent them.
    let diagnostics: Vec<serde_json::Value> =
        editor.lsp_diagnostics_in(start.offset(), end.offset()).into_iter().map(|d| d.raw).collect();
    let result = doc
        .client
        .call(
            "textDocument/codeAction",
            json!({
                "textDocument": doc.identifier(),
                "range": {
                    "start": editor.lsp_position(&start, encoding).to_json(),
                    "end": editor.lsp_position(&end, encoding).to_json(),
                },
                "context": { "diagnostics": diagnostics, "triggerKind": 1 },
            }),
        )
        .await?;
    Ok(protocol::parse_code_actions(&result))
}

/// Carry out `action`: make its edit, with `apply` (which returns the files
/// it could not open), then run its command. Servers may leave the edit to
/// be asked for now, and may make it by sending one back while the command
/// runs.
pub async fn run_code_action(
    editor: &EditorView,
    action: &CodeAction,
    apply: impl Fn(&WorkspaceChanges) -> Vec<PathBuf>,
) -> Result<(), String> {
    let doc = server_for(editor, Feature::CodeActions)?;
    if let Some(reason) = &action.disabled {
        return Err(reason.clone());
    }
    let mut action = action.clone();
    // An action whose edit is left to be asked for carries data for that,
    // or else has nothing to run without it.
    let unresolved = action.raw.get("data").is_some() || action.command.is_none();
    if action.edit.is_none() && unresolved && doc.client.capabilities().code_action_resolve {
        let resolved = doc.client.call("codeAction/resolve", action.raw.clone()).await?;
        if let Some(full) = protocol::parse_code_actions(&json!([resolved])).into_iter().next() {
            action = full;
        }
    }
    if action.edit.is_none() && action.command.is_none() {
        return Err(format!("{} gave nothing to do for \u{201c}{}\u{201d}", doc.client.server.name, action.title));
    }
    if let Some(edit) = &action.edit {
        let changes = WorkspaceChanges::from_edit(edit, doc.encoding(), &doc.client.root);
        let failed = apply(&changes);
        if !failed.is_empty() {
            let names: Vec<String> = failed.iter().map(|p| p.display().to_string()).collect();
            return Err(format!("Could not open {}", names.join(", ")));
        }
    }
    if let Some(command) = &action.command {
        doc.client.call("workspace/executeCommand", command.params()).await?;
    }
    Ok(())
}

/// Why signature hints are being asked for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SignatureTrigger {
    /// Asked for (Ctrl+Shift+Space), or after completing a function.
    Invoked,
    /// A trigger character such as "(" or "," was typed.
    Character(char),
    /// The text or cursor changed while hints were showing.
    Changed,
}

/// The signatures of the call the cursor is in, if it is in one.
pub async fn signature_help(
    editor: &EditorView,
    trigger: SignatureTrigger,
    showing: bool,
) -> Result<Option<SignatureHelp>, String> {
    let doc = server_for(editor, Feature::SignatureHelp)?;
    let mut params = at_cursor(editor, &doc);
    params["context"] = match trigger {
        SignatureTrigger::Invoked => json!({ "triggerKind": 1, "isRetrigger": showing }),
        SignatureTrigger::Character(c) => {
            json!({ "triggerKind": 2, "triggerCharacter": c.to_string(), "isRetrigger": showing })
        }
        SignatureTrigger::Changed => json!({ "triggerKind": 3, "isRetrigger": showing }),
    };
    let result = doc.client.call("textDocument/signatureHelp", params).await?;
    Ok(protocol::parse_signature_help(&result, doc.encoding()))
}

/// A symbol found in a project, with the server that found it.
#[derive(Clone)]
pub struct FoundSymbol {
    pub symbol: WorkspaceSymbol,
    pub client: Rc<Client>,
}

impl FoundSymbol {
    /// The project folder of the server that found it.
    pub fn root(&self) -> &Path {
        &self.client.root
    }
}

/// Most results shown for one search.
pub const MAX_SYMBOLS: usize = 300;

/// How well a symbol's name matches the query (lowercased): exactly, at
/// its start, with the letters in order, or not by name at all (servers
/// also match other ways, such as by the capitals of camelCase).
pub fn symbol_rank(name: &str, query: &str) -> u8 {
    let name = name.to_lowercase();
    if name == query {
        0
    } else if name.starts_with(query) {
        1
    } else if super::completion::match_quality(&name, query).is_some() {
        2
    } else {
        3
    }
}

/// Search the projects of the running language servers (the one following
/// `editor` first) for symbols named like `query`, best matches first.
pub async fn workspace_symbols(editor: Option<&EditorView>, query: &str) -> Result<Vec<FoundSymbol>, String> {
    let manager = manager::manager();
    let clients: Vec<Rc<Client>> =
        manager.running_clients(editor).into_iter().filter(|c| c.capabilities().workspace_symbol).collect();
    if clients.is_empty() {
        let own = editor.and_then(|e| manager.client_of(e));
        return Err(match (&own, editor.and_then(|e| e.lsp_note())) {
            _ if !manager.enabled() => "Language servers are turned off in Preferences".to_string(),
            (Some(client), _) if client.state() == super::client::State::Starting => {
                format!("{} is still starting; try again in a moment", client.server.name)
            }
            (Some(client), _) if client.state() == super::client::State::Ready => {
                format!("{} cannot search for symbols", client.server.name)
            }
            (_, Some(note)) => note,
            _ => "No language server is running: open one of the project's source files first".to_string(),
        });
    }
    // Ask them all at once, then gather the answers.
    let asked: Vec<_> = clients
        .iter()
        .map(|client| (client.clone(), client.call("workspace/symbol", json!({ "query": query }))))
        .collect();
    let mut found = Vec::new();
    let mut errors = Vec::new();
    for (client, answer) in asked {
        match answer.await {
            Ok(result) => found.extend(
                protocol::parse_workspace_symbols(&result).into_iter().map(|symbol| FoundSymbol { symbol, client: client.clone() }),
            ),
            Err(e) => errors.push(format!("{}: {}", client.server.name, e)),
        }
    }
    if found.is_empty() && !errors.is_empty() {
        return Err(errors.join("; "));
    }
    let query = query.to_lowercase();
    // A stable sort keeps each server's own order among equals.
    found.sort_by_key(|f| symbol_rank(&f.symbol.name, &query));
    found.truncate(MAX_SYMBOLS);
    Ok(found)
}

/// Where `found` is, asking its server if it left that out.
pub async fn locate(found: &FoundSymbol) -> Result<Place, String> {
    let mut symbol = found.symbol.clone();
    if symbol.range.is_none() && found.client.capabilities().workspace_symbol_resolve {
        let resolved = found.client.call("workspaceSymbol/resolve", symbol.raw.clone()).await?;
        if let Some(full) = protocol::parse_workspace_symbols(&json!([resolved])).into_iter().next() {
            symbol = full;
        }
    }
    // Without a place, the top of its file.
    let range = symbol.range.unwrap_or_default();
    let location = Location { path: symbol.path.clone(), range };
    places(&those_here(&found.client, vec![location])?, found.client.capabilities().encoding).pop().ok_or_else(|| "Not found".to_string())
}

/// The document's outline as the server sees it, with the server's name
/// and the encoding of its positions.
pub async fn document_symbols(editor: &EditorView) -> Result<(Vec<OutlineSymbol>, String, Encoding), String> {
    let doc = server_for(editor, Feature::DocumentSymbols)?;
    let result = doc.client.call("textDocument/documentSymbol", json!({ "textDocument": doc.identifier() })).await?;
    Ok((protocol::parse_document_symbols(&result), doc.client.server.name.clone(), doc.encoding()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::test_support::TempTree;
    use protocol::path_to_uri as uri;

    /// A server's edit reaches nothing outside its folder, however the path
    /// is spelled, and never empties a file. Measured on disk.
    #[test]
    fn servers_change_only_their_own_folder() {
        let tree = TempTree::new(&[]);
        tree.write("project/a.c", "int a;\n");
        tree.write("outside.txt", "mine\n");
        let root = tree.path().join("project");
        let outside = tree.path().join("outside.txt");
        std::os::unix::fs::symlink(&outside, root.join("link.txt")).unwrap();
        std::os::unix::fs::symlink(tree.path().join("made-by-server.txt"), root.join("dangling.txt")).unwrap();

        let edit = |path: &Path| json!({
            "textDocument": { "uri": uri(path), "version": null },
            "edits": [{ "range": { "start": { "line": 0, "character": 0 }, "end": { "line": 0, "character": 0 } }, "newText": "x" }],
        });
        let create = |path: &Path, overwrite: bool| json!({ "kind": "create", "uri": uri(path), "options": { "overwrite": overwrite } });
        let sneaky = PathBuf::from(format!("{}/../outside.txt", root.display()));
        let escaping = PathBuf::from(format!("{}/missing/../../escaped.c", root.display()));
        let changes = WorkspaceChanges::from_edit(
            &json!({ "documentChanges": [
                edit(&root.join("a.c")),
                edit(&outside),
                edit(&sneaky),
                edit(&root.join("link.txt")),
                create(&root.join("new/b.c"), false),
                edit(&root.join("new/b.c")),
                create(&root.join("a.c"), true),
                create(&tree.path().join("elsewhere.c"), false),
                create(&root.join("dangling.txt"), false),
                create(&escaping, false),
            ] }),
            Encoding::Utf16,
            &root,
        );
        let files: Vec<&PathBuf> = changes.files.iter().map(|(path, _)| path).collect();
        assert_eq!(files, [&root.join("new/b.c")], "a.c's edit went with its refused overwrite");
        assert_eq!(changes.creates, [root.join("new/b.c")]);
        assert_eq!(changes.skipped, 7);

        let failed = apply(&changes, |_| None);
        assert_eq!(failed, [root.join("new/b.c")], "no editor to open it in");
        assert_eq!(std::fs::read_to_string(root.join("new/b.c")).unwrap(), "");
        assert_eq!(std::fs::read_to_string(root.join("a.c")).unwrap(), "int a;\n");
        assert_eq!(std::fs::read_to_string(&outside).unwrap(), "mine\n");
        assert!(!tree.path().join("elsewhere.c").exists());
        assert!(!tree.path().join("escaped.c").exists());
        assert!(!tree.path().join("made-by-server.txt").exists());

        // Making files never follows a link, nor empties one already there.
        let direct = WorkspaceChanges {
            creates: vec![root.join("dangling.txt"), root.join("a.c")],
            files: Vec::new(),
            skipped: 0,
            encoding: Encoding::Utf16,
        };
        apply(&direct, |_| None);
        assert!(!tree.path().join("made-by-server.txt").exists());
        assert_eq!(std::fs::read_to_string(root.join("a.c")).unwrap(), "int a;\n");
    }
}
