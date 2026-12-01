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
    /// Quick fixes and refactorings (`textDocument/codeAction`).
    pub code_action: bool,
    /// Code actions come without their edits, which are asked for when one
    /// is chosen (`codeAction/resolve`).
    pub code_action_resolve: bool,
    pub signature_help: bool,
    /// Characters after which to show signature hints, such as "(" and ",".
    pub signature_triggers: Vec<String>,
    /// Characters after which to update hints already showing, such as ")".
    pub signature_retriggers: Vec<String>,
    /// Listing a document's symbols (`textDocument/documentSymbol`).
    pub document_symbol: bool,
    /// Searching the whole project's symbols (`workspace/symbol`).
    pub workspace_symbol: bool,
    /// Symbols found come without their exact place, which is asked for
    /// when one is chosen (`workspaceSymbol/resolve`).
    pub workspace_symbol_resolve: bool,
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
        completion_triggers: strings(&caps["completionProvider"]["triggerCharacters"]),
        hover: on("hoverProvider"),
        definition: on("definitionProvider"),
        references: on("referencesProvider"),
        rename: on("renameProvider"),
        formatting: on("documentFormattingProvider"),
        code_action: on("codeActionProvider"),
        code_action_resolve: caps["codeActionProvider"]["resolveProvider"].as_bool().unwrap_or(false),
        signature_help: on("signatureHelpProvider"),
        signature_triggers: strings(&caps["signatureHelpProvider"]["triggerCharacters"]),
        signature_retriggers: strings(&caps["signatureHelpProvider"]["retriggerCharacters"]),
        document_symbol: on("documentSymbolProvider"),
        workspace_symbol: on("workspaceSymbolProvider"),
        workspace_symbol_resolve: caps["workspaceSymbolProvider"]["resolveProvider"].as_bool().unwrap_or(false),
        save,
    }
}

fn strings(value: &Value) -> Vec<String> {
    value.as_array().map(|a| a.iter().filter_map(|t| t.as_str().map(str::to_string)).collect()).unwrap_or_default()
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
            "formatting": {},
            "documentSymbol": {
                "hierarchicalDocumentSymbolSupport": true,
                "symbolKind": { "valueSet": (1..=26).collect::<Vec<u32>>() }
            },
            "codeAction": {
                "codeActionLiteralSupport": { "codeActionKind": { "valueSet": [
                    "", "quickfix", "refactor", "refactor.extract", "refactor.inline",
                    "refactor.rewrite", "source", "source.organizeImports", "source.fixAll"
                ] } },
                "isPreferredSupport": true,
                "disabledSupport": true,
                "dataSupport": true,
                "resolveSupport": { "properties": ["edit"] }
            },
            "signatureHelp": {
                "signatureInformation": {
                    "documentationFormat": ["markdown", "plaintext"],
                    "parameterInformation": { "labelOffsetSupport": true },
                    "activeParameterSupport": true
                },
                "contextSupport": true
            }
        },
        "workspace": {
            "workspaceFolders": true,
            "configuration": true,
            "applyEdit": true,
            "workspaceEdit": { "documentChanges": true },
            "symbol": {
                "symbolKind": { "valueSet": (1..=26).collect::<Vec<u32>>() },
                "resolveSupport": { "properties": ["location.range"] }
            },
            "executeCommand": {}
        },
        "window": { "workDoneProgress": true, "showMessage": {}, "showDocument": { "support": true } }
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

#[derive(Clone, Debug, PartialEq)]
pub struct Diagnostic {
    pub range: Range,
    pub severity: Severity,
    pub message: String,
    /// The tool that reported it ("rustc", "Pyright"), and its code.
    pub source: Option<String>,
    pub code: Option<String>,
    /// The diagnostic as the server sent it, to send back when asking for
    /// quick fixes (servers match it exactly).
    pub raw: Value,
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
                raw: d.clone(),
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
/// The files a `WorkspaceEdit` creates (such as a new test file), and
/// whether an existing one is to be emptied first.
pub fn workspace_edit_creates(edit: &Value) -> Vec<(PathBuf, bool)> {
    edit["documentChanges"]
        .as_array()
        .map(|changes| {
            changes
                .iter()
                .filter(|c| c["kind"] == "create")
                .filter_map(|c| {
                    let path = uri_to_path(c["uri"].as_str()?)?;
                    let overwrite = c["options"]["overwrite"].as_bool().unwrap_or(false);
                    Some((path, overwrite))
                })
                .collect()
        })
        .unwrap_or_default()
}

pub fn parse_workspace_edit(edit: &Value) -> (Vec<(PathBuf, Vec<TextEdit>)>, usize) {
    let mut files = Vec::new();
    let mut unsupported = 0;
    if let Some(changes) = edit["documentChanges"].as_array() {
        for change in changes {
            match change.get("textDocument").and_then(|d| d["uri"].as_str()).and_then(uri_to_path) {
                Some(path) => files.push((path, parse_text_edits(&change["edits"]))),
                // New files are made separately (see `workspace_edit_creates`).
                None if change["kind"] == "create" => {}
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

// ----------------------------------------------------------- code actions --

/// A command the server runs when asked (`workspace/executeCommand`).
#[derive(Clone, Debug, PartialEq)]
pub struct Command {
    pub title: String,
    pub command: String,
    pub arguments: Value,
}

impl Command {
    fn parse(value: &Value) -> Option<Self> {
        Some(Command {
            title: value["title"].as_str().unwrap_or("").to_string(),
            command: value["command"].as_str()?.to_string(),
            arguments: value.get("arguments").cloned().unwrap_or(Value::Null),
        })
    }

    /// The `workspace/executeCommand` parameters.
    pub fn params(&self) -> Value {
        match &self.arguments {
            Value::Null => json!({ "command": self.command }),
            arguments => json!({ "command": self.command, "arguments": arguments }),
        }
    }
}

/// A quick fix, refactoring, or other change the server offers.
#[derive(Clone, Debug, PartialEq)]
pub struct CodeAction {
    pub title: String,
    /// "quickfix", "refactor.extract", "source.organizeImports", ...
    pub kind: Option<String>,
    /// The server's recommended fix for a problem.
    pub preferred: bool,
    /// Why it cannot be used now, if it cannot.
    pub disabled: Option<String>,
    /// The `WorkspaceEdit` it makes, unless it is still to be resolved.
    pub edit: Option<Value>,
    /// A command to run after the edit, or instead of one.
    pub command: Option<Command>,
    /// The action as the server sent it, for `codeAction/resolve`.
    pub raw: Value,
}

impl CodeAction {
    pub fn is_quick_fix(&self) -> bool {
        self.kind.as_deref().is_some_and(|k| k == "quickfix" || k.starts_with("quickfix."))
    }

    /// Quick fixes first (the preferred first), then refactorings, then
    /// the rest; actions that cannot be used now go last.
    fn order(&self) -> (bool, u8, bool) {
        let group = match self.kind.as_deref().unwrap_or("") {
            _ if self.is_quick_fix() => 0,
            k if k.starts_with("refactor") => 1,
            k if k.starts_with("source") => 2,
            _ => 3,
        };
        (self.disabled.is_some(), group, !self.preferred)
    }
}

/// The actions in a `codeAction` result: `CodeAction`s and bare `Command`s,
/// in the order they are best offered.
pub fn parse_code_actions(result: &Value) -> Vec<CodeAction> {
    let mut actions: Vec<CodeAction> = result
        .as_array()
        .map(|items| {
            items
                .iter()
                .filter_map(|item| {
                    let title = item["title"].as_str()?.to_string();
                    // A bare Command has a string "command".
                    if item["command"].is_string() {
                        let command = Command::parse(item)?;
                        return Some(CodeAction {
                            title,
                            kind: None,
                            preferred: false,
                            disabled: None,
                            edit: None,
                            command: Some(command),
                            raw: item.clone(),
                        });
                    }
                    Some(CodeAction {
                        title,
                        kind: item["kind"].as_str().map(str::to_string),
                        preferred: item["isPreferred"].as_bool().unwrap_or(false),
                        disabled: item["disabled"]["reason"].as_str().map(str::to_string),
                        edit: item.get("edit").filter(|e| !e.is_null()).cloned(),
                        command: item.get("command").and_then(Command::parse),
                        raw: item.clone(),
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    // A stable sort keeps the server's order within each group.
    actions.sort_by_key(CodeAction::order);
    actions
}

// --------------------------------------------------------- signature help --

/// What a server says about the call being typed: the function's
/// signatures, and which argument the cursor is in.
#[derive(Clone, Debug, PartialEq)]
pub struct SignatureHelp {
    pub signatures: Vec<Signature>,
    /// The signature that best fits the call.
    pub active: usize,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Signature {
    /// Such as "fn greet(name: &str, times: u32) -> String".
    pub label: String,
    pub documentation: Option<String>,
    /// Where each parameter is in `label`, as character offsets.
    pub parameters: Vec<Option<(usize, usize)>>,
    pub parameter_docs: Vec<Option<String>>,
    /// The parameter the cursor is in, if any.
    pub active_parameter: Option<usize>,
}

/// A `signatureHelp` result, or `None` when there is no call to help with.
pub fn parse_signature_help(result: &Value, encoding: Encoding) -> Option<SignatureHelp> {
    let list = result["signatures"].as_array()?;
    let help_active_parameter = result["activeParameter"].as_u64();
    let signatures: Vec<Signature> = list
        .iter()
        .filter_map(|s| {
            let label = s["label"].as_str()?.to_string();
            let params = s["parameters"].as_array().cloned().unwrap_or_default();
            let parameters = params
                .iter()
                .map(|p| match &p["label"] {
                    // Offsets into the label, counted in the position encoding.
                    Value::Array(pair) if pair.len() == 2 => {
                        let start = from_lsp_column(&label, pair[0].as_u64()? as u32, encoding);
                        let end = from_lsp_column(&label, pair[1].as_u64()? as u32, encoding);
                        (start <= end).then_some((start, end))
                    }
                    // Or the parameter's text, found after the opening
                    // parenthesis so "x" is not found in the name "max".
                    Value::String(text) if !text.is_empty() => {
                        let chars: Vec<char> = label.chars().collect();
                        let wanted: Vec<char> = text.chars().collect();
                        let from = chars.iter().position(|&c| c == '(').map_or(0, |i| i + 1);
                        (from..=chars.len().saturating_sub(wanted.len()))
                            .find(|&i| chars[i..].starts_with(&wanted))
                            .map(|i| (i, i + wanted.len()))
                    }
                    _ => None,
                })
                .collect();
            let parameter_docs = params.iter().map(|p| markup_text(&p["documentation"])).collect();
            let active_parameter = s["activeParameter"]
                .as_u64()
                .or(help_active_parameter)
                .map(|a| a as usize)
                .filter(|&a| a < params.len());
            Some(Signature { label, documentation: markup_text(&s["documentation"]), parameters, parameter_docs, active_parameter })
        })
        .collect();
    if signatures.is_empty() {
        return None;
    }
    let active = (result["activeSignature"].as_u64().unwrap_or(0) as usize).min(signatures.len() - 1);
    Some(SignatureHelp { signatures, active })
}

impl SignatureHelp {
    pub fn signature(&self) -> &Signature {
        &self.signatures[self.active]
    }

    /// The active signature as Pango markup, its active parameter in bold,
    /// with "2/3" before it when there are several, and the parameter's
    /// documentation (or else the function's, in brief) below.
    pub fn markup(&self) -> String {
        let signature = self.signature();
        let escape = |s: &str| glib::markup_escape_text(s).to_string();
        let chars: Vec<char> = signature.label.chars().collect();
        let mut text = String::new();
        if self.signatures.len() > 1 {
            text.push_str(&format!("<span alpha=\"60%\">{}/{}</span>  ", self.active + 1, self.signatures.len()));
        }
        let span = signature.active_parameter.and_then(|a| signature.parameters.get(a).copied().flatten());
        match span {
            Some((start, end)) if end <= chars.len() => {
                let piece = |a: usize, b: usize| escape(&chars[a..b].iter().collect::<String>());
                text.push_str(&format!("<tt>{}<b><u>{}</u></b>{}</tt>", piece(0, start), piece(start, end), piece(end, chars.len())));
            }
            _ => text.push_str(&format!("<tt>{}</tt>", escape(&signature.label))),
        }
        let parameter_doc = signature.active_parameter.and_then(|a| signature.parameter_docs.get(a).cloned().flatten());
        let doc = parameter_doc.or_else(|| {
            signature.documentation.as_deref().map(|d| d.split("\n\n").next().unwrap_or("").trim().to_string())
        });
        if let Some(doc) = doc.filter(|d| !d.is_empty()) {
            text.push('\n');
            text.push_str(&escape(&doc));
        }
        text
    }
}

// ------------------------------------------------------- project symbols --

/// A function, type, or other named thing a `workspace/symbol` search found.
#[derive(Clone, Debug, PartialEq)]
pub struct WorkspaceSymbol {
    pub name: String,
    /// The protocol's SymbolKind (12 function, 23 struct, ...).
    pub kind: u32,
    /// What it is in, such as its class or module.
    pub container: Option<String>,
    pub path: PathBuf,
    /// Where it is, unless the server leaves that to be asked for.
    pub range: Option<Range>,
    /// The symbol as the server sent it, for `workspaceSymbol/resolve`.
    pub raw: Value,
}

/// The symbols of a `workspace/symbol` result: `SymbolInformation`s or
/// `WorkspaceSymbol`s (whose location may lack a range), or null.
pub fn parse_workspace_symbols(result: &Value) -> Vec<WorkspaceSymbol> {
    result
        .as_array()
        .map(|items| {
            items
                .iter()
                .filter_map(|item| {
                    let location = &item["location"];
                    Some(WorkspaceSymbol {
                        name: item["name"].as_str()?.to_string(),
                        kind: item["kind"].as_u64().unwrap_or(0) as u32,
                        container: item["containerName"].as_str().filter(|c| !c.is_empty()).map(str::to_string),
                        path: uri_to_path(location["uri"].as_str()?)?,
                        range: Range::parse(&location["range"]),
                        raw: item.clone(),
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

/// A symbol in a document's outline, which is flattened in document order,
/// each symbol followed by those inside it.
#[derive(Clone, Debug, PartialEq)]
pub struct OutlineSymbol {
    pub name: String,
    /// Such as a function's signature or a field's type.
    pub detail: Option<String>,
    pub kind: u32,
    /// How deep it is: 0 at the top, 1 inside a top symbol, and so on.
    pub depth: usize,
    /// What it is inside, as "Outer › Inner".
    pub container: Option<String>,
    /// All of it, as from the start of a function to its end.
    pub range: Range,
    /// Where its name is.
    pub selection: Position,
}

/// The outline in a `documentSymbol` result: nested `DocumentSymbol`s, or a
/// flat list of `SymbolInformation`s.
pub fn parse_document_symbols(result: &Value) -> Vec<OutlineSymbol> {
    let Some(items) = result.as_array() else { return Vec::new() };
    let start = |s: &OutlineSymbol| (s.range.start.line, s.range.start.character);
    if items.iter().any(|item| item.get("location").is_some()) {
        let mut flat: Vec<OutlineSymbol> = items
            .iter()
            .filter_map(|item| {
                let range = Range::parse(&item["location"]["range"])?;
                Some(OutlineSymbol {
                    name: item["name"].as_str()?.to_string(),
                    detail: None,
                    kind: item["kind"].as_u64().unwrap_or(0) as u32,
                    depth: 0,
                    container: item["containerName"].as_str().filter(|c| !c.is_empty()).map(str::to_string),
                    range,
                    selection: range.start,
                })
            })
            .collect();
        flat.sort_by_key(start);
        return flat;
    }
    fn walk(items: &[Value], depth: usize, path: &[String], out: &mut Vec<OutlineSymbol>) {
        let mut level: Vec<(OutlineSymbol, &[Value])> = items
            .iter()
            .filter_map(|item| {
                let range = Range::parse(&item["range"])?;
                let selection = Range::parse(&item["selectionRange"]).map_or(range.start, |r| r.start);
                let symbol = OutlineSymbol {
                    name: item["name"].as_str()?.to_string(),
                    detail: item["detail"].as_str().map(str::trim).filter(|d| !d.is_empty()).map(str::to_string),
                    kind: item["kind"].as_u64().unwrap_or(0) as u32,
                    depth,
                    container: (!path.is_empty()).then(|| path.join(" \u{203a} ")),
                    range,
                    selection,
                };
                let children = item["children"].as_array().map(Vec::as_slice).unwrap_or(&[]);
                Some((symbol, children))
            })
            .collect();
        level.sort_by_key(|(s, _)| (s.range.start.line, s.range.start.character));
        for (symbol, children) in level {
            let mut inner = path.to_vec();
            inner.push(symbol.name.clone());
            out.push(symbol);
            walk(children, depth + 1, &inner, out);
        }
    }
    let mut out = Vec::new();
    walk(items, 0, &[], &mut out);
    out
}

/// A SymbolKind in words.
pub fn symbol_kind_name(kind: u32) -> &'static str {
    match kind {
        1 => "file",
        2 => "module",
        3 => "namespace",
        4 => "package",
        5 => "class",
        6 => "method",
        7 => "property",
        8 => "field",
        9 => "constructor",
        10 => "enum",
        11 => "interface",
        12 => "function",
        13 => "variable",
        14 => "constant",
        15 => "string",
        16 => "number",
        17 => "boolean",
        18 => "array",
        19 => "object",
        20 => "key",
        21 => "null",
        22 => "enum member",
        23 => "struct",
        24 => "event",
        25 => "operator",
        26 => "type parameter",
        _ => "symbol",
    }
}

/// A GtkSourceView icon name for a SymbolKind, if one fits.
pub fn symbol_icon(kind: u32) -> Option<&'static str> {
    Some(match kind {
        2 | 3 | 4 => "lang-namespace-symbolic",
        5 | 11 => "lang-class-symbolic",
        6 | 9 => "lang-method-symbolic",
        7 | 8 => "lang-struct-field-symbolic",
        10 => "lang-enum-symbolic",
        12 | 25 => "lang-function-symbolic",
        13 => "lang-variable-symbolic",
        14 => "lang-define-symbolic",
        22 => "lang-enum-value-symbolic",
        23 | 19 => "lang-struct-symbolic",
        26 => "lang-typedef-symbolic",
        _ => return None,
    })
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
    fn code_actions_are_ordered_and_parsed() {
        let result = json!([
            { "title": "Organize imports", "command": "pyright.organizeimports", "arguments": ["file:///a.py"] },
            { "title": "Extract function", "kind": "refactor.extract", "disabled": { "reason": "Select an expression" } },
            { "title": "Inline variable", "kind": "refactor.inline", "data": { "id": 7 } },
            { "title": "Add semicolon", "kind": "quickfix", "edit": { "changes": {} } },
            { "title": "Use 'fopen'", "kind": "quickfix", "isPreferred": true,
              "edit": { "changes": { "file:///a.c": [] } },
              "command": { "title": "Report", "command": "clangd.applyFix", "arguments": [1] } },
        ]);
        let actions = parse_code_actions(&result);
        let titles: Vec<&str> = actions.iter().map(|a| a.title.as_str()).collect();
        assert_eq!(titles, ["Use 'fopen'", "Add semicolon", "Inline variable", "Organize imports", "Extract function"]);
        assert!(actions[0].preferred && actions[0].is_quick_fix());
        assert_eq!(actions[0].command.as_ref().unwrap().params(), json!({ "command": "clangd.applyFix", "arguments": [1] }));
        assert!(actions[2].edit.is_none() && actions[2].raw["data"]["id"] == 7, "to be resolved");
        let bare = actions[3].command.as_ref().unwrap();
        assert_eq!((bare.command.as_str(), bare.arguments.clone()), ("pyright.organizeimports", json!(["file:///a.py"])));
        assert_eq!(actions[4].disabled.as_deref(), Some("Select an expression"));
        assert!(parse_code_actions(&Value::Null).is_empty());
    }

    #[test]
    fn signature_help_finds_the_active_parameter() {
        // Parameters given as text, the active one on the whole result.
        let result = json!({
            "signatures": [{
                "label": "max(int x, int y) -> int",
                "documentation": { "kind": "markdown", "value": "The **larger** one.\n\nMore." },
                "parameters": [{ "label": "int x" }, { "label": "int y", "documentation": "the second" }],
            }],
            "activeSignature": 0,
            "activeParameter": 1,
        });
        let help = parse_signature_help(&result, Encoding::Utf16).unwrap();
        assert_eq!(help.signature().parameters, [Some((4, 9)), Some((11, 16))]);
        assert_eq!(help.signature().active_parameter, Some(1));
        assert_eq!(help.markup(), "<tt>max(int x, <b><u>int y</u></b>) -&gt; int</tt>\nthe second");
        let markup = help.markup();
        assert!(pango::parse_markup(&markup, '\0').is_ok());

        // Offsets, in UTF-16 units, past a character that takes two; several
        // signatures; the active parameter on the signature itself.
        let result = json!({
            "signatures": [
                { "label": "f()" },
                { "label": "f(\u{1f600}: i32, b: &str)", "activeParameter": 1,
                  "documentation": "Second form.\n\nDetails.",
                  "parameters": [{ "label": [2, 9] }, { "label": [11, 18] }] },
            ],
            "activeSignature": 1,
        });
        let help = parse_signature_help(&result, Encoding::Utf16).unwrap();
        assert_eq!(help.signature().parameters, [Some((2, 8)), Some((10, 17))]);
        assert_eq!(help.markup(), "<span alpha=\"60%\">2/2</span>  <tt>f(\u{1f600}: i32, <b><u>b: &amp;str</u></b>)</tt>\nSecond form.");
        assert_eq!(parse_signature_help(&json!({ "signatures": [] }), Encoding::Utf16), None);
        assert_eq!(parse_signature_help(&Value::Null, Encoding::Utf16), None);
    }

    #[test]
    fn new_capabilities_are_read() {
        let caps = parse_capabilities(&json!({ "capabilities": {
            "codeActionProvider": { "resolveProvider": true },
            "signatureHelpProvider": { "triggerCharacters": ["(", ","], "retriggerCharacters": [")"] },
        } }));
        assert!(caps.code_action && caps.code_action_resolve && caps.signature_help);
        assert_eq!(caps.signature_triggers, ["(", ","]);
        assert_eq!(caps.signature_retriggers, [")"]);
        let plain = parse_capabilities(&json!({ "capabilities": { "codeActionProvider": true } }));
        assert!(plain.code_action && !plain.code_action_resolve && !plain.signature_help);
    }

    #[test]
    fn workspace_symbols_of_both_shapes() {
        let result = json!([
            // A SymbolInformation, with its place.
            { "name": "area", "kind": 12, "containerName": "geometry",
              "location": { "uri": "file:///p/a.c", "range": { "start": { "line": 3, "character": 4 }, "end": { "line": 3, "character": 8 } } } },
            // A WorkspaceSymbol whose place is to be asked for.
            { "name": "Point", "kind": 23, "location": { "uri": "file:///p/b.rs" }, "data": 7 },
            // Not a symbol.
            { "kind": 12 },
        ]);
        let found = parse_workspace_symbols(&result);
        assert_eq!(found.len(), 2);
        assert_eq!((found[0].name.as_str(), found[0].kind, found[0].container.as_deref()), ("area", 12, Some("geometry")));
        assert_eq!(found[0].range.unwrap().start, Position { line: 3, character: 4 });
        assert_eq!(found[1].path, PathBuf::from("/p/b.rs"));
        assert_eq!(found[1].range, None);
        assert_eq!(found[1].raw["data"], 7);
        assert_eq!((symbol_kind_name(23), symbol_icon(23)), ("struct", Some("lang-struct-symbolic")));
        assert_eq!((symbol_kind_name(99), symbol_icon(15)), ("symbol", None));
        assert!(parse_workspace_symbols(&Value::Null).is_empty());
        let caps = parse_capabilities(&json!({ "capabilities": { "workspaceSymbolProvider": { "resolveProvider": true } } }));
        assert!(caps.workspace_symbol && caps.workspace_symbol_resolve);
        let caps = parse_capabilities(&json!({ "capabilities": { "workspaceSymbolProvider": true } }));
        assert!(caps.workspace_symbol && !caps.workspace_symbol_resolve);
    }

    #[test]
    fn document_outlines_of_both_shapes() {
        let range = |a: u32, b: u32| json!({ "start": { "line": a, "character": 0 }, "end": { "line": b, "character": 1 } });
        // Nested, and not in order.
        let nested = json!([
            { "name": "main", "kind": 12, "range": range(9, 12), "selectionRange": range(9, 9) },
            { "name": "Circle", "kind": 23, "detail": "struct", "range": range(1, 6),
              "selectionRange": { "start": { "line": 1, "character": 11 }, "end": { "line": 1, "character": 17 } },
              "children": [
                  { "name": "area", "kind": 6, "detail": " fn(&self) -> f64 ", "range": range(4, 5), "selectionRange": range(4, 4),
                    "children": [{ "name": "pi", "kind": 14, "range": range(5, 5), "selectionRange": range(5, 5) }] },
                  { "name": "radius", "kind": 8, "detail": "", "range": range(2, 2), "selectionRange": range(2, 2) },
              ] },
        ]);
        let outline = parse_document_symbols(&nested);
        let summary: Vec<(String, usize, Option<String>)> =
            outline.iter().map(|s| (s.name.clone(), s.depth, s.container.clone())).collect();
        assert_eq!(
            summary,
            [
                ("Circle".into(), 0, None),
                ("radius".into(), 1, Some("Circle".into())),
                ("area".into(), 1, Some("Circle".into())),
                ("pi".into(), 2, Some("Circle \u{203a} area".into())),
                ("main".into(), 0, None),
            ]
        );
        assert_eq!(outline[0].selection, Position { line: 1, character: 11 }, "the name, not the start");
        assert_eq!(outline[2].detail.as_deref(), Some("fn(&self) -> f64"));
        assert_eq!(outline[1].detail, None);

        // Flat, as some servers send.
        let flat = json!([
            { "name": "b", "kind": 12, "location": { "uri": "file:///x.c", "range": range(7, 8) }, "containerName": "" },
            { "name": "a", "kind": 12, "location": { "uri": "file:///x.c", "range": range(2, 3) }, "containerName": "Shapes" },
        ]);
        let outline = parse_document_symbols(&flat);
        assert_eq!(outline.iter().map(|s| s.name.as_str()).collect::<Vec<_>>(), ["a", "b"]);
        assert_eq!(outline[0].container.as_deref(), Some("Shapes"));
        assert_eq!(outline[1].container, None);
        assert!(parse_document_symbols(&Value::Null).is_empty());
        assert!(parse_capabilities(&json!({ "capabilities": { "documentSymbolProvider": true } })).document_symbol);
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
        assert!(workspace_edit_creates(&document_changes).is_empty());

        // A new file, then its contents.
        let with_new_file = json!({"documentChanges": [
            {"kind": "create", "uri": "file:///p/main_test.go", "options": {"overwrite": false}},
            {"textDocument": {"uri": "file:///p/main_test.go", "version": null}, "edits": [
                {"range": {"start": {"line": 0, "character": 0}, "end": {"line": 0, "character": 0}}, "newText": "package main\n"}]}]});
        let (files, unsupported) = parse_workspace_edit(&with_new_file);
        assert_eq!((files.len(), unsupported), (1, 0));
        assert_eq!(workspace_edit_creates(&with_new_file), [(PathBuf::from("/p/main_test.go"), false)]);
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
