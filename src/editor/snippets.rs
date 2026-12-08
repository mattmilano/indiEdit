//! Snippets (BBEdit calls them clippings): pieces of text to insert, with
//! places to type into. Type a snippet's trigger and press Tab, or pick one
//! from Edit > Snippets > Insert Snippet.
//!
//! They are kept in `snippets.toml` in the configuration folder, which
//! starts as a copy of the ones built in. A snippet's text uses the snippet
//! syntax of TextMate and language servers (read by `parse`): `$1`, `$2`...
//! are places to type, Tab moving between them; `${1:default}` starts with
//! text in it; `$0` is where the cursor ends up. Variables (see `prepare`)
//! fill in the selection, the file's name, the date, and the like.

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Snippet {
    pub name: String,
    /// The word that, followed by Tab, inserts it.
    #[serde(default)]
    pub trigger: String,
    /// The GtkSourceView languages it is for ("c", "rust", "python3"...);
    /// none for every language.
    #[serde(default)]
    pub languages: Vec<String>,
    #[serde(default)]
    pub description: String,
    pub body: String,
}

impl Snippet {
    pub fn applies_to(&self, language: Option<&str>) -> bool {
        self.languages.is_empty() || language.is_some_and(|l| self.languages.iter().any(|x| x == l))
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Library {
    #[serde(default, rename = "snippet")]
    pub snippets: Vec<Snippet>,
}

/// `snippets.toml` in the configuration folder.
pub fn library_path() -> PathBuf {
    crate::config::Settings::config_dir().join("snippets.toml")
}

const HEADER: &str = "\
# indiEdit snippets. Type a snippet's trigger and press Tab to insert it, or
# use Edit > Snippets > Insert Snippet (Ctrl+Shift+J). Saving this file puts
# changes to use at once.
#
# In a snippet's text, $1, $2... are places to type, Tab moving between them
# (a number used again repeats what is typed); ${1:default} starts with text
# in it; ${1|one,two|} offers a choice; $0 is where the cursor ends up.
# $SELECTION is the text selected when the snippet is inserted, $FILENAME the
# document's name ($FILENAME_BASE without its extension), $DATE and $TIME now,
# $CURRENT_YEAR, $CURRENT_MONTH, $CURRENT_DATE (the day), $NAME your name, and
# $LINE_COMMENT what starts a comment. Write \\$ for a $ (other $NAMEs are
# left as written), \\} for a } in a place's text. Indent with tabs: they
# become the document's indentation.
#
# languages are as indiEdit names them (c, cpp, rust, python3, go, js,
# typescript, sh, html, markdown...); leave them out for every language.

";

impl Library {
    /// The snippets built into indiEdit.
    pub fn builtin() -> Library {
        toml::from_str(BUILTIN).expect("built-in snippets parse")
    }

    /// The user's snippets, or the built-in ones if they have none yet. A
    /// file that does not parse is reported and the built-in ones used.
    pub fn load(path: &Path) -> Result<Library, String> {
        match std::fs::read_to_string(path) {
            Ok(text) => toml::from_str(&text).map_err(|e| format!("{}: {}", path.display(), e)),
            Err(_) => Ok(Library::builtin()),
        }
    }

    pub fn to_toml(&self) -> String {
        let mut text = HEADER.to_string();
        for snippet in &self.snippets {
            text.push_str("[[snippet]]\n");
            text.push_str(&format!("name = {}\n", toml_string(&snippet.name)));
            if !snippet.trigger.is_empty() {
                text.push_str(&format!("trigger = {}\n", toml_string(&snippet.trigger)));
            }
            if !snippet.languages.is_empty() {
                let languages: Vec<String> = snippet.languages.iter().map(|l| toml_string(l)).collect();
                text.push_str(&format!("languages = [{}]\n", languages.join(", ")));
            }
            if !snippet.description.is_empty() {
                text.push_str(&format!("description = {}\n", toml_string(&snippet.description)));
            }
            // Multi-line literal strings keep the text readable.
            if snippet.body.contains("'''") {
                text.push_str(&format!("body = {}\n\n", toml_string(&snippet.body)));
            } else {
                text.push_str(&format!("body = '''\n{}'''\n\n", snippet.body));
            }
        }
        text
    }

    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        crate::config::write_file(path, &self.to_toml())
    }

    /// The snippets for `language`, its own first.
    pub fn for_language(&self, language: Option<&str>) -> Vec<&Snippet> {
        let mut found: Vec<&Snippet> = self.snippets.iter().filter(|s| s.applies_to(language)).collect();
        found.sort_by_key(|s| s.languages.is_empty());
        found
    }

    /// The snippet `trigger` inserts in `language` (its own before one for
    /// every language).
    pub fn find(&self, language: Option<&str>, trigger: &str) -> Option<&Snippet> {
        self.for_language(language).into_iter().find(|s| !s.trigger.is_empty() && s.trigger == trigger)
    }
}

fn toml_string(s: &str) -> String {
    toml::Value::String(s.to_string()).to_string()
}

/// Characters a trigger may have.
pub fn is_trigger_char(c: char) -> bool {
    c.is_alphanumeric() || matches!(c, '_' | '-' | '!' | '#' | '@' | '.')
}

/// `text` written so the snippet parser takes it literally.
pub fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        if matches!(c, '\\' | '$' | '}' | '`') {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

/// What to fill in when inserting a snippet.
pub struct Fill<'a> {
    pub selection: &'a str,
    pub filename: &'a str,
    /// The document's indentation: "\t", or some spaces.
    pub indent: &'a str,
    /// The leading space of the line the snippet goes on.
    pub line_indent: &'a str,
    /// What starts a line comment in the document's language ("//", "#").
    pub comment: &'a str,
}

/// A snippet's text ready for the snippet parser: our variables filled in,
/// tabs turned into the document's indentation, and lines after the first
/// indented as the line the snippet goes on.
pub fn prepare(body: &str, fill: &Fill) -> String {
    let today = chrono::Local::now();
    let base = fill.filename.rsplit_once('.').map(|(base, _)| base).filter(|b| !b.is_empty()).unwrap_or(fill.filename);
    let name = glib::real_name().to_string_lossy().to_string();
    let name = if name.is_empty() || name == "Unknown" { glib::user_name().to_string_lossy().to_string() } else { name };
    let date = |format: &str| today.format(format).to_string();
    let replacements = [
        ("TM_SELECTED_TEXT", escape(fill.selection)),
        ("SELECTION", escape(fill.selection)),
        ("TM_FILENAME", escape(fill.filename)),
        ("FILENAME", escape(fill.filename)),
        ("TM_FILENAME_BASE", escape(base)),
        ("FILENAME_BASE", escape(base)),
        ("DATE", date("%Y-%m-%d")),
        ("TIME", date("%H:%M")),
        ("CURRENT_YEAR", date("%Y")),
        ("CURRENT_YEAR_SHORT", date("%y")),
        ("CURRENT_MONTH", date("%m")),
        ("CURRENT_MONTH_NAME", date("%B")),
        ("CURRENT_DATE", date("%d")),
        ("CURRENT_DAY_NAME", date("%A")),
        ("CURRENT_HOUR", date("%H")),
        ("CURRENT_MINUTE", date("%M")),
        ("NAME", escape(&name)),
        ("LINE_COMMENT", escape(fill.comment)),
    ];
    // Replace $NAME and ${NAME}, but not \$NAME, nor longer names.
    let mut text = String::with_capacity(body.len());
    let chars: Vec<char> = body.chars().collect();
    let mut i = 0;
    'outer: while i < chars.len() {
        if chars[i] == '\\' && i + 1 < chars.len() {
            text.push(chars[i]);
            text.push(chars[i + 1]);
            i += 2;
            continue;
        }
        if chars[i] == '$' {
            let braced = chars.get(i + 1) == Some(&'{');
            let start = if braced { i + 2 } else { i + 1 };
            let mut end = start;
            while end < chars.len() && (chars[end].is_ascii_alphanumeric() || chars[end] == '_') {
                end += 1;
            }
            let name: String = chars[start..end].iter().collect();
            let closes = !braced || chars.get(end) == Some(&'}');
            if closes {
                if let Some((_, value)) = replacements.iter().find(|(n, _)| *n == name) {
                    text.push_str(value);
                    i = if braced { end + 1 } else { end };
                    continue 'outer;
                }
            }
        }
        text.push(chars[i]);
        i += 1;
    }
    // Indentation.
    let lines: Vec<String> = text
        .split('\n')
        .enumerate()
        .map(|(n, line)| {
            let tabs = line.chars().take_while(|c| *c == '\t').count();
            let rest = &line[tabs..];
            let indented = format!("{}{}", fill.indent.repeat(tabs), rest);
            if n == 0 || line.is_empty() {
                indented
            } else {
                format!("{}{}", fill.line_indent, indented)
            }
        })
        .collect();
    lines.join("\n")
}

/// A piece of a snippet, as inserted.
#[derive(Debug, Clone, PartialEq)]
pub enum Part {
    /// Text as it is.
    Text(String),
    /// A place to type, numbered from 1 in Tab order, with its starting text.
    Stop(u32, String),
    /// Repeats what is typed in a place.
    Mirror(u32),
    /// Where the cursor ends up.
    End,
}

/// What the tokenizer finds: text, or a tab stop as written.
enum Token {
    Text(String),
    Tab { number: u32, default: Option<String> },
}

/// Read snippet syntax (as TextMate and language servers write it): `$1`
/// and `${1:text}` places to type, `${1|one,two|}` choices, `$0` the end,
/// `\$`, `\}` and `\\` for those characters. Places are numbered again from
/// 1 without gaps; a number's first place with text (or else its first
/// place) is where to type, the others repeat it. `${0:text}` becomes a
/// last place followed by the end, and a snippet always has an end.
/// Variables (`$NAME`, `${NAME}`) left unfilled stay as written, so shell
/// code reads as it should; `${NAME:text}` gives the text.
pub fn parse(body: &str) -> Vec<Part> {
    let chars: Vec<char> = body.chars().collect();
    let mut at = 0;
    let tokens = tokenize(&chars, &mut at, Nesting::Top);
    // The place each number is typed in, and the numbers in order.
    let mut defining: std::collections::BTreeMap<u32, usize> = std::collections::BTreeMap::new();
    for (index, token) in tokens.iter().enumerate() {
        if let Token::Tab { number, default } = token {
            if *number == 0 {
                continue;
            }
            let has_text = default.is_some();
            match defining.get(number) {
                None => {
                    defining.insert(*number, index);
                }
                Some(&first) => {
                    let first_has_text = matches!(&tokens[first], Token::Tab { default: Some(_), .. });
                    if has_text && !first_has_text {
                        defining.insert(*number, index);
                    }
                }
            }
        }
    }
    let renumber: std::collections::HashMap<u32, u32> =
        defining.keys().enumerate().map(|(i, n)| (*n, i as u32 + 1)).collect();
    let mut parts: Vec<Part> = Vec::new();
    let mut ended = false;
    let push_text = |parts: &mut Vec<Part>, text: &str| {
        if text.is_empty() {
            return;
        }
        if let Some(Part::Text(last)) = parts.last_mut() {
            last.push_str(text);
        } else {
            parts.push(Part::Text(text.to_string()));
        }
    };
    for (index, token) in tokens.iter().enumerate() {
        match token {
            Token::Text(text) => push_text(&mut parts, text),
            Token::Tab { number: 0, default } => {
                if ended {
                    push_text(&mut parts, default.as_deref().unwrap_or(""));
                    continue;
                }
                match default.as_deref() {
                    Some(text) if !text.is_empty() => {
                        parts.push(Part::Stop(defining.len() as u32 + 1, text.to_string()));
                    }
                    _ => {}
                }
                parts.push(Part::End);
                ended = true;
            }
            Token::Tab { number, default } => {
                let renumbered = renumber[number];
                if defining[number] == index {
                    parts.push(Part::Stop(renumbered, default.clone().unwrap_or_default()));
                } else {
                    parts.push(Part::Mirror(renumbered));
                }
            }
        }
    }
    if !ended {
        parts.push(Part::End);
    }
    parts
}

/// The snippet's text with each place's starting text, as it reads when
/// first inserted.
pub fn plain(parts: &[Part]) -> String {
    let mut text = String::new();
    for part in parts {
        match part {
            Part::Text(t) | Part::Stop(_, t) => text.push_str(t),
            Part::Mirror(n) => {
                if let Some(Part::Stop(_, t)) = parts.iter().find(|p| matches!(p, Part::Stop(m, _) if m == n)) {
                    text.push_str(t);
                }
            }
            Part::End => {}
        }
    }
    text
}

#[derive(Clone, Copy, PartialEq)]
enum Nesting {
    Top,
    /// Inside `${...}`: `}` ends it.
    Braces,
    /// Inside `${1|...|}`: `,` and `|` end a choice.
    Choice,
}

fn tokenize(chars: &[char], at: &mut usize, nesting: Nesting) -> Vec<Token> {
    let mut tokens = Vec::new();
    let mut text = String::new();
    let flush = |text: &mut String, tokens: &mut Vec<Token>| {
        if !text.is_empty() {
            tokens.push(Token::Text(std::mem::take(text)));
        }
    };
    while *at < chars.len() {
        let c = chars[*at];
        let next = chars.get(*at + 1).copied();
        if c == '\\' {
            if let Some(n) = next {
                let escapable = matches!(n, '$' | '}' | '\\' | '`') || (nesting == Nesting::Choice && matches!(n, ',' | '|'));
                if escapable {
                    text.push(n);
                    *at += 2;
                    continue;
                }
            }
        }
        match nesting {
            Nesting::Braces if c == '}' => break,
            Nesting::Choice if c == ',' || c == '|' => break,
            _ => {}
        }
        if c == '$' {
            let start = *at;
            if let Some(token) = tab_or_variable(chars, at) {
                flush(&mut text, &mut tokens);
                match token {
                    Token::Text(t) => text.push_str(&t),
                    tab => tokens.push(tab),
                }
                continue;
            }
            *at = start;
        }
        text.push(c);
        *at += 1;
    }
    flush(&mut text, &mut tokens);
    tokens
}

/// Text of `tokens` with each place's starting text.
fn flatten(tokens: &[Token]) -> String {
    tokens
        .iter()
        .map(|t| match t {
            Token::Text(text) => text.as_str(),
            Token::Tab { default, .. } => default.as_deref().unwrap_or(""),
        })
        .collect()
}

/// The tab stop or variable starting with the `$` at `at`, moving past it;
/// none if what follows is not one (the `$` is then text).
fn tab_or_variable(chars: &[char], at: &mut usize) -> Option<Token> {
    let digits = |from: usize| {
        let mut end = from;
        while end < chars.len() && chars[end].is_ascii_digit() {
            end += 1;
        }
        end
    };
    let name_end = |from: usize| {
        let mut end = from;
        if end < chars.len() && (chars[end].is_ascii_alphabetic() || chars[end] == '_') {
            while end < chars.len() && (chars[end].is_ascii_alphanumeric() || chars[end] == '_') {
                end += 1;
            }
        }
        end
    };
    let number_of = |from: usize, to: usize| chars[from..to].iter().collect::<String>().parse::<u32>().ok();
    let start = *at + 1;
    match chars.get(start)? {
        c if c.is_ascii_digit() => {
            let end = digits(start);
            let number = number_of(start, end)?;
            *at = end;
            Some(Token::Tab { number, default: None })
        }
        c if c.is_ascii_alphabetic() || *c == '_' => {
            let end = name_end(start);
            let name: String = chars[*at..end].iter().collect();
            *at = end;
            Some(Token::Text(name))
        }
        '{' => {
            let inner = start + 1;
            let end = digits(inner);
            if end > inner {
                let number = number_of(inner, end)?;
                match chars.get(end)? {
                    '}' => {
                        *at = end + 1;
                        Some(Token::Tab { number, default: None })
                    }
                    ':' => {
                        let mut pos = end + 1;
                        let tokens = tokenize(chars, &mut pos, Nesting::Braces);
                        if chars.get(pos) != Some(&'}') {
                            return None;
                        }
                        *at = pos + 1;
                        Some(Token::Tab { number, default: Some(flatten(&tokens)) })
                    }
                    '|' => {
                        let mut pos = end + 1;
                        let mut first: Option<String> = None;
                        loop {
                            let tokens = tokenize(chars, &mut pos, Nesting::Choice);
                            first.get_or_insert_with(|| flatten(&tokens));
                            match chars.get(pos) {
                                Some(',') => pos += 1,
                                Some('|') if chars.get(pos + 1) == Some(&'}') => break,
                                _ => return None,
                            }
                        }
                        *at = pos + 2;
                        Some(Token::Tab { number, default: first })
                    }
                    _ => None,
                }
            } else {
                let end = name_end(inner);
                if end == inner {
                    return None;
                }
                match chars.get(end)? {
                    '}' => {
                        let written: String = chars[*at..=end].iter().collect();
                        *at = end + 1;
                        Some(Token::Text(written))
                    }
                    ':' => {
                        let mut pos = end + 1;
                        let tokens = tokenize(chars, &mut pos, Nesting::Braces);
                        if chars.get(pos) != Some(&'}') {
                            return None;
                        }
                        *at = pos + 1;
                        Some(Token::Text(flatten(&tokens)))
                    }
                    _ => None,
                }
            }
        }
        _ => None,
    }
}

const BUILTIN: &str = r##"
[[snippet]]
name = "Today's date"
trigger = "date"
body = "$DATE"

[[snippet]]
name = "Lorem ipsum"
trigger = "lorem"
body = "Lorem ipsum dolor sit amet, consectetur adipiscing elit, sed do eiusmod tempor incididunt ut labore et dolore magna aliqua."

[[snippet]]
name = "main function"
trigger = "main"
languages = ["c", "cpp"]
body = "int main(int argc, char *argv[])\n{\n\t$0\n\treturn 0;\n}"

[[snippet]]
name = "for loop"
trigger = "for"
languages = ["c", "cpp", "java", "js", "typescript", "jsx", "typescript-jsx", "c-sharp"]
body = "for (${1:int i = 0}; ${2:i < n}; ${3:i++}) {\n\t$0\n}"

[[snippet]]
name = "if"
trigger = "if"
languages = ["c", "cpp", "java", "js", "typescript", "jsx", "typescript-jsx", "c-sharp"]
body = "if (${1:condition}) {\n\t$0\n}"

[[snippet]]
name = "while loop"
trigger = "while"
languages = ["c", "cpp", "java", "js", "typescript", "c-sharp"]
body = "while (${1:condition}) {\n\t$0\n}"

[[snippet]]
name = "#include"
trigger = "inc"
languages = ["c", "cpp", "chdr", "cpphdr"]
body = "#include <${1:stdio.h}>"

[[snippet]]
name = "struct"
trigger = "struct"
languages = ["c", "cpp", "chdr", "cpphdr"]
body = "struct ${1:name} {\n\t$0\n};"

[[snippet]]
name = "printf"
trigger = "pf"
languages = ["c", "cpp"]
body = "printf(\"${1:%d}\\n\", ${2:value});"

[[snippet]]
name = "Function"
trigger = "fn"
languages = ["rust"]
body = "fn ${1:name}(${2}) {\n\t$0\n}"

[[snippet]]
name = "Test"
trigger = "test"
languages = ["rust"]
body = "#[test]\nfn ${1:it_works}() {\n\t$0\n}"

[[snippet]]
name = "Tests module"
trigger = "tests"
languages = ["rust"]
body = "#[cfg(test)]\nmod tests {\n\tuse super::*;\n\n\t#[test]\n\tfn ${1:it_works}() {\n\t\t$0\n\t}\n}"

[[snippet]]
name = "impl block"
trigger = "impl"
languages = ["rust"]
body = "impl ${1:Type} {\n\t$0\n}"

[[snippet]]
name = "match"
trigger = "match"
languages = ["rust"]
body = "match ${1:value} {\n\t${2:pattern} => $0,\n}"

[[snippet]]
name = "struct"
trigger = "struct"
languages = ["rust"]
body = "#[derive(Debug, Clone)]\nstruct ${1:Name} {\n\t$0\n}"

[[snippet]]
name = "Function"
trigger = "def"
languages = ["python", "python3"]
body = "def ${1:name}(${2}):\n\t${0:pass}"

[[snippet]]
name = "Class"
trigger = "class"
languages = ["python", "python3"]
body = "class ${1:Name}:\n\tdef __init__(self${2}):\n\t\t${0:pass}"

[[snippet]]
name = "Run as a script"
trigger = "ifmain"
languages = ["python", "python3"]
body = "if __name__ == \"__main__\":\n\t${0:main()}"

[[snippet]]
name = "try/except"
trigger = "try"
languages = ["python", "python3"]
body = "try:\n\t${1:pass}\nexcept ${2:Exception} as ${3:error}:\n\t${0:raise}"

[[snippet]]
name = "with open"
trigger = "with"
languages = ["python", "python3"]
body = "with open(${1:path}) as ${2:f}:\n\t$0"

[[snippet]]
name = "Function"
trigger = "func"
languages = ["go"]
body = "func ${1:name}(${2}) ${3:error} {\n\t$0\n}"

[[snippet]]
name = "if err != nil"
trigger = "iferr"
languages = ["go"]
body = "if err != nil {\n\treturn ${0:err}\n}"

[[snippet]]
name = "Test"
trigger = "test"
languages = ["go"]
body = "func Test${1:Name}(t *testing.T) {\n\t$0\n}"

[[snippet]]
name = "main package"
trigger = "main"
languages = ["go"]
body = "package main\n\nfunc main() {\n\t$0\n}"

[[snippet]]
name = "Function"
trigger = "function"
languages = ["js", "typescript", "jsx", "typescript-jsx"]
body = "function ${1:name}(${2}) {\n\t$0\n}"

[[snippet]]
name = "Arrow function"
trigger = "arrow"
languages = ["js", "typescript", "jsx", "typescript-jsx"]
body = "const ${1:name} = (${2}) => {\n\t$0\n};"

[[snippet]]
name = "console.log"
trigger = "log"
languages = ["js", "typescript", "jsx", "typescript-jsx"]
body = "console.log(${0:$SELECTION});"

[[snippet]]
name = "import"
trigger = "imp"
languages = ["js", "typescript", "jsx", "typescript-jsx"]
body = "import { $2 } from \"${1:module}\";"

[[snippet]]
name = "main method"
trigger = "main"
languages = ["java"]
body = "public static void main(String[] args) {\n\t$0\n}"

[[snippet]]
name = "System.out.println"
trigger = "sout"
languages = ["java"]
body = "System.out.println(${0});"

[[snippet]]
name = "Script header"
trigger = "bash"
languages = ["sh"]
body = "#!/usr/bin/env bash\nset -euo pipefail\n\n$0"

[[snippet]]
name = "if"
trigger = "if"
languages = ["sh"]
body = "if [ ${1:condition} ]; then\n\t$0\nfi"

[[snippet]]
name = "for loop"
trigger = "for"
languages = ["sh"]
body = "for ${1:item} in ${2:list}; do\n\t$0\ndone"

[[snippet]]
name = "Function"
trigger = "func"
languages = ["sh"]
body = "${1:name}() {\n\t$0\n}"

[[snippet]]
name = "HTML page"
trigger = "html5"
languages = ["html"]
body = "<!DOCTYPE html>\n<html lang=\"${1:en}\">\n<head>\n\t<meta charset=\"utf-8\">\n\t<meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\n\t<title>${2:Title}</title>\n</head>\n<body>\n\t$0\n</body>\n</html>"

[[snippet]]
name = "Link"
trigger = "a"
languages = ["html"]
body = "<a href=\"${1:https://}\">${0:$SELECTION}</a>"

[[snippet]]
name = "div"
trigger = "div"
languages = ["html"]
body = "<div class=\"${1}\">\n\t${0:$SELECTION}\n</div>"

[[snippet]]
name = "Link"
trigger = "link"
languages = ["markdown"]
body = "[${1:$SELECTION}](${2:https://})$0"

[[snippet]]
name = "Image"
trigger = "img"
languages = ["markdown"]
body = "![${1:description}](${2:path})$0"

[[snippet]]
name = "Code block"
trigger = "code"
languages = ["markdown"]
body = "```${1:language}\n${0:$SELECTION}\n```"

[[snippet]]
name = "Table"
trigger = "table"
languages = ["markdown"]
body = "| ${1:Column} | ${2:Column} |\n| --- | --- |\n| ${3} | ${4} |\n$0"
"##;

#[cfg(test)]
mod tests {
    use super::*;

    fn fill<'a>(selection: &'a str, line_indent: &'a str) -> Fill<'a> {
        Fill { selection, filename: "main.rs", indent: "    ", line_indent, comment: "//" }
    }

    #[test]
    fn built_in_snippets() {
        let library = Library::builtin();
        assert!(library.snippets.len() > 30);
        // A language's own snippet before one for every language.
        assert_eq!(library.find(Some("rust"), "fn").unwrap().name, "Function");
        assert_eq!(library.find(Some("python3"), "def").unwrap().languages, ["python", "python3"]);
        assert_eq!(library.find(Some("rust"), "date").unwrap().name, "Today's date");
        assert!(library.find(Some("rust"), "def").is_none(), "not Python's");
        assert!(library.find(None, "date").is_some(), "plain text gets the general ones");
        assert!(library.for_language(Some("go")).first().unwrap().languages.contains(&"go".to_string()));
        // Every trigger is one that typing can make.
        for snippet in &library.snippets {
            assert!(snippet.trigger.chars().all(is_trigger_char), "{}", snippet.trigger);
        }
    }

    #[test]
    fn saving_and_loading() {
        let dir = std::env::temp_dir().join(format!("indiedit-snippets-{}", std::process::id()));
        let path = dir.join("snippets.toml");
        assert_eq!(Library::load(&path).unwrap(), Library::builtin(), "none saved yet");
        let mut library = Library::builtin();
        library.snippets.push(Snippet {
            name: "Quote's \"test\"".into(),
            trigger: "q".into(),
            languages: vec![],
            description: "A tricky one".into(),
            body: "'''${1:x}'''\n\\$5".into(),
        });
        library.save(&path).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.starts_with("# indiEdit snippets."));
        assert_eq!(Library::load(&path).unwrap(), library, "round trip");
        std::fs::write(&path, "[[snippet]\nbroken").unwrap();
        assert!(Library::load(&path).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn parsing() {
        use Part::*;
        let text = |t: &str| Text(t.to_string());
        let stop = |n, t: &str| Stop(n, t.to_string());
        assert_eq!(
            parse("for (${1:int i = 0}; ${2:i < n}; ${3:i++}) {\n\t$0\n}"),
            [text("for ("), stop(1, "int i = 0"), text("; "), stop(2, "i < n"), text("; "), stop(3, "i++"), text(") {\n\t"), End, text("\n}")]
        );
        // ${0:text} keeps its text, as a last place to type.
        assert_eq!(parse("<a href=\"${1:url}\">${0:text}</a>"), [text("<a href=\""), stop(1, "url"), text("\">"), stop(2, "text"), End, text("</a>")]);
        // Numbered without gaps; the second $1 repeats the first.
        assert_eq!(parse("f($1, $3) $1"), [text("f("), stop(1, ""), text(", "), stop(2, ""), text(") "), Mirror(1), End]);
        // The place with text is the one typed in, wherever it is.
        assert_eq!(parse("<$1>${1:div}</$1>"), [text("<"), Mirror(1), text(">"), stop(1, "div"), text("</"), Mirror(1), text(">"), End]);
        // Escapes; other backslashes are text.
        assert_eq!(parse(r"cost \$5, \} \\ and \n"), [text(r"cost $5, } \ and \n"), End]);
        assert_eq!(parse(r"${1:a\}b}"), [stop(1, "a}b"), End]);
        // Variables not filled in stay as written.
        assert_eq!(parse("echo $HOME ${USER} ${X:none}"), [text("echo $HOME ${USER} none"), End]);
        // A dollar sign that starts nothing is text.
        assert_eq!(parse("a$ b$"), [text("a$ b$"), End]);
        assert_eq!(parse("${1:unclosed"), [text("${1:unclosed"), End]);
        // Nested places read as their text; choices as the first.
        assert_eq!(parse("${1:a ${2:b} c}"), [stop(1, "a b c"), End]);
        assert_eq!(parse("${1|one,two|} ${2|x\\,y,z|}"), [stop(1, "one"), text(" "), stop(2, "x,y"), End]);
        assert_eq!(parse(""), [End]);
        assert_eq!(plain(&parse("<$1>${1:div}</$1>${0:x}")), "<div>div</div>x");
    }

    #[test]
    fn preparing_text() {
        // Our variables filled in, escaped so the parser takes them as text.
        assert_eq!(prepare("log($SELECTION) ${FILENAME}", &fill("a$b}", "")), "log(a\\$b\\}) main.rs");
        assert_eq!(prepare("\\$SELECTION $SELECTIONS $1", &fill("x", "")), "\\$SELECTION $SELECTIONS $1", "escaped, longer, numbered");
        assert!(prepare("$DATE", &fill("", "")).starts_with("20"));
        assert_eq!(prepare("$LINE_COMMENT $FILENAME_BASE", &fill("", "")), "// main");
        assert_eq!(prepare("$CURRENT_YEAR", &fill("", "")), chrono::Local::now().format("%Y").to_string());
        // Tabs become the document's indentation, and later lines follow
        // the line the snippet goes on.
        assert_eq!(prepare("if x {\n\t$0\n}", &fill("", "  ")), "if x {\n      $0\n  }");
        assert_eq!(prepare("a\n\n\t\tb", &fill("", "")), "a\n\n        b");
    }
}
