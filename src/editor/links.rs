//! Links for Ctrl+K: making one of the selection, or, in Markdown, taking
//! off the one the cursor is in.
//!
//! The selection becomes the link's words and the cursor goes where its
//! address is typed, `[words](|)`; a selected address becomes the address,
//! with the cursor where the words go, `[|](https://...)`. Spaces at the
//! ends of the selection, and a line's own Markdown (`- `, `> `, `## `),
//! stay outside the link. Markdown's links don't reach across paragraphs,
//! so a selection that does is refused.

use std::ops::Range;

#[derive(Debug, PartialEq, Eq)]
pub enum Link {
    /// Write `lead`, the link, then `trail` in place of the selection. An
    /// empty `text` or `address` is a place to type; the cursor goes to the
    /// first.
    New { lead: String, text: String, address: String, trail: String },
    /// The selection is in a link: bytes `range` of the document become
    /// `text`, the link's words.
    Unlink { range: Range<usize>, text: String },
    /// Why there can be no link here.
    Refused(&'static str),
}

/// What Ctrl+K does in the Markdown `document` with bytes `selection`
/// selected (an empty range is the cursor).
pub fn toggle_markdown(document: &str, selection: Range<usize>) -> Link {
    for (range, words, address) in links(document) {
        let inside = if selection.is_empty() {
            range.start < selection.start && selection.start < range.end
        } else {
            range.start <= selection.start && selection.end <= range.end
        };
        if inside {
            let text = if words.is_empty() { address } else { document[words].to_string() };
            return Link::Unlink { range, text };
        }
        if range.start < selection.end && selection.start < range.end {
            return Link::Refused("The selection has a link in it already.");
        }
    }
    let chosen = &document[selection.clone()];
    let at_line_start = selection.start == 0 || document.as_bytes()[selection.start - 1] == b'\n';
    let later_lines = chosen.split('\n').skip(1);
    if later_lines.clone().any(|line| line.trim().is_empty() || starts_block(line)) {
        return Link::Refused("A link can't reach across paragraphs, list items or quotes: select words within one.");
    }
    let prefix = if at_line_start { crate::editor::emphasis::block_prefix(chosen.split('\n').next().unwrap_or("")) } else { 0 };
    match new(chosen, prefix) {
        Link::New { lead, text, address, trail } => {
            let address = if address.chars().filter(|&c| c == '(').count() == address.chars().filter(|&c| c == ')').count() {
                address
            } else {
                format!("<{address}>")
            };
            Link::New { lead, text: balanced_brackets(&text), address, trail }
        }
        other => other,
    }
}

/// What Ctrl+K does in an HTML document (or any other but Markdown) with
/// `chosen` selected: an `<a href>` around it.
pub fn new_html(chosen: &str) -> Link {
    match new(chosen, 0) {
        Link::New { lead, text, address, trail } => Link::New { lead, text, address: address.replace('"', "&quot;"), trail },
        other => other,
    }
}

/// The parts of a new link of `chosen`, whose first `prefix` bytes are
/// Markdown that starts a line and stays outside it.
fn new(chosen: &str, prefix: usize) -> Link {
    let (outside, rest) = chosen.split_at(prefix);
    let core = rest.trim();
    if core.is_empty() {
        return Link::New { lead: chosen.to_string(), text: String::new(), address: String::new(), trail: String::new() };
    }
    let start = rest.len() - rest.trim_start().len();
    let lead = format!("{outside}{}", &rest[..start]);
    let trail = rest[start + core.len()..].to_string();
    match as_address(core) {
        Some(address) => Link::New { lead, text: String::new(), address, trail },
        None => Link::New { lead, text: core.to_string(), address: String::new(), trail },
    }
}

/// `text` as a link's address, if it is one: a web or mail address, or a
/// bare `www.` name or email address, given the scheme they need.
fn as_address(text: &str) -> Option<String> {
    if text.chars().any(char::is_whitespace) {
        return None;
    }
    let lower = text.to_ascii_lowercase();
    if ["http://", "https://", "mailto:"].iter().any(|scheme| lower.starts_with(scheme)) && text.len() > 8 {
        return Some(text.to_string());
    }
    if lower.starts_with("www.") && text[4..].contains('.') {
        return Some(format!("https://{text}"));
    }
    let email = text.split_once('@').filter(|(name, domain)| {
        !name.is_empty() && domain.contains('.') && !domain.starts_with('.') && !domain.ends_with('.') && !domain.contains('@')
    });
    email.map(|_| format!("mailto:{text}"))
}

/// `text` with its square brackets escaped, if they don't pair up (an
/// unpaired `]` would end the link's words early).
fn balanced_brackets(text: &str) -> String {
    let mut depth = 0i32;
    let mut escaped = false;
    let mut balanced = true;
    for c in text.chars() {
        match c {
            _ if escaped => escaped = false,
            '\\' => escaped = true,
            '[' => depth += 1,
            ']' => {
                depth -= 1;
                balanced &= depth >= 0;
            }
            _ => {}
        }
    }
    if balanced && depth == 0 {
        return text.to_string();
    }
    let mut out = String::with_capacity(text.len() + 4);
    let mut escaped = false;
    for c in text.chars() {
        if !escaped && (c == '[' || c == ']') {
            out.push('\\');
        }
        escaped = !escaped && c == '\\';
        out.push(c);
    }
    out
}

/// Whether `line` starts a block of its own (a quote, heading or list
/// item), which a link's words can't run on into.
fn starts_block(line: &str) -> bool {
    let indent = line.len() - line.trim_start_matches([' ', '\t']).len();
    crate::editor::emphasis::block_prefix(line) > indent
}

/// The links in `document`: each one's bytes, its words' bytes (empty
/// when it has none), and its address.
fn links(document: &str) -> Vec<(Range<usize>, Range<usize>, String)> {
    use pulldown_cmark::{Event, Parser, Tag, TagEnd};
    let mut found = Vec::new();
    let mut open: Vec<(Range<usize>, Option<Range<usize>>, String)> = Vec::new();
    for (event, range) in Parser::new_ext(document, crate::editor::markup::markdown_options()).into_offset_iter() {
        match event {
            Event::Start(Tag::Link { dest_url, .. }) => open.push((range, None, dest_url.to_string())),
            Event::End(TagEnd::Link) => {
                if let Some((range, words, address)) = open.pop() {
                    found.push((range.clone(), words.unwrap_or(range.start..range.start), address));
                }
            }
            _ => {
                if let Some((_, words, _)) = open.last_mut() {
                    *words = Some(match words.take() {
                        Some(w) => w.start.min(range.start)..w.end.max(range.end),
                        None => range,
                    });
                }
            }
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Ctrl+K on `marked`, where `«` and `»` stand for the selection's ends
    /// (or `|` for the cursor).
    fn toggle(marked: &str) -> Link {
        let (document, selection) = if let Some(at) = marked.find('|') {
            (marked.replace('|', ""), at..at)
        } else {
            let start = marked.find('«').unwrap();
            let end = marked.find('»').unwrap() - '«'.len_utf8();
            (marked.replace(['«', '»'], ""), start..end)
        };
        toggle_markdown(&document, selection)
    }

    fn new(lead: &str, text: &str, address: &str, trail: &str) -> Link {
        Link::New { lead: lead.into(), text: text.into(), address: address.into(), trail: trail.into() }
    }

    #[test]
    fn the_selection_becomes_the_words() {
        assert_eq!(toggle("See «the guide» here."), new("", "the guide", "", ""));
        assert_eq!(toggle("See « the guide » here."), new(" ", "the guide", "", " "), "spaces stay outside");
        assert_eq!(toggle("«- an item»\n"), new("- ", "an item", "", ""), "the list marker stays outside");
        assert_eq!(toggle("«> ## A heading»\n"), new("> ## ", "A heading", "", ""));
        assert_eq!(toggle("- an «item»\n"), new("", "item", "", ""));
        assert_eq!(toggle("«one line\nand the next»"), new("", "one line\nand the next", "", ""), "one paragraph");
        assert_eq!(toggle("«café ☕»"), new("", "café ☕", "", ""));
        assert_eq!(toggle("«a [b] c»"), new("", "a [b] c", "", ""), "paired brackets are fine");
        assert_eq!(toggle("«a ] b»"), new("", "a \\] b", "", ""), "an unpaired one is escaped");
        assert_eq!(toggle("x|y"), new("", "", "", ""), "nothing selected: both to type");
        assert_eq!(toggle("x«   »y"), new("   ", "", "", ""));
    }

    #[test]
    fn a_selected_address_becomes_the_address() {
        assert_eq!(toggle("«https://example.com/a?b=c»"), new("", "", "https://example.com/a?b=c", ""));
        assert_eq!(toggle("go to « www.example.com»"), new(" ", "", "https://www.example.com", ""));
        assert_eq!(toggle("«me@example.com»"), new("", "", "mailto:me@example.com", ""));
        assert_eq!(toggle("«mailto:me@example.com»"), new("", "", "mailto:me@example.com", ""));
        assert_eq!(toggle("«https://en.wikipedia.org/wiki/Rust_(language)»"), new("", "", "https://en.wikipedia.org/wiki/Rust_(language)", ""));
        assert_eq!(toggle("«https://example.com/a)b»"), new("", "", "<https://example.com/a)b>", ""), "an unpaired parenthesis");
        assert_eq!(toggle("«https://»"), new("", "https://", "", ""), "a scheme alone is words");
        assert_eq!(toggle("«see https://x.org»"), new("", "see https://x.org", "", ""), "words with an address in them");
        assert_eq!(toggle("«@home»"), new("", "@home", "", ""));
    }

    #[test]
    fn inside_a_link_it_comes_off() {
        let unlink = |range: Range<usize>, text: &str| Link::Unlink { range, text: text.into() };
        assert_eq!(toggle("See [the gu|ide](https://x.org) here."), unlink(4..30, "the guide"));
        assert_eq!(toggle("See [the guide](https://x|.org) here."), unlink(4..30, "the guide"), "in the address too");
        assert_eq!(toggle("See «[the guide](https://x.org)» here."), unlink(4..30, "the guide"));
        assert_eq!(toggle("See [«the» guide](https://x.org) here."), unlink(4..30, "the guide"));
        assert_eq!(toggle("[**bold** wo|rds](u)"), unlink(0..19, "**bold** words"), "its words keep their Markdown");
        assert_eq!(toggle("go <https://x.o|rg>"), unlink(3..18, "https://x.org"));
        assert_eq!(toggle("[](https://x|.org)"), unlink(0..17, "https://x.org"), "no words: its address");
        assert_eq!(toggle("[ref li|nk][r]\n\n[r]: https://x.org\n"), unlink(0..13, "ref link"));
        // Just before or after a link, the cursor is not in it.
        assert_eq!(toggle("|[a](b)"), new("", "", "", ""));
        assert_eq!(toggle("[a](b)|"), new("", "", "", ""));
    }

    #[test]
    fn links_stay_within_a_paragraph() {
        let refused = |marked: &str| matches!(toggle(marked), Link::Refused(_));
        assert!(refused("«one\n\ntwo»"));
        assert!(refused("«one\n   \ntwo»"));
        assert!(refused("- «one\n- two»"));
        assert!(refused("> «one\n> # two»"));
        assert!(refused("«See [a](b) and» more"), "around a link");
        assert!(refused("See [a](«b) and» more"), "half in one");
    }

    #[test]
    fn html_links() {
        assert_eq!(new_html("the guide"), new("", "the guide", "", ""));
        assert_eq!(new_html(" https://x.org/?a=\"b\" "), new(" ", "", "https://x.org/?a=&quot;b&quot;", " "));
        assert_eq!(new_html(""), new("", "", "", ""));
        assert_eq!(new_html("- item"), new("", "- item", "", ""), "no Markdown outside HTML");
    }
}
