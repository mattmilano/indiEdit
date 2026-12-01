//! The Language Server Protocol's wire format and data, as far as indiEdit
//! uses them: message framing, file URIs, positions, and the replies to the
//! requests indiEdit makes.
//!
//! Positions are the subtle part. LSP counts a line's characters in UTF-16
//! code units unless client and server agree otherwise, while GTK counts
//! Unicode characters, so "é" and "😀" need converting. indiEdit offers UTF-32
//! (which matches GTK) and falls back to UTF-16, or UTF-8 if a server insists.
//!
//! This module is UI-free and unit-tested.

use serde_json::{json, Value};
use std::io::{self, BufRead};
use std::path::{Path, PathBuf};

// ---------------------------------------------------------------- framing --

/// A message ready to write: a `Content-Length` header, then the JSON body.
pub fn encode_message(message: &Value) -> Vec<u8> {
    let body = message.to_string();
    let mut out = format!("Content-Length: {}\r\n\r\n", body.len()).into_bytes();
    out.extend_from_slice(body.as_bytes());
    out
}

/// Read the next message, or `None` at the end of the stream.
pub fn read_message(reader: &mut impl BufRead) -> io::Result<Option<Value>> {
    let mut length = None;
    let mut line = String::new();
    loop {
        line.clear();
        if reader.read_line(&mut line)? == 0 {
            return Ok(None);
        }
        let header = line.trim_end();
        if header.is_empty() {
            if length.is_some() {
                break;
            }
            continue; // stray blank line between messages
        }
        if let Some((name, value)) = header.split_once(':') {
            if name.trim().eq_ignore_ascii_case("content-length") {
                length = value.trim().parse::<usize>().ok();
            }
        }
    }
    let length = length.unwrap_or(0);
    let mut body = vec![0; length];
    reader.read_exact(&mut body)?;
    serde_json::from_slice(&body).map(Some).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))
}

// ------------------------------------------------------------------- URIs --

/// A `file://` URI for `path`, percent-encoding everything but unreserved
/// characters and slashes.
pub fn path_to_uri(path: &Path) -> String {
    use std::os::unix::ffi::OsStrExt;
    let mut uri = String::from("file://");
    for &byte in path.as_os_str().as_bytes() {
        if byte.is_ascii_alphanumeric() || b"-._~/".contains(&byte) {
            uri.push(byte as char);
        } else {
            uri.push_str(&format!("%{:02X}", byte));
        }
    }
    uri
}

/// The path a `file://` URI names, or `None` for any other kind of URI.
pub fn uri_to_path(uri: &str) -> Option<PathBuf> {
    use std::os::unix::ffi::OsStringExt;
    let rest = uri.strip_prefix("file://")?;
    // "file://localhost/x" and "file:///x" both name /x.
    let rest = rest.strip_prefix("localhost").unwrap_or(rest);
    if !rest.starts_with('/') {
        return None;
    }
    let bytes = rest.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            let hex = |b: u8| (b as char).to_digit(16);
            if let (Some(high), Some(low)) = (hex(bytes[i + 1]), hex(bytes[i + 2])) {
                out.push((high * 16 + low) as u8);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    Some(PathBuf::from(std::ffi::OsString::from_vec(out)))
}

// -------------------------------------------------------------- positions --

/// How a position's `character` counts within a line.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Encoding {
    Utf8,
    /// The protocol's default.
    #[default]
    Utf16,
    /// One per Unicode character, as GTK counts.
    Utf32,
}

impl Encoding {
    fn from_name(name: &str) -> Option<Self> {
        match name {
            "utf-8" => Some(Encoding::Utf8),
            "utf-16" => Some(Encoding::Utf16),
            "utf-32" => Some(Encoding::Utf32),
            _ => None,
        }
    }

    fn units(self, c: char) -> u32 {
        match self {
            Encoding::Utf8 => c.len_utf8() as u32,
            Encoding::Utf16 => c.len_utf16() as u32,
            Encoding::Utf32 => 1,
        }
    }
}

/// The protocol's column for character `chars` of `line`.
pub fn to_lsp_column(line: &str, chars: usize, encoding: Encoding) -> u32 {
    line.chars().take(chars).map(|c| encoding.units(c)).sum()
}

/// The character offset in `line` of the protocol's `column`. A column
/// inside a character (half a surrogate pair) rounds down; one past the end
/// is the end of the line.
pub fn from_lsp_column(line: &str, column: u32, encoding: Encoding) -> usize {
    let mut units = 0;
    for (index, c) in line.chars().enumerate() {
        units += encoding.units(c);
        if units > column {
            return index;
        }
    }
    line.chars().count()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct Position {
    pub line: u32,
    pub character: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct Range {
    pub start: Position,
    pub end: Position,
}

impl Position {
    pub fn to_json(self) -> Value {
        json!({ "line": self.line, "character": self.character })
    }

    fn parse(value: &Value) -> Option<Self> {
        Some(Position {
            line: value.get("line")?.as_u64()? as u32,
            character: value.get("character")?.as_u64()? as u32,
        })
    }
}

impl Range {
    fn parse(value: &Value) -> Option<Self> {
        Some(Range { start: Position::parse(value.get("start")?)?, end: Position::parse(value.get("end")?)? })
    }
}

// ----------------------------------------------------------- capabilities --

/// What a server said it can do, in reply to `initialize`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Capabilities {
    pub encoding: Encoding,
    pub completion: bool,
    pub completion_triggers: Vec<String>,
    pub hover: bool,
    pub definition: bool,
    pub references: bool,
    pub rename: bool,
    pub formatting: bool,
    /// Whether it wants `didSave` notifications.
    pub save: bool,
}

/// Read the `capabilities` of an `initialize` result.
pub fn parse_capabilities(result: &Value) -> Capabilities {
    let caps = &result["capabilities"];
    // A provider is "on" if present and not `false`.
    let on = |key: &str| !matches!(caps.get(key), None | Some(Value::Null) | Some(Value::Bool(false)));
    let save = match &caps["textDocumentSync"] {
        Value::Object(sync) => !matches!(sync.get("save"), None | Some(Value::Null) | Some(Value::Bool(false))),
        _ => false,
    };
    Capabilities {
        encoding: caps["positionEncoding"].as_str().and_then(Encoding::from_name).unwrap_or_default(),
        completion: on("completionProvider"),
        completion_triggers: caps["completionProvider"]["triggerCharacters"]
            .as_array()
            .map(|a| a.iter().filter_map(|t| t.as_str().map(str::to_string)).collect())
            .unwrap_or_default(),
        hover: on("hoverProvider"),
        definition: on("definitionProvider"),
        references: on("referencesProvider"),
        rename: on("renameProvider"),
        formatting: on("documentFormattingProvider"),
        save,
    }
}

/// The client capabilities indiEdit declares.
pub fn client_capabilities() -> Value {
    json!({
        "general": { "positionEncodings": ["utf-32", "utf-16", "utf-8"] },
        "textDocument": {
            "synchronization": { "didSave": true, "willSave": false, "willSaveWaitUntil": false },
            "publishDiagnostics": { "relatedInformation": false, "versionSupport": true },
            "completion": {
                "completionItem": {
                    "snippetSupport": true,
                    "documentationFormat": ["markdown", "plaintext"],
                    "labelDetailsSupport": true,
                    "insertReplaceSupport": false
                },
                "contextSupport": true
            },
            "hover": { "contentFormat": ["markdown", "plaintext"] },
            "definition": { "linkSupport": true },
            "references": {},
            "rename": { "prepareSupport": false },
            "formatting": {}
        },
        "workspace": { "workspaceFolders": true, "configuration": true, "applyEdit": false },
        "window": { "workDoneProgress": true, "showMessage": {} }
    })
}

// ----------------------------------------------------------- diagnostics --

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Severity {
    Error,
    Warning,
    Information,
    Hint,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Diagnostic {
    pub range: Range,
    pub severity: Severity,
    pub message: String,
    /// The tool that reported it ("rustc", "Pyright"), and its code.
    pub source: Option<String>,
    pub code: Option<String>,
}

impl Diagnostic {
    /// The message as shown to the user: "message (source code)".
    pub fn describe(&self) -> String {
        let origin = match (&self.source, &self.code) {
            (Some(s), Some(c)) => format!(" ({} {})", s, c),
            (Some(s), None) => format!(" ({})", s),
            (None, Some(c)) => format!(" ({})", c),
            (None, None) => String::new(),
        };
        format!("{}{}", self.message.trim_end(), origin)
    }
}

/// The file and diagnostics of a `textDocument/publishDiagnostics`.
pub fn parse_diagnostics(params: &Value) -> Option<(PathBuf, Vec<Diagnostic>)> {
    let path = uri_to_path(params["uri"].as_str()?)?;
    let list = params["diagnostics"].as_array()?;
    let diagnostics = list
        .iter()
        .filter_map(|d| {
            Some(Diagnostic {
                range: Range::parse(&d["range"])?,
                severity: match d["severity"].as_u64() {
                    Some(2) => Severity::Warning,
                    Some(3) => Severity::Information,
                    Some(4) => Severity::Hint,
                    // Unspecified counts as an error, as most clients do.
                    _ => Severity::Error,
                },
                message: d["message"].as_str()?.to_string(),
                source: d["source"].as_str().map(str::to_string),
                code: match &d["code"] {
                    Value::String(s) => Some(s.clone()),
                    Value::Number(n) => Some(n.to_string()),
                    _ => None,
                },
            })
        })
        .collect();
    Some((path, diagnostics))
}

// ------------------------------------------------------------- locations --

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Location {
    pub path: PathBuf,
    pub range: Range,
}

/// The locations in a `definition` or `references` result: a `Location`, a
/// list of them, a list of `LocationLink`s, or null.
pub fn parse_locations(result: &Value) -> Vec<Location> {
    let one = |v: &Value| -> Option<Location> {
        if let Some(target) = v.get("targetUri") {
            // A LocationLink: the selection range is the name itself.
            let range = v.get("targetSelectionRange").or_else(|| v.get("targetRange"))?;
            return Some(Location { path: uri_to_path(target.as_str()?)?, range: Range::parse(range)? });
        }
        Some(Location { path: uri_to_path(v["uri"].as_str()?)?, range: Range::parse(&v["range"])? })
    };
    match result {
        Value::Array(items) => items.iter().filter_map(one).collect(),
        Value::Object(_) => one(result).into_iter().collect(),
        _ => Vec::new(),
    }
}

// ----------------------------------------------------------------- edits --

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TextEdit {
    pub range: Range,
    pub new_text: String,
}

/// A list of `TextEdit`s (as from `formatting`), or nothing.
pub fn parse_text_edits(result: &Value) -> Vec<TextEdit> {
    result
        .as_array()
        .map(|edits| {
            edits
                .iter()
                .filter_map(|e| {
                    Some(TextEdit { range: Range::parse(&e["range"])?, new_text: e["newText"].as_str()?.to_string() })
                })
                .collect()
        })
        .unwrap_or_default()
}

/// The text edits of a `WorkspaceEdit`, per file. Edits come either as a
/// `changes` map or as `documentChanges`; file creations, renames, and
/// deletions are not supported and are left out (and counted).
pub fn parse_workspace_edit(edit: &Value) -> (Vec<(PathBuf, Vec<TextEdit>)>, usize) {
    let mut files = Vec::new();
    let mut unsupported = 0;
    if let Some(changes) = edit["documentChanges"].as_array() {
        for change in changes {
            match change.get("textDocument").and_then(|d| d["uri"].as_str()).and_then(uri_to_path) {
                Some(path) => files.push((path, parse_text_edits(&change["edits"]))),
                None => unsupported += 1,
            }
        }
    } else if let Some(changes) = edit["changes"].as_object() {
        for (uri, edits) in changes {
            if let Some(path) = uri_to_path(uri) {
                files.push((path, parse_text_edits(edits)));
            }
        }
        files.sort_by(|a, b| a.0.cmp(&b.0));
    }
    (files, unsupported)
}

// ------------------------------------------------------------ completion --

#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct CompletionItem {
    pub label: String,
    /// The protocol's CompletionItemKind (3 function, 6 variable, ...).
    pub kind: Option<u32>,
    pub detail: Option<String>,
    pub documentation: Option<String>,
    /// What typed text is matched against.
    pub filter_text: String,
    pub sort_text: String,
    /// The text to insert, which is a snippet (`$1`, `${1:name}`) if
    /// `is_snippet`.
    pub insert_text: String,
    pub is_snippet: bool,
    /// The range to replace, if the server gave one; otherwise the word
    /// being typed.
    pub edit_range: Option<Range>,
    /// More edits, such as adding an import.
    pub additional_edits: Vec<TextEdit>,
}

/// The items of a `completion` result: a list, a `CompletionList`, or null.
pub fn parse_completion(result: &Value) -> Vec<CompletionItem> {
    let items = match result {
        Value::Array(items) => items,
        Value::Object(_) => match result["items"].as_array() {
            Some(items) => items,
            None => return Vec::new(),
        },
        _ => return Vec::new(),
    };
    items
        .iter()
        .filter_map(|item| {
            // clangd pads labels with a space (or a "•") for its own display.
            let label = item["label"].as_str()?.trim().trim_start_matches('\u{2022}').trim().to_string();
            let edit = &item["textEdit"];
            // A textEdit is either { range, newText } or, for insert/replace
            // support, { insert, replace, newText }.
            let edit_range = Range::parse(&edit["range"]).or_else(|| Range::parse(&edit["replace"]));
            let insert_text = edit["newText"]
                .as_str()
                .or_else(|| item["insertText"].as_str())
                .unwrap_or(&label)
                .to_string();
            Some(CompletionItem {
                kind: item["kind"].as_u64().map(|k| k as u32),
                detail: item["detail"].as_str().map(str::to_string).or_else(|| {
                    item["labelDetails"]["detail"].as_str().map(|d| d.trim().to_string())
                }),
                documentation: markup_text(&item["documentation"]),
                filter_text: item["filterText"].as_str().unwrap_or(&label).to_string(),
                sort_text: item["sortText"].as_str().unwrap_or(&label).to_string(),
                is_snippet: item["insertTextFormat"].as_u64() == Some(2),
                insert_text,
                edit_range,
                additional_edits: parse_text_edits(&item["additionalTextEdits"]),
                label,
            })
        })
        .collect()
}

/// A GtkSourceView icon name for a CompletionItemKind, if one fits.
pub fn completion_icon(kind: Option<u32>) -> Option<&'static str> {
    Some(match kind? {
        2 => "lang-method-symbolic",
        3 | 4 => "lang-function-symbolic",
        5 | 10 => "lang-struct-field-symbolic",
        6 | 12 => "lang-variable-symbolic",
        7 | 8 => "lang-class-symbolic",
        9 => "lang-namespace-symbolic",
        13 => "lang-enum-symbolic",
        20 => "lang-enum-value-symbolic",
        21 => "lang-define-symbolic",
        22 => "lang-struct-symbolic",
        25 => "lang-typedef-symbolic",
        _ => return None,
    })
}

// ----------------------------------------------------------------- hover --

/// A `hover` result as Pango markup (bold headings, code in monospace), or
/// `None` if it has no text.
pub fn parse_hover_markup(result: &Value) -> Option<String> {
    let part = |value: &Value| -> Option<String> {
        match value {
            // A bare MarkedString is Markdown.
            Value::String(s) => Some(markdown_to_markup(s)),
            Value::Object(o) => {
                let text = o.get("value")?.as_str()?;
                Some(match o.get("kind").and_then(|k| k.as_str()) {
                    Some("markdown") => markdown_to_markup(text),
                    Some(_) => glib::markup_escape_text(text.trim()).to_string(),
                    // A MarkedString { language, value } is code.
                    None => format!("<tt>{}</tt>", glib::markup_escape_text(text.trim())),
                })
            }
            _ => None,
        }
    };
    let text = match &result["contents"] {
        Value::Array(parts) => parts.iter().filter_map(part).filter(|p| !p.is_empty()).collect::<Vec<_>>().join("\n\n"),
        contents => part(contents)?,
    };
    let text = text.trim().to_string();
    (!text.is_empty()).then_some(text)
}

/// Markdown as Pango markup: headings and **strong** text in bold, code
/// in monospace, links reduced to their text, everything else escaped.
pub fn markdown_to_markup(markdown: &str) -> String {
    static LINK: once_cell::sync::Lazy<regex::Regex> =
        once_cell::sync::Lazy::new(|| regex::Regex::new(r"\[([^\]]*)\]\((?:[^()]|\([^()]*\))*\)").unwrap());
    let mut out: Vec<String> = Vec::new();
    let mut in_code = false;
    for line in markdown.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with("```") {
            in_code = !in_code;
            continue;
        }
        if in_code {
            out.push(format!("<tt>{}</tt>", glib::markup_escape_text(line.trim_end())));
            continue;
        }
        if trimmed == "---" || trimmed == "***" || trimmed == "___" {
            out.push(String::new());
            continue;
        }
        let line = LINK.replace_all(line.trim_end(), "$1");
        let heading = line.trim_start().strip_prefix('#').map(|h| h.trim_start_matches('#').trim());
        out.push(match heading {
            Some(heading) => format!("<b>{}</b>", inline_markup(heading)),
            None => inline_markup(&line),
        });
    }
    let mut result: Vec<String> = Vec::new();
    for line in out {
        if line.is_empty() && result.last().is_some_and(|l| l.is_empty()) {
            continue;
        }
        result.push(line);
    }
    result.join("\n").trim().to_string()
}

/// One line of Markdown text as Pango markup.
fn inline_markup(line: &str) -> String {
    let mut out = String::with_capacity(line.len() + 16);
    let mut bold = false;
    let mut chars = line.chars().peekable();
    let escape = |c: char, out: &mut String| match c {
        '&' => out.push_str("&amp;"),
        '<' => out.push_str("&lt;"),
        '>' => out.push_str("&gt;"),
        _ => out.push(c),
    };
    while let Some(c) = chars.next() {
        match c {
            '\\' if chars.peek().is_some_and(|n| n.is_ascii_punctuation()) => escape(chars.next().unwrap(), &mut out),
            '`' => {
                let code: String = chars.by_ref().take_while(|&c| c != '`').collect();
                out.push_str("<tt>");
                code.chars().for_each(|c| escape(c, &mut out));
                out.push_str("</tt>");
            }
            '*' if chars.peek() == Some(&'*') => {
                chars.next();
                out.push_str(if bold { "</b>" } else { "<b>" });
                bold = !bold;
            }
            _ => escape(c, &mut out),
        }
    }
    if bold {
        out.push_str("</b>");
    }
    out
}

/// Plain text from a `MarkupContent`, a `MarkedString`, or a string.
fn markup_text(value: &Value) -> Option<String> {
    match value {
        Value::String(s) => Some(s.clone()),
        Value::Object(o) => {
            let text = o.get("value")?.as_str()?;
            match o.get("kind").and_then(|k| k.as_str()) {
                Some("markdown") => Some(markdown_to_plain(text)),
                // A MarkedString { language, value } is code.
                _ => Some(text.to_string()),
            }
        }
        _ => None,
    }
}

/// Markdown made readable as plain text: code fences and rules dropped,
/// emphasis markers and backslash escapes removed, links reduced to their
/// text.
pub fn markdown_to_plain(markdown: &str) -> String {
    let mut out = Vec::new();
    for line in markdown.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with("```") {
            continue;
        }
        if trimmed == "---" || trimmed == "***" || trimmed == "___" {
            out.push(String::new());
            continue;
        }
        let mut text = String::with_capacity(line.len());
        let mut chars = line.chars().peekable();
        while let Some(c) = chars.next() {
            match c {
                '\\' if chars.peek().is_some_and(|n| n.is_ascii_punctuation()) => text.push(chars.next().unwrap()),
                '*' | '`' => {}
                '_' if chars.peek() == Some(&'_') => {
                    chars.next();
                }
                _ => text.push(c),
            }
        }
        // [text](url) -> text
        static LINK: once_cell::sync::Lazy<regex::Regex> =
            once_cell::sync::Lazy::new(|| regex::Regex::new(r"\[([^\]]*)\]\([^)]*\)").unwrap());
        out.push(LINK.replace_all(&text, "$1").to_string());
    }
    // Collapse runs of blank lines.
    let mut result: Vec<String> = Vec::new();
    for line in out {
        if line.trim().is_empty() && result.last().is_some_and(|l| l.trim().is_empty()) {
            continue;
        }
        result.push(line);
    }
    result.join("\n").trim().to_string()
}

/// A snippet as plain text, for when it cannot be inserted as a snippet:
/// placeholders keep their default text, and the result says where the
/// cursor should go (the first tab stop, as a character offset).
pub fn snippet_to_plain(snippet: &str) -> (String, Option<usize>) {
    let mut out = String::new();
    let mut cursor: Option<(u32, usize)> = None;
    let mut chars = snippet.chars().peekable();
    let note_stop = |number: u32, at: usize, cursor: &mut Option<(u32, usize)>| {
        // $0 is the final position; prefer $1, then the lowest number.
        let rank = if number == 0 { u32::MAX } else { number };
        if cursor.map_or(true, |(r, _)| rank < r) {
            *cursor = Some((rank, at));
        }
    };
    while let Some(c) = chars.next() {
        match c {
            '\\' => {
                if let Some(next) = chars.next() {
                    out.push(next);
                }
            }
            '$' => {
                if chars.peek() == Some(&'{') {
                    chars.next();
                    let mut number = String::new();
                    while let Some(d) = chars.peek().copied().filter(char::is_ascii_digit) {
                        number.push(d);
                        chars.next();
                    }
                    let at = out.chars().count();
                    note_stop(number.parse().unwrap_or(0), at, &mut cursor);
                    // ${1:default} or ${1|a,b|}: keep the default or first choice.
                    let mut depth = 1;
                    let choice = chars.peek() == Some(&'|');
                    if matches!(chars.peek(), Some(':') | Some('|')) {
                        chars.next();
                    }
                    let mut first_choice_done = false;
                    while let Some(d) = chars.next() {
                        match d {
                            '{' => depth += 1,
                            '}' => {
                                depth -= 1;
                                if depth == 0 {
                                    break;
                                }
                            }
                            '\\' => {
                                if let Some(n) = chars.next() {
                                    out.push(n);
                                }
                                continue;
                            }
                            ',' | '|' if choice => {
                                first_choice_done = true;
                                continue;
                            }
                            '$' => continue,
                            _ => {}
                        }
                        if !(choice && first_choice_done) && depth >= 1 && d != '{' {
                            out.push(d);
                        }
                    }
                } else if chars.peek().is_some_and(char::is_ascii_digit) {
                    let mut number = String::new();
                    while let Some(d) = chars.peek().copied().filter(char::is_ascii_digit) {
                        number.push(d);
                        chars.next();
                    }
                    let at = out.chars().count();
                    note_stop(number.parse().unwrap_or(0), at, &mut cursor);
                } else {
                    out.push('$');
                }
            }
            _ => out.push(c),
        }
    }
    (out, cursor.map(|(_, at)| at))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn framing_round_trips() {
        let a = json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"text": "héllo"}});
        let b = json!({"jsonrpc": "2.0", "method": "exit"});
        let mut stream = encode_message(&a);
        stream.extend(encode_message(&b));
        let mut reader = io::BufReader::new(&stream[..]);
        assert_eq!(read_message(&mut reader).unwrap(), Some(a));
        assert_eq!(read_message(&mut reader).unwrap(), Some(b));
        assert_eq!(read_message(&mut reader).unwrap(), None);
    }

    #[test]
    fn framing_tolerates_extra_headers() {
        let stream = b"Content-Type: application/vscode-jsonrpc; charset=utf-8\r\ncontent-length: 2\r\n\r\n{}";
        assert_eq!(read_message(&mut io::BufReader::new(&stream[..])).unwrap(), Some(json!({})));
    }

    #[test]
    fn uris() {
        let path = Path::new("/home/me/my project/naïve#1.rs");
        let uri = path_to_uri(path);
        assert_eq!(uri, "file:///home/me/my%20project/na%C3%AFve%231.rs");
        assert_eq!(uri_to_path(&uri).as_deref(), Some(path));
        assert_eq!(uri_to_path("file://localhost/etc/hosts").as_deref(), Some(Path::new("/etc/hosts")));
        assert_eq!(uri_to_path("https://example.com/x"), None);
        assert_eq!(uri_to_path("file:///trailing%"), Some(PathBuf::from("/trailing%")));
    }

    #[test]
    fn columns_in_each_encoding() {
        // "é" is 2 bytes and 1 UTF-16 unit; "😀" is 4 bytes and 2 units.
        let line = "é😀x";
        assert_eq!(to_lsp_column(line, 3, Encoding::Utf32), 3);
        assert_eq!(to_lsp_column(line, 3, Encoding::Utf16), 4);
        assert_eq!(to_lsp_column(line, 3, Encoding::Utf8), 7);
        assert_eq!(from_lsp_column(line, 3, Encoding::Utf16), 2, "x is after é and the surrogate pair");
        assert_eq!(from_lsp_column(line, 6, Encoding::Utf8), 2);
        assert_eq!(from_lsp_column(line, 2, Encoding::Utf16), 1, "mid-pair rounds down");
        assert_eq!(from_lsp_column(line, 99, Encoding::Utf16), 3, "past the end is the end");
        for encoding in [Encoding::Utf8, Encoding::Utf16, Encoding::Utf32] {
            for chars in 0..=3 {
                assert_eq!(from_lsp_column(line, to_lsp_column(line, chars, encoding), encoding), chars);
            }
        }
    }

    #[test]
    fn capabilities_from_real_servers() {
        // rust-analyzer agrees to UTF-32; clangd says nothing (UTF-16).
        let ra = json!({"capabilities": {"positionEncoding": "utf-32",
            "textDocumentSync": {"openClose": true, "change": 2, "save": {}},
            "completionProvider": {"triggerCharacters": [":", ".", "'", "("]},
            "hoverProvider": true, "definitionProvider": true, "referencesProvider": true,
            "renameProvider": {"prepareProvider": true}, "documentFormattingProvider": true}});
        let caps = parse_capabilities(&ra);
        assert_eq!(caps.encoding, Encoding::Utf32);
        assert!(caps.completion && caps.hover && caps.definition && caps.references && caps.rename);
        assert!(caps.formatting && caps.save);
        assert_eq!(caps.completion_triggers, vec![":", ".", "'", "("]);

        let pyright = json!({"capabilities": {"textDocumentSync": 2, "hoverProvider": true,
            "completionProvider": {"triggerCharacters": [".", "["]}, "documentFormattingProvider": false}});
        let caps = parse_capabilities(&pyright);
        assert_eq!(caps.encoding, Encoding::Utf16);
        assert!(!caps.formatting && !caps.rename && !caps.save);
    }

    #[test]
    fn diagnostics_from_real_servers() {
        let params = json!({"uri": "file:///tmp/a.py", "version": 1, "diagnostics": [
            {"range": {"start": {"line": 7, "character": 3}, "end": {"line": 7, "character": 5}},
             "message": "\"pa\" is not a known attribute of module \"os\"", "severity": 1,
             "code": "reportAttributeAccessIssue", "source": "Pyright"},
            {"range": {"start": {"line": 0, "character": 0}, "end": {"line": 0, "character": 18}},
             "message": "Included header stdio.h is not used directly (fix available)", "severity": 2,
             "source": "clangd", "code": "unused-includes", "tags": [1]},
            {"range": {"start": {"line": 6, "character": 20}, "end": {"line": 6, "character": 28}},
             "message": "mismatched types\nexpected `String`, found `i32`", "code": "E0308", "source": "rustc"}]});
        let (path, found) = parse_diagnostics(&params).unwrap();
        assert_eq!(path, PathBuf::from("/tmp/a.py"));
        assert_eq!(found.len(), 3);
        assert_eq!(found[0].severity, Severity::Error);
        assert_eq!(found[1].severity, Severity::Warning);
        assert_eq!(found[2].severity, Severity::Error, "no severity counts as an error");
        assert_eq!(found[0].range.start, Position { line: 7, character: 3 });
        assert_eq!(found[2].describe(), "mismatched types\nexpected `String`, found `i32` (rustc E0308)");
    }

    #[test]
    fn locations_and_links() {
        let links = json!([{"originSelectionRange": {"start": {"line": 6, "character": 20}, "end": {"line": 6, "character": 24}},
            "targetUri": "file:///r/src/main.rs",
            "targetRange": {"start": {"line": 2, "character": 0}, "end": {"line": 2, "character": 39}},
            "targetSelectionRange": {"start": {"line": 2, "character": 3}, "end": {"line": 2, "character": 7}}}]);
        assert_eq!(
            parse_locations(&links),
            vec![Location {
                path: "/r/src/main.rs".into(),
                range: Range { start: Position { line: 2, character: 3 }, end: Position { line: 2, character: 7 } }
            }]
        );
        let single = json!({"uri": "file:///a.py", "range": {"start": {"line": 2, "character": 4}, "end": {"line": 2, "character": 9}}});
        assert_eq!(parse_locations(&single).len(), 1);
        assert!(parse_locations(&Value::Null).is_empty());
        assert!(parse_locations(&json!([])).is_empty());
    }

    #[test]
    fn completion_items_from_real_servers() {
        // clangd: padded label, textEdit.
        let clangd = json!([{"detail": "int", "filterText": "x", "insertText": "x", "insertTextFormat": 1, "kind": 5,
            "label": " x", "sortText": "407d8856x",
            "textEdit": {"newText": "x", "range": {"end": {"character": 7, "line": 5}, "start": {"character": 7, "line": 5}}}}]);
        let item = &parse_completion(&clangd)[0];
        assert_eq!(item.label, "x");
        assert_eq!(item.insert_text, "x");
        assert_eq!(item.edit_range.unwrap().start, Position { line: 5, character: 7 });
        assert_eq!(item.detail.as_deref(), Some("int"));

        // Pyright: a label and nothing else.
        let pyright = json!({"isIncomplete": false, "items": [{"label": "__path__", "kind": 6, "sortText": "14.9999.__path__"}]});
        let item = &parse_completion(&pyright)[0];
        assert_eq!((item.insert_text.as_str(), item.filter_text.as_str()), ("__path__", "__path__"));
        assert_eq!(item.edit_range, None);

        // gopls: a snippet with markdown documentation.
        let gopls = json!([{"label": "Print", "kind": 3, "detail": "func(a ...any) (n int, err error)",
            "documentation": {"kind": "markdown", "value": "Print formats using the **default** formats.\n"},
            "insertTextFormat": 2,
            "textEdit": {"range": {"start": {"line": 8, "character": 5}, "end": {"line": 8, "character": 7}}, "newText": "Print(${1:})"}}]);
        let item = &parse_completion(&gopls)[0];
        assert!(item.is_snippet);
        assert_eq!(item.insert_text, "Print(${1:})");
        assert_eq!(item.documentation.as_deref(), Some("Print formats using the default formats."));
        assert_eq!(completion_icon(item.kind), Some("lang-function-symbolic"));
        assert!(parse_completion(&Value::Null).is_empty());
    }

    #[test]
    fn hover_text() {
        let pyright = json!({"contents": {"kind": "markdown",
            "value": "```python\n(function) def greet(name: str) -> str\n```\n---\nSay **hello**, see [docs](https://x)."}});
        assert_eq!(
            parse_hover_markup(&pyright).unwrap(),
            "<tt>(function) def greet(name: str) -&gt; str</tt>\n\nSay <b>hello</b>, see docs."
        );
    }

    #[test]
    fn hover_markdown_becomes_markup() {
        let clangd = "### function `area`\n\n---\n\u{2192} `int`\nParameters:\n- `struct point p`\n\n---\n```cpp\nint area(struct point p)\n```";
        let markup = markdown_to_markup(clangd);
        assert_eq!(
            markup,
            "<b>function <tt>area</tt></b>\n\n\u{2192} <tt>int</tt>\nParameters:\n- <tt>struct point p</tt>\n\n<tt>int area(struct point p)</tt>"
        );
        let samples = [
            ("a < b & **c**", "a &lt; b &amp; <b>c</b>"),
            ("see [the docs](https://x.org/a_(b)) here", "see the docs here"),
            ("**never closed", "<b>never closed</b>"),
            ("\\*not emphasis\\* and *args", "*not emphasis* and *args"),
            ("`Vec<T>` & co", "<tt>Vec&lt;T&gt;</tt> &amp; co"),
            ("```\nlet x = 1 < 2;\n```", "<tt>let x = 1 &lt; 2;</tt>"),
        ];
        for (markdown, expected) in samples {
            assert_eq!(markdown_to_markup(markdown), expected, "{markdown}");
        }
        for text in [clangd, "a < b & **c**", "```rust\nfn f<'a>(x: &'a str)\n```"] {
            let markup = markdown_to_markup(text);
            assert!(pango::parse_markup(&markup, '\0').is_ok(), "{markup}");
        }
        // Every kind of hover content.
        assert_eq!(parse_hover_markup(&json!({"contents": {"kind": "markdown", "value": "**x** is a word"}})).unwrap(), "<b>x</b> is a word");
        assert_eq!(parse_hover_markup(&json!({"contents": {"kind": "plaintext", "value": "a<b"}})).unwrap(), "a&lt;b");
        assert_eq!(
            parse_hover_markup(&json!({"contents": [{"language": "c", "value": "int x"}, "a *variable*"]})).unwrap(),
            "<tt>int x</tt>\n\na *variable*"
        );
        assert_eq!(parse_hover_markup(&json!({"contents": ""})), None);
        assert_eq!(parse_hover_markup(&Value::Null), None);
    }

    #[test]
    fn workspace_edits() {
        let changes = json!({"changes": {
            "file:///b.rs": [{"range": {"start": {"line": 0, "character": 0}, "end": {"line": 0, "character": 3}}, "newText": "new"}],
            "file:///a.rs": [{"range": {"start": {"line": 1, "character": 0}, "end": {"line": 1, "character": 3}}, "newText": "new"}]}});
        let (files, unsupported) = parse_workspace_edit(&changes);
        assert_eq!(files.iter().map(|(p, _)| p.to_str().unwrap()).collect::<Vec<_>>(), vec!["/a.rs", "/b.rs"]);
        assert_eq!(unsupported, 0);

        let document_changes = json!({"documentChanges": [
            {"textDocument": {"uri": "file:///a.rs", "version": 3}, "edits": [
                {"range": {"start": {"line": 2, "character": 3}, "end": {"line": 2, "character": 7}}, "newText": "size"}]},
            {"kind": "rename", "oldUri": "file:///x.rs", "newUri": "file:///y.rs"}]});
        let (files, unsupported) = parse_workspace_edit(&document_changes);
        assert_eq!(files[0].1[0].new_text, "size");
        assert_eq!(unsupported, 1);
    }

    #[test]
    fn snippets_as_plain_text() {
        assert_eq!(snippet_to_plain("Print(${1:})"), ("Print()".to_string(), Some(6)));
        assert_eq!(snippet_to_plain("for ${1:i} in ${2:iter} {\n\t$0\n}"), ("for i in iter {\n\t\n}".to_string(), Some(4)));
        assert_eq!(snippet_to_plain("fn $1() {}"), ("fn () {}".to_string(), Some(3)));
        assert_eq!(snippet_to_plain("${1|one,two|}"), ("one".to_string(), Some(0)));
        assert_eq!(snippet_to_plain("price: \\$5"), ("price: $5".to_string(), None));
        assert_eq!(snippet_to_plain("plain"), ("plain".to_string(), None));
    }
}
