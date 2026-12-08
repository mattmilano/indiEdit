//! Pure text-transformation functions used by the Text menu.
//!
//! These are deliberately free of any GTK / UI dependency so that they can be
//! unit-tested without a display. Each function takes the source text and
//! returns the transformed text; the editor layer is responsible for grabbing
//! the selection (or whole document), applying one of these, and writing the
//! result back inside a single undo group.
//!
//! Documents are edited with `\n` line breaks: a file's own line endings are
//! converted when it is opened and restored when it is saved (see
//! `editor::codec`), so these helpers only need to reason about `\n`. Text
//! pasted from elsewhere can still carry a stray `\r`, which they treat as an
//! ordinary character; saving converts it back to a line break.

/// Split `text` into logical lines, remembering whether it ended with a
/// trailing newline so it can be faithfully reconstructed.
fn split_lines(text: &str) -> (Vec<&str>, bool) {
    let trailing = text.ends_with('\n');
    let body = if trailing { &text[..text.len() - 1] } else { text };
    let lines = if body.is_empty() && !trailing {
        Vec::new()
    } else {
        body.split('\n').collect()
    };
    (lines, trailing)
}

/// Re-join lines produced by [`split_lines`], restoring the trailing newline.
fn rejoin<I, S>(lines: I, trailing: bool) -> String
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    let mut out = String::new();
    for (i, line) in lines.into_iter().enumerate() {
        if i > 0 {
            out.push('\n');
        }
        out.push_str(line.as_ref());
    }
    if trailing {
        out.push('\n');
    }
    out
}

// ---------------------------------------------------------------------------
// Case
// ---------------------------------------------------------------------------

pub fn to_uppercase(text: &str) -> String {
    text.to_uppercase()
}

pub fn to_lowercase(text: &str) -> String {
    text.to_lowercase()
}

/// Capitalize the first letter of each word and lowercase the remainder.
/// Apostrophes are treated as intra-word so contractions ("don't") survive.
pub fn to_title_case(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut at_word_start = true;
    for ch in text.chars() {
        if ch.is_alphabetic() {
            if at_word_start {
                out.extend(ch.to_uppercase());
            } else {
                out.extend(ch.to_lowercase());
            }
            at_word_start = false;
        } else {
            out.push(ch);
            // Keep apostrophes inside words; every other non-letter is a boundary.
            at_word_start = !matches!(ch, '\'' | '\u{2019}');
        }
    }
    out
}

/// Swap the case of every letter.
pub fn toggle_case(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        if ch.is_uppercase() {
            out.extend(ch.to_lowercase());
        } else if ch.is_lowercase() {
            out.extend(ch.to_uppercase());
        } else {
            out.push(ch);
        }
    }
    out
}

// ---------------------------------------------------------------------------
// Line operations
// ---------------------------------------------------------------------------

/// Sort lines. `descending` reverses order, `case_insensitive` folds case for
/// comparison, `remove_duplicates` drops repeated lines after sorting.
pub fn sort_lines(text: &str, descending: bool, case_insensitive: bool, remove_duplicates: bool) -> String {
    let (lines, trailing) = split_lines(text);
    let mut owned: Vec<String> = lines.iter().map(|s| s.to_string()).collect();

    owned.sort_by(|a, b| {
        let ord = if case_insensitive {
            a.to_lowercase().cmp(&b.to_lowercase())
        } else {
            a.cmp(b)
        };
        if descending {
            ord.reverse()
        } else {
            ord
        }
    });

    if remove_duplicates {
        let mut seen = std::collections::HashSet::new();
        owned.retain(|l| {
            let key = if case_insensitive { l.to_lowercase() } else { l.clone() };
            seen.insert(key)
        });
    }

    rejoin(owned, trailing)
}

/// Remove duplicate lines while preserving the original order (keeps the first
/// occurrence of each line).
pub fn remove_duplicate_lines(text: &str, case_insensitive: bool) -> String {
    let (lines, trailing) = split_lines(text);
    let mut seen = std::collections::HashSet::new();
    let kept: Vec<&str> = lines
        .into_iter()
        .filter(|l| {
            let key = if case_insensitive {
                l.to_lowercase()
            } else {
                l.to_string()
            };
            seen.insert(key)
        })
        .collect();
    rejoin(kept, trailing)
}

/// Reverse the order of lines.
pub fn reverse_lines(text: &str) -> String {
    let (lines, trailing) = split_lines(text);
    rejoin(lines.into_iter().rev(), trailing)
}

/// Prefix a right-aligned line number ("`  1: `") to each line.
pub fn add_line_numbers(text: &str) -> String {
    let (lines, trailing) = split_lines(text);
    let width = lines.len().to_string().len();
    let numbered: Vec<String> = lines
        .iter()
        .enumerate()
        .map(|(i, line)| format!("{:>width$}: {}", i + 1, line, width = width))
        .collect();
    rejoin(numbered, trailing)
}

/// Remove a leading line number (optionally followed by `:`, `.` or `)` and a
/// space) from each line. Lines without a leading number are left untouched.
pub fn remove_line_numbers(text: &str) -> String {
    let (lines, trailing) = split_lines(text);
    let stripped: Vec<String> = lines
        .iter()
        .map(|line| {
            let bytes = line.as_bytes();
            let mut i = 0;
            while i < bytes.len() && (bytes[i] == b' ' || bytes[i] == b'\t') {
                i += 1;
            }
            let digits_start = i;
            while i < bytes.len() && bytes[i].is_ascii_digit() {
                i += 1;
            }
            if i == digits_start {
                return line.to_string(); // no leading number
            }
            if i < bytes.len() && matches!(bytes[i], b':' | b'.' | b')') {
                i += 1;
            }
            if i < bytes.len() && (bytes[i] == b' ' || bytes[i] == b'\t') {
                i += 1;
            }
            line[i..].to_string()
        })
        .collect();
    rejoin(stripped, trailing)
}

/// Wrap each line in `prefix` and `suffix`.
pub fn prefix_suffix_lines(text: &str, prefix: &str, suffix: &str) -> String {
    let (lines, trailing) = split_lines(text);
    let out: Vec<String> = lines
        .iter()
        .map(|line| format!("{}{}{}", prefix, line, suffix))
        .collect();
    rejoin(out, trailing)
}

// ---------------------------------------------------------------------------
// Whitespace / cleanup
// ---------------------------------------------------------------------------

/// Remove trailing spaces and tabs from every line.
pub fn trim_trailing_whitespace(text: &str) -> String {
    let (lines, trailing) = split_lines(text);
    let out: Vec<&str> = lines
        .iter()
        .map(|line| line.trim_end_matches([' ', '\t']))
        .collect();
    rejoin(out, trailing)
}

/// Characters that take no space and show nothing: zero-width spaces and
/// (non-)joiners, word joiners, direction marks, the byte-order mark, soft
/// hyphens, fillers. Copied along with text from email and web pages, they
/// hide in a document, and at the start of a line hide its Markdown.
pub fn is_invisible(c: char) -> bool {
    matches!(
        c,
        '\u{00AD}'
            | '\u{034F}'
            | '\u{061C}'
            | '\u{115F}'
            | '\u{1160}'
            | '\u{17B4}'
            | '\u{17B5}'
            | '\u{180E}'
            | '\u{200B}'..='\u{200F}'
            | '\u{202A}'..='\u{202E}'
            | '\u{2060}'..='\u{2064}'
            | '\u{2066}'..='\u{206F}'
            | '\u{3164}'
            | '\u{FEFF}'
            | '\u{FFA0}'
    )
}

/// What Zap Gremlins removes: control characters other than tab and newline
/// (NUL, bell, form feed, DEL, C1 controls...), and invisible characters but
/// the zero-width joiner, which binds emoji such as 👨‍👩‍👧 together.
pub fn is_gremlin(c: char) -> bool {
    (c.is_control() && c != '\n' && c != '\t') || (is_invisible(c) && c != '\u{200D}')
}

/// Remove "gremlins" (see [`is_gremlin`]).
pub fn zap_gremlins(text: &str) -> String {
    text.chars().filter(|&c| !is_gremlin(c)).collect()
}

/// `text` without the invisible characters before the first visible one of
/// each line (spaces and tabs stay), where they mean nothing and stop the
/// line being read as Markdown (a quote, a list item...); and how many there
/// were. Its first line counts as starting a line if `at_line_start`.
pub fn trim_invisible_line_starts(text: &str, at_line_start: bool) -> (String, usize) {
    let mut out = String::with_capacity(text.len());
    let mut removed = 0;
    let mut start = at_line_start;
    for c in text.chars() {
        if start && is_invisible(c) {
            removed += 1;
            continue;
        }
        out.push(c);
        start = match c {
            '\n' | '\r' => true,
            ' ' | '\t' => start,
            _ => false,
        };
    }
    (out, removed)
}

/// Expand every tab into spaces up to the next multiple of `tab_width`,
/// tracking the visual column and resetting at each newline.
pub fn detab(text: &str, tab_width: usize) -> String {
    let tw = tab_width.max(1);
    let mut out = String::with_capacity(text.len());
    let mut col = 0;
    for ch in text.chars() {
        match ch {
            '\t' => {
                let spaces = tw - (col % tw);
                for _ in 0..spaces {
                    out.push(' ');
                }
                col += spaces;
            }
            '\n' => {
                out.push('\n');
                col = 0;
            }
            _ => {
                out.push(ch);
                col += 1;
            }
        }
    }
    out
}

/// Convert the *leading* whitespace of each line into tabs where a tab stop is
/// reached, preserving visual indentation. Only indentation is touched so that
/// spaces inside prose or code are never disturbed.
pub fn entab(text: &str, tab_width: usize) -> String {
    let tw = tab_width.max(1);
    let (lines, trailing) = split_lines(text);
    let out: Vec<String> = lines.iter().map(|line| entab_leading(line, tw)).collect();
    rejoin(out, trailing)
}

fn entab_leading(line: &str, tw: usize) -> String {
    let indent_end = line
        .find(|c: char| c != ' ' && c != '\t')
        .unwrap_or(line.len());
    let (indent, rest) = line.split_at(indent_end);

    // Visual width of the existing indentation.
    let mut end_col = 0;
    for ch in indent.chars() {
        if ch == '\t' {
            end_col += tw - (end_col % tw);
        } else {
            end_col += 1;
        }
    }

    let mut out = String::with_capacity(line.len());
    let mut col = 0;
    loop {
        let next_stop = col + (tw - (col % tw));
        if next_stop <= end_col {
            out.push('\t');
            col = next_stop;
        } else {
            break;
        }
    }
    while col < end_col {
        out.push(' ');
        col += 1;
    }
    out.push_str(rest);
    out
}

// ---------------------------------------------------------------------------
// Quotes
// ---------------------------------------------------------------------------

/// Convert curly/smart quotes back to straight ASCII quotes.
pub fn straighten_quotes(text: &str) -> String {
    text.chars()
        .map(|c| match c {
            '\u{201C}' | '\u{201D}' | '\u{201E}' | '\u{201F}' => '"',
            '\u{2018}' | '\u{2019}' | '\u{201A}' | '\u{201B}' => '\'',
            other => other,
        })
        .collect()
}

/// Convert straight quotes into typographic ("smart") quotes based on context.
pub fn educate_quotes(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len());
    for i in 0..chars.len() {
        let prev = if i > 0 { Some(chars[i - 1]) } else { None };
        match chars[i] {
            '"' => out.push(if is_opening_context(prev) {
                '\u{201C}' // “
            } else {
                '\u{201D}' // ”
            }),
            '\'' => {
                if prev.is_some_and(|p| p.is_alphanumeric()) {
                    out.push('\u{2019}'); // ’ apostrophe / closing
                } else if is_opening_context(prev) {
                    out.push('\u{2018}'); // ‘ opening
                } else {
                    out.push('\u{2019}'); // ’ closing
                }
            }
            other => out.push(other),
        }
    }
    out
}

fn is_opening_context(prev: Option<char>) -> bool {
    match prev {
        None => true,
        Some(p) => p.is_whitespace() || matches!(p, '(' | '[' | '{' | '<' | '\u{2014}' | '\u{2013}'),
    }
}

// ---------------------------------------------------------------------------
// Wrapping
// ---------------------------------------------------------------------------

/// Join all lines of the selection into paragraphs separated by blank lines,
/// collapsing internal runs of whitespace to a single space. Useful for undoing
/// hard-wrapped text ("Remove Line Breaks").
pub fn remove_line_breaks(text: &str) -> String {
    let (lines, trailing) = split_lines(text);
    let mut out: Vec<String> = Vec::new();
    let mut current: Vec<&str> = Vec::new();
    for line in &lines {
        if line.trim().is_empty() {
            if !current.is_empty() {
                out.push(current.join(" "));
                current.clear();
            }
            out.push(String::new());
        } else {
            current.push(line.trim());
        }
    }
    if !current.is_empty() {
        out.push(current.join(" "));
    }
    rejoin(out, trailing)
}

/// Greedily hard-wrap text to `width` columns, reflowing paragraphs (runs of
/// non-blank lines) and preserving blank lines as paragraph separators.
pub fn hard_wrap(text: &str, width: usize) -> String {
    let width = width.max(1);
    let (lines, trailing) = split_lines(text);
    let mut out: Vec<String> = Vec::new();
    let mut paragraph: Vec<&str> = Vec::new();
    for line in &lines {
        if line.trim().is_empty() {
            wrap_paragraph(&paragraph, width, &mut out);
            paragraph.clear();
            out.push(String::new());
        } else {
            paragraph.push(line);
        }
    }
    wrap_paragraph(&paragraph, width, &mut out);
    rejoin(out, trailing)
}

fn wrap_paragraph(paragraph: &[&str], width: usize, out: &mut Vec<String>) {
    if paragraph.is_empty() {
        return;
    }
    let joined = paragraph.join(" ");
    let mut current = String::new();
    for word in joined.split_whitespace() {
        if current.is_empty() {
            current.push_str(word);
        } else if current.chars().count() + 1 + word.chars().count() <= width {
            current.push(' ');
            current.push_str(word);
        } else {
            out.push(std::mem::take(&mut current));
            current.push_str(word);
        }
    }
    if !current.is_empty() {
        out.push(current);
    }
}

// ---------------------------------------------------------------------------
// Process lines containing (grep)
// ---------------------------------------------------------------------------

/// A compiled line matcher backing "Process Lines Containing". Supports literal
/// substring matching or full regular expressions, each optionally case-folded.
struct LineMatcher {
    regex: Option<regex::Regex>,
    literal: Option<String>,
    case_insensitive: bool,
}

impl LineMatcher {
    fn new(pattern: &str, is_regex: bool, case_insensitive: bool) -> Result<Self, String> {
        if is_regex {
            let re = regex::RegexBuilder::new(pattern)
                .case_insensitive(case_insensitive)
                .build()
                .map_err(|e| e.to_string())?;
            Ok(Self { regex: Some(re), literal: None, case_insensitive })
        } else {
            let literal = if case_insensitive {
                pattern.to_lowercase()
            } else {
                pattern.to_string()
            };
            Ok(Self { regex: None, literal: Some(literal), case_insensitive })
        }
    }

    fn is_match(&self, line: &str) -> bool {
        if let Some(re) = &self.regex {
            re.is_match(line)
        } else if let Some(lit) = &self.literal {
            if self.case_insensitive {
                line.to_lowercase().contains(lit)
            } else {
                line.contains(lit)
            }
        } else {
            false
        }
    }
}

/// Keep or remove lines depending on whether they match `pattern`. When
/// `keep_matching` is true, only matching lines survive; otherwise matching
/// lines are removed. Returns an error string if a regex pattern is invalid.
pub fn filter_lines(
    text: &str,
    pattern: &str,
    is_regex: bool,
    case_insensitive: bool,
    keep_matching: bool,
) -> Result<String, String> {
    let (lines, trailing) = split_lines(text);
    let matcher = LineMatcher::new(pattern, is_regex, case_insensitive)?;
    let kept: Vec<&str> = lines
        .into_iter()
        .filter(|line| matcher.is_match(line) == keep_matching)
        .collect();
    Ok(rejoin(kept, trailing))
}

/// Return only the lines that match `pattern` (for "copy matching lines to a
/// new document"). The result always ends with a newline when non-empty.
pub fn extract_matching_lines(
    text: &str,
    pattern: &str,
    is_regex: bool,
    case_insensitive: bool,
) -> Result<String, String> {
    let (lines, _) = split_lines(text);
    let matcher = LineMatcher::new(pattern, is_regex, case_insensitive)?;
    let matched: Vec<&str> = lines
        .into_iter()
        .filter(|line| matcher.is_match(line))
        .collect();
    let mut out = matched.join("\n");
    if !out.is_empty() {
        out.push('\n');
    }
    Ok(out)
}

// ---------------------------------------------------------------------------
// Columns (delimited text)
// ---------------------------------------------------------------------------

/// Extract a single 0-based column from delimited text (one value per line).
/// Rows without that column contribute an empty line.
pub fn extract_column(text: &str, delimiter: char, index: usize) -> String {
    let (lines, trailing) = split_lines(text);
    let col: Vec<String> = lines
        .iter()
        .map(|line| line.split(delimiter).nth(index).unwrap_or("").to_string())
        .collect();
    rejoin(col, trailing)
}

/// Remove a single 0-based column from delimited text, re-joining the remaining
/// fields with `delimiter`. Rows without that column are left unchanged.
pub fn remove_column(text: &str, delimiter: char, index: usize) -> String {
    let (lines, trailing) = split_lines(text);
    let delim = delimiter.to_string();
    let out: Vec<String> = lines
        .iter()
        .map(|line| {
            let mut fields: Vec<&str> = line.split(delimiter).collect();
            if index < fields.len() {
                fields.remove(index);
            }
            fields.join(&delim)
        })
        .collect();
    rejoin(out, trailing)
}

// ---------------------------------------------------------------------------
// Text Factory (chained transforms)
// ---------------------------------------------------------------------------

/// The no-argument transforms that can be chained in a Text Factory, as
/// `(stable id, human label)` pairs. The id is what gets serialized to disk.
pub fn factory_steps() -> &'static [(&'static str, &'static str)] {
    &[
        ("uppercase", "UPPERCASE"),
        ("lowercase", "lowercase"),
        ("title-case", "Title Case"),
        ("toggle-case", "Toggle Case"),
        ("sort", "Sort Lines"),
        ("sort-desc", "Sort Lines (Descending)"),
        ("dedup", "Remove Duplicate Lines"),
        ("reverse", "Reverse Lines"),
        ("trim-trailing", "Trim Trailing Whitespace"),
        ("entab", "Entab"),
        ("detab", "Detab"),
        ("zap-gremlins", "Zap Gremlins"),
        ("straighten-quotes", "Straighten Quotes"),
        ("educate-quotes", "Educate Quotes"),
        ("remove-line-breaks", "Remove Line Breaks"),
        ("hard-wrap-80", "Hard Wrap at 80"),
    ]
}

/// Human label for a factory step id (falls back to the id itself).
pub fn factory_step_label(id: &str) -> &str {
    factory_steps()
        .iter()
        .find(|(step_id, _)| *step_id == id)
        .map(|(_, label)| *label)
        .unwrap_or(id)
}

/// Apply a single named Text Factory step. Steps that would normally take a
/// parameter use sensible fixed defaults (tab width 4, wrap column 80).
pub fn apply_step(id: &str, text: &str) -> String {
    match id {
        "uppercase" => to_uppercase(text),
        "lowercase" => to_lowercase(text),
        "title-case" => to_title_case(text),
        "toggle-case" => toggle_case(text),
        "sort" => sort_lines(text, false, false, false),
        "sort-desc" => sort_lines(text, true, false, false),
        "dedup" => remove_duplicate_lines(text, false),
        "reverse" => reverse_lines(text),
        "trim-trailing" => trim_trailing_whitespace(text),
        "entab" => entab(text, 4),
        "detab" => detab(text, 4),
        "zap-gremlins" => zap_gremlins(text),
        "straighten-quotes" => straighten_quotes(text),
        "educate-quotes" => educate_quotes(text),
        "remove-line-breaks" => remove_line_breaks(text),
        "hard-wrap-80" => hard_wrap(text, 80),
        _ => text.to_string(),
    }
}

/// Apply an ordered chain of factory steps to `text`.
/// Save a Text Factory's `steps` as `name` in the folder `dir`, returning
/// the file. The name is the file's, so it may not reach another folder
/// (`/`, or a leading `.` as in `../settings`) or be a hidden file.
pub fn save_factory(dir: &std::path::Path, name: &str, steps: &[String]) -> Result<std::path::PathBuf, String> {
    let name = name.trim();
    if name.is_empty() {
        return Err("Please enter a name for the factory.".into());
    }
    if name.contains('/') || name.starts_with('.') || name.chars().any(char::is_control) || name.len() > 200 {
        return Err(format!(
            "\u{201c}{}\u{201d} can't be a factory's name: it is used as a file name, so it can't contain \u{201c}/\u{201d} or start with a dot.",
            name.escape_debug()
        ));
    }
    let path = dir.join(format!("{name}.json"));
    let json = serde_json::to_string_pretty(steps).map_err(|e| e.to_string())?;
    crate::config::write_file(&path, &json).map_err(|e| e.to_string())?;
    Ok(path)
}

pub fn apply_factory(steps: &[String], text: &str) -> String {
    steps
        .iter()
        .fold(text.to_string(), |acc, id| apply_step(id, &acc))
}

// ===========================================================================
// Tests
// ===========================================================================

#[cfg(test)]
mod tests {
    /// A factory's name is its file's, kept in the factories folder.
    #[test]
    fn factory_names_stay_in_their_folder() {
        let tree = crate::ui::test_support::TempTree::new(&[]);
        let dir = tree.path().join("config/factories");
        let steps = vec!["trim".to_string()];
        let elsewhere = tree.path().join("elsewhere").to_string_lossy().into_owned();
        for bad in ["../settings", "../../x", &elsewhere, "a/b", ".hidden", "..", "", "  ", "a\nb"] {
            assert!(save_factory(&dir, bad, &steps).is_err(), "{bad:?} accepted");
        }
        assert_eq!(std::fs::read_dir(tree.path()).unwrap().count(), 0, "nothing was written");
        let saved = save_factory(&dir, " Clean Up ", &steps).unwrap();
        assert_eq!(saved, dir.join("Clean Up.json"));
        assert_eq!(serde_json::from_str::<Vec<String>>(&std::fs::read_to_string(saved).unwrap()).unwrap(), steps);
    }

    use super::*;

    #[test]
    fn case_transforms() {
        assert_eq!(to_uppercase("Hello, World"), "HELLO, WORLD");
        assert_eq!(to_lowercase("Hello, World"), "hello, world");
        assert_eq!(to_title_case("hello world"), "Hello World");
        assert_eq!(to_title_case("don't stop"), "Don't Stop");
        assert_eq!(to_title_case("HELLO-world"), "Hello-World");
        assert_eq!(toggle_case("Hello"), "hELLO");
    }

    #[test]
    fn title_case_is_unicode_aware() {
        assert_eq!(to_title_case("étude café"), "Étude Café");
    }

    #[test]
    fn sort_basic_ascending() {
        assert_eq!(sort_lines("banana\napple\ncherry\n", false, false, false), "apple\nbanana\ncherry\n");
    }

    #[test]
    fn sort_descending() {
        assert_eq!(sort_lines("apple\nbanana\ncherry", true, false, false), "cherry\nbanana\napple");
    }

    #[test]
    fn sort_case_insensitive() {
        assert_eq!(sort_lines("Banana\napple\nCherry\n", false, true, false), "apple\nBanana\nCherry\n");
    }

    #[test]
    fn sort_with_dedup() {
        assert_eq!(sort_lines("b\na\nb\na\n", false, false, true), "a\nb\n");
    }

    #[test]
    fn dedup_preserves_order() {
        assert_eq!(remove_duplicate_lines("b\na\nb\nc\na\n", false), "b\na\nc\n");
        assert_eq!(remove_duplicate_lines("A\na\nB\n", true), "A\nB\n");
    }

    #[test]
    fn reverse() {
        assert_eq!(reverse_lines("one\ntwo\nthree\n"), "three\ntwo\none\n");
    }

    #[test]
    fn line_numbers_roundtrip() {
        let numbered = add_line_numbers("alpha\nbeta\ngamma\n");
        assert_eq!(numbered, "1: alpha\n2: beta\n3: gamma\n");
        assert_eq!(remove_line_numbers(&numbered), "alpha\nbeta\ngamma\n");
    }

    #[test]
    fn line_numbers_alignment() {
        let text = (1..=10).map(|_| "x").collect::<Vec<_>>().join("\n");
        let numbered = add_line_numbers(&text);
        assert!(numbered.starts_with(" 1: x\n"));
        assert!(numbered.contains("10: x"));
    }

    #[test]
    fn remove_line_numbers_leaves_plain_lines() {
        assert_eq!(remove_line_numbers("hello\n42 answers\n"), "hello\nanswers\n");
    }

    #[test]
    fn prefix_suffix() {
        assert_eq!(prefix_suffix_lines("a\nb\n", "<", ">"), "<a>\n<b>\n");
        assert_eq!(prefix_suffix_lines("x", "// ", ""), "// x");
    }

    #[test]
    fn trim_trailing() {
        assert_eq!(trim_trailing_whitespace("a  \nb\t\nc\n"), "a\nb\nc\n");
    }

    #[test]
    fn zap() {
        assert_eq!(zap_gremlins("a\u{0}b\u{7}c\td\n"), "abc\td\n");
        // Invisible characters too (as copied from an email), but not the
        // joiner inside an emoji.
        assert_eq!(zap_gremlins("\u{200c}> Hi\u{200b} there\u{feff}\u{ad}\u{34f}"), "> Hi there");
        assert_eq!(zap_gremlins("👨\u{200d}👩\u{200d}👧"), "👨\u{200d}👩\u{200d}👧");
        assert_eq!(
            trim_invisible_line_starts("\u{200c}> Quote\n \u{200b}- item\nin\u{200c}side\r\n\u{feff}x", true),
            ("> Quote\n - item\nin\u{200c}side\r\nx".to_string(), 3)
        );
        assert_eq!(trim_invisible_line_starts("\u{200c}mid-line", false), ("\u{200c}mid-line".to_string(), 0));
    }

    #[test]
    fn detab_respects_tab_stops() {
        assert_eq!(detab("\tx", 4), "    x");
        assert_eq!(detab("a\tb", 4), "a   b");
        assert_eq!(detab("ab\tc", 4), "ab  c");
    }

    #[test]
    fn entab_leading_only() {
        assert_eq!(entab("    x", 4), "\tx");
        assert_eq!(entab("        x", 4), "\t\tx");
        // Interior spaces are preserved (prose is never mangled).
        assert_eq!(entab("the quick", 4), "the quick");
    }

    #[test]
    fn entab_detab_indentation_roundtrip() {
        assert_eq!(detab(&entab("        code", 4), 4), "        code");
    }

    #[test]
    fn straighten() {
        assert_eq!(straighten_quotes("\u{201C}hi\u{201D} \u{2018}yo\u{2019}"), "\"hi\" 'yo'");
    }

    #[test]
    fn educate() {
        assert_eq!(educate_quotes("\"hi\""), "\u{201C}hi\u{201D}");
        assert_eq!(educate_quotes("don't"), "don\u{2019}t");
        assert_eq!(educate_quotes("'quoted'"), "\u{2018}quoted\u{2019}");
    }

    #[test]
    fn wrap_reflows_paragraph() {
        let input = "the quick brown\nfox jumps\n";
        // width 9 -> "the quick" (9) then "brown fox" (9) then "jumps"
        assert_eq!(hard_wrap(input, 9), "the quick\nbrown fox\njumps\n");
    }

    #[test]
    fn wrap_preserves_blank_lines() {
        let input = "a b c\n\nd e f\n";
        assert_eq!(hard_wrap(input, 3), "a b\nc\n\nd e\nf\n");
    }

    #[test]
    fn remove_breaks_joins_paragraphs() {
        assert_eq!(remove_line_breaks("one\ntwo\n\nthree\nfour\n"), "one two\n\nthree four\n");
    }

    #[test]
    fn empty_input_is_stable() {
        for f in [to_uppercase, to_lowercase, to_title_case, reverse_lines, zap_gremlins] {
            assert_eq!(f(""), "");
        }
        assert_eq!(sort_lines("", false, false, false), "");
        assert_eq!(hard_wrap("", 10), "");
    }

    #[test]
    fn filter_lines_literal() {
        let text = "error: bad\ninfo: ok\nerror: worse\n";
        assert_eq!(filter_lines(text, "error", false, false, false).unwrap(), "info: ok\n");
        assert_eq!(filter_lines(text, "error", false, false, true).unwrap(), "error: bad\nerror: worse\n");
    }

    #[test]
    fn filter_lines_regex_and_case() {
        let text = "Apple\nbanana\nAPRICOT\n";
        assert_eq!(filter_lines(text, "^a", true, true, true).unwrap(), "Apple\nAPRICOT\n");
        assert!(filter_lines(text, "(", true, false, true).is_err()); // invalid regex
    }

    #[test]
    fn extract_matching() {
        let text = "keep 1\ndrop\nkeep 2\n";
        assert_eq!(extract_matching_lines(text, "keep", false, false).unwrap(), "keep 1\nkeep 2\n");
        assert_eq!(extract_matching_lines(text, "zzz", false, false).unwrap(), "");
    }

    #[test]
    fn column_extract_and_remove() {
        let csv = "a,b,c\nd,e,f\n";
        assert_eq!(extract_column(csv, ',', 1), "b\ne\n");
        assert_eq!(remove_column(csv, ',', 1), "a,c\nd,f\n");
        // Out-of-range column: extract yields blanks, remove is a no-op.
        assert_eq!(extract_column(csv, ',', 9), "\n\n");
        assert_eq!(remove_column(csv, ',', 9), csv);
    }

    #[test]
    fn factory_chains_steps() {
        let steps = vec!["dedup".to_string(), "sort".to_string(), "uppercase".to_string()];
        assert_eq!(apply_factory(&steps, "b\na\nb\n"), "A\nB\n");
        // Unknown step ids are skipped (no-op).
        assert_eq!(apply_factory(&["bogus".to_string()], "x"), "x");
    }

    #[test]
    fn factory_step_labels_resolve() {
        assert_eq!(factory_step_label("uppercase"), "UPPERCASE");
        assert_eq!(factory_step_label("unknown-id"), "unknown-id");
    }
}
