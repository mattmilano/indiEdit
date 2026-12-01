//! Asking the language server about the code: where a symbol is defined,
//! where it is used, renaming it everywhere, and formatting a document.
//!
//! These return what the server said, in the editor's terms (lines and
//! character columns); the window decides how to show it.

use super::manager::{self, Doc};
use super::protocol::{self, Encoding, Location, TextEdit};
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

/// The changes a rename makes, by file.
#[derive(Debug)]
pub struct WorkspaceChanges {
    pub files: Vec<(PathBuf, Vec<TextEdit>)>,
    /// Changes indiEdit cannot make, such as renaming files.
    pub skipped: usize,
    pub encoding: Encoding,
}

impl WorkspaceChanges {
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

/// Where the symbol at the cursor is defined (several places, for some
/// symbols in some languages).
pub async fn definition(editor: &EditorView) -> Result<Vec<Place>, String> {
    let doc = server_for(editor, Feature::Definition)?;
    let result = doc.client.call("textDocument/definition", at_cursor(editor, &doc)).await?;
    Ok(places(&protocol::parse_locations(&result), doc.encoding()))
}

/// Everywhere the symbol at the cursor is used, its definition included, in
/// file and line order.
pub async fn references(editor: &EditorView) -> Result<Vec<Place>, String> {
    let doc = server_for(editor, Feature::References)?;
    let mut params = at_cursor(editor, &doc);
    params["context"] = json!({ "includeDeclaration": true });
    let result = doc.client.call("textDocument/references", params).await?;
    let mut found = places(&protocol::parse_locations(&result), doc.encoding());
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
    let (files, skipped) = protocol::parse_workspace_edit(&result);
    Ok(WorkspaceChanges { files, skipped, encoding: doc.encoding() })
}

/// Make `changes`, each file's in the editor `open` gives for it (opening
/// it if need be), so they can be reviewed, undone, and saved. Returns the
/// files that could not be opened.
pub fn apply(changes: &WorkspaceChanges, open: impl Fn(&Path) -> Option<EditorView>) -> Vec<PathBuf> {
    let mut failed = Vec::new();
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
