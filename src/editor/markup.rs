//! Web-authoring helpers: the Markdown/HTML preview's renderer plus tag
//! utilities. Markdown is read by pulldown-cmark, as CommonMark.
//!
//! Full HTML rendering would require an embedded browser engine (WebKitGTK).
//! To stay dependency-free the preview instead renders to Pango markup, which
//! GtkLabel can display: this gives a faithful Markdown preview and a readable
//! (text-content) preview for HTML. All functions here are UI-free and tested.

use regex::Regex;

/// How many nested quotes and lists the preview draws (see `Pango::prefix`).
const MOST_NESTING_SHOWN: usize = 8;

/// Escape the three characters that are significant in Pango markup.
pub fn pango_escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

/// Choose a preview renderer based on the document language.
pub fn render_preview(text: &str, language: &str) -> String {
    let lang = language.to_lowercase();
    if lang.contains("markdown") {
        markdown_to_pango(text)
    } else if lang.contains("html") || lang.contains("xml") {
        html_to_pango(text)
    } else {
        pango_escape(text)
    }
}

/// The Markdown indiEdit reads: CommonMark, with GitHub's tables,
/// strikethrough and task lists, and footnotes.
pub fn markdown_options() -> pulldown_cmark::Options {
    use pulldown_cmark::Options;
    Options::ENABLE_TABLES | Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TASKLISTS | Options::ENABLE_FOOTNOTES
}

/// `md` as it is read: invisible characters before a line's first (copied
/// with it from an email, say) do not stop it being a quote, a list item...
pub fn prepared_markdown(md: &str) -> String {
    crate::editor::transforms::trim_invisible_line_starts(md, true).0
}

/// What a line of the preview starts inside of.
enum Container {
    /// A quote: its bar.
    Quote,
    /// A list item: as wide as its marker, under which its other lines go.
    Item { width: usize },
}

/// Markdown's parse, written out as Pango markup a label shows.
#[derive(Default)]
struct Pango {
    out: String,
    containers: Vec<Container>,
    /// The lists open: each one's next number (None for bullets).
    lists: Vec<Option<u64>>,
    /// A list item's marker, for its first line: (its container, the marker).
    marker: Option<(usize, String)>,
    line_start: bool,
    /// A block has ended: a blank line goes before the next.
    blank_due: bool,
    in_code: bool,
    table_head: bool,
    first_cell: bool,
}

impl Pango {
    fn new() -> Self {
        Pango { line_start: true, ..Default::default() }
    }

    /// The start of a line inside the containers open (the marker of a list
    /// item's first line, if `take_marker`).
    fn prefix(&mut self, take_marker: bool) -> String {
        let mut prefix = String::new();
        // Only the outermost few are drawn: a line's prefix repeats on every
        // line, so thousands of nested quotes would make the preview grow
        // with the square of the file (a 5 KB file made 4 MB of markup).
        for (i, container) in self.containers.iter().enumerate().take(MOST_NESTING_SHOWN) {
            match container {
                Container::Quote => prefix.push_str("\u{2502} "),
                Container::Item { width } => match &self.marker {
                    Some((at, marker)) if *at == i && take_marker => prefix.push_str(marker),
                    _ => prefix.push_str(&" ".repeat(*width)),
                },
            }
        }
        if take_marker && self.marker.as_ref().is_some_and(|(at, _)| *at < self.containers.len()) {
            self.marker = None;
        }
        prefix
    }

    /// Write `markup`, after the line's start if it begins one.
    fn write(&mut self, markup: &str) {
        if self.line_start {
            let prefix = self.prefix(true);
            self.out.push_str(&prefix);
            self.line_start = false;
        }
        self.out.push_str(markup);
    }

    fn text(&mut self, text: &str) {
        for (i, line) in text.split('\n').enumerate() {
            if i > 0 {
                self.newline();
            }
            if line.is_empty() {
                continue;
            }
            let escaped = pango_escape(line);
            self.write(&if self.in_code { format!("<tt>{escaped}</tt>") } else { escaped });
        }
    }

    fn newline(&mut self) {
        if self.line_start && self.marker.is_some() {
            // An item with nothing on its first line: its marker, still.
            let prefix = self.prefix(true);
            self.out.push_str(prefix.trim_end());
        }
        self.out.push('\n');
        self.line_start = true;
    }

    fn end_line(&mut self) {
        if !self.line_start {
            self.newline();
        }
    }

    /// A block starts: a blank line after the one before.
    fn block(&mut self) {
        self.end_line();
        if self.blank_due && !self.out.is_empty() {
            let prefix = self.prefix(false);
            self.out.push_str(prefix.trim_end());
            self.out.push('\n');
        }
        self.blank_due = false;
    }

    fn event(&mut self, event: pulldown_cmark::Event) {
        use pulldown_cmark::{Event, HeadingLevel, Tag, TagEnd};
        match event {
            Event::Start(tag) => match tag {
                Tag::Paragraph => self.block(),
                Tag::Heading { level, .. } => {
                    self.block();
                    let size = match level {
                        HeadingLevel::H1 => "xx-large",
                        HeadingLevel::H2 => "x-large",
                        HeadingLevel::H3 => "large",
                        HeadingLevel::H4 => "medium",
                        _ => "small",
                    };
                    self.write(&format!("<span size=\"{size}\" weight=\"bold\">"));
                }
                Tag::BlockQuote(_) => {
                    self.block();
                    self.containers.push(Container::Quote);
                    self.out.push_str("<i>");
                }
                Tag::CodeBlock(_) => {
                    self.block();
                    self.in_code = true;
                }
                Tag::List(first) => {
                    self.block();
                    self.lists.push(first);
                }
                Tag::Item => {
                    self.end_line();
                    let marker = match self.lists.last_mut() {
                        Some(Some(n)) => {
                            *n += 1;
                            format!("  {}. ", *n - 1)
                        }
                        _ => "  \u{2022} ".to_string(),
                    };
                    let width = marker.chars().count();
                    self.containers.push(Container::Item { width });
                    self.marker = Some((self.containers.len() - 1, marker));
                    // A tight item's text follows at once, a loose one's
                    // in a paragraph: no blank line before its first.
                    self.blank_due = false;
                }
                Tag::Table(_) => self.block(),
                Tag::TableHead => {
                    self.end_line();
                    self.table_head = true;
                    self.first_cell = true;
                }
                Tag::TableRow => {
                    self.end_line();
                    self.first_cell = true;
                }
                Tag::TableCell => {
                    if !self.first_cell {
                        self.write(" \u{2502} ");
                    }
                    self.first_cell = false;
                    if self.table_head {
                        self.write("<b>");
                    }
                }
                Tag::Emphasis => self.write("<i>"),
                Tag::Strong => self.write("<b>"),
                Tag::Strikethrough => self.write("<s>"),
                Tag::Link { dest_url, .. } => {
                    // The title shows, on hovering, where the link really
                    // leads, whatever its text says.
                    let target = pango_escape(&dest_url).replace('"', "&quot;");
                    self.write(&format!("<a href=\"{target}\" title=\"{target}\">"))
                }
                Tag::Image { .. } => self.write("<i>["),
                Tag::FootnoteDefinition(name) => {
                    self.block();
                    self.write(&format!("<small>[{}]: ", pango_escape(&name)));
                }
                _ => {}
            },
            Event::End(tag) => match tag {
                TagEnd::Paragraph => {
                    self.end_line();
                    self.blank_due = true;
                }
                TagEnd::Heading(_) => {
                    self.write("</span>");
                    self.end_line();
                    self.blank_due = true;
                }
                TagEnd::BlockQuote(_) => {
                    self.end_line();
                    self.out.push_str("</i>");
                    self.containers.pop();
                    self.blank_due = true;
                }
                TagEnd::CodeBlock => {
                    self.in_code = false;
                    self.end_line();
                    self.blank_due = true;
                }
                TagEnd::List(_) => {
                    self.end_line();
                    self.lists.pop();
                    self.blank_due = true;
                }
                TagEnd::Item => {
                    self.end_line();
                    self.containers.pop();
                    self.marker = None;
                }
                TagEnd::TableHead => {
                    self.table_head = false;
                    self.end_line();
                }
                TagEnd::TableRow => self.end_line(),
                TagEnd::TableCell => {
                    if self.table_head {
                        self.write("</b>");
                    }
                }
                TagEnd::Table => {
                    self.end_line();
                    self.blank_due = true;
                }
                TagEnd::Emphasis => self.write("</i>"),
                TagEnd::Strong => self.write("</b>"),
                TagEnd::Strikethrough => self.write("</s>"),
                TagEnd::Link => self.write("</a>"),
                TagEnd::Image => self.write("]</i>"),
                TagEnd::FootnoteDefinition => {
                    self.write("</small>");
                    self.end_line();
                    self.blank_due = true;
                }
                _ => {}
            },
            Event::Text(text) => self.text(&text),
            Event::Code(code) => self.write(&format!("<tt>{}</tt>", pango_escape(&code))),
            // HTML in Markdown is shown as it is written, never applied.
            Event::Html(html) | Event::InlineHtml(html) => self.text(&html),
            Event::SoftBreak => self.write(" "),
            Event::HardBreak => self.newline(),
            Event::Rule => {
                self.block();
                self.write("\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}");
                self.end_line();
                self.blank_due = true;
            }
            Event::TaskListMarker(done) => self.write(if done { "\u{2611} " } else { "\u{2610} " }),
            Event::FootnoteReference(name) => self.write(&format!("<sup>[{}]</sup>", pango_escape(&name))),
            _ => {}
        }
    }
}

/// Markdown as HTML, read as the preview reads it (see [`markdown_options`]),
/// for pasting into what takes rich text. HTML written in the Markdown comes
/// out as text, as the preview shows it, so what's pasted is what was seen
/// (and a file from elsewhere can't slip a script, a hidden block or a
/// tracking image into an email); links and images keep only web, mail and
/// relative addresses.
pub fn markdown_to_html(md: &str) -> String {
    use pulldown_cmark::{Event, Tag};
    let md = prepared_markdown(md);
    let events = pulldown_cmark::Parser::new_ext(&md, markdown_options()).map(|event| match event {
        Event::Html(html) | Event::InlineHtml(html) => Event::Text(html),
        Event::Start(Tag::Link { link_type, dest_url, title, id }) if !safe_address(&dest_url) => {
            Event::Start(Tag::Link { link_type, dest_url: "".into(), title, id })
        }
        Event::Start(Tag::Image { link_type, dest_url, title, id }) if !safe_address(&dest_url) => {
            Event::Start(Tag::Image { link_type, dest_url: "".into(), title, id })
        }
        other => other,
    });
    let mut html = String::new();
    pulldown_cmark::html::push_html(&mut html, events);
    html
}

/// Whether `address` is a web or mail address, or one relative to the
/// document (no scheme), rather than `javascript:`, `data:`, `file:` and
/// the like.
fn safe_address(address: &str) -> bool {
    match scheme_of(address) {
        None => true,
        Some(scheme) => ["http", "https", "mailto"].contains(&scheme.to_ascii_lowercase().as_str()),
    }
}

/// The scheme `address` starts with ("https" in "https://x"), if any.
fn scheme_of(address: &str) -> Option<&str> {
    let (scheme, _) = address.trim_start().split_once(':')?;
    let mut chars = scheme.chars();
    let starts = chars.next().is_some_and(|c| c.is_ascii_alphabetic());
    (starts && chars.all(|c| c.is_ascii_alphanumeric() || "+-.".contains(c))).then_some(scheme)
}

/// Where a link clicked in the preview leads.
#[derive(Debug, PartialEq, Eq)]
pub enum LinkTarget {
    /// A web page or mail address, for the browser or mail program.
    Web(String),
    /// A file, to open in indiEdit as text (never to run).
    File(std::path::PathBuf),
    /// A place in the document itself.
    Anchor,
    /// Not opened, and why ("javascript:").
    Refused(String),
}

/// What clicking `href` in the preview of the document at `document` does.
/// Only web and mail addresses leave indiEdit: a link in a file from
/// elsewhere could otherwise open anything a scheme handler is registered
/// for, or a downloaded program in whatever runs its type, with link text
/// saying something else.
pub fn link_target(href: &str, document: Option<&std::path::Path>) -> LinkTarget {
    let href = href.trim();
    if href.chars().any(|c| c.is_control()) {
        return LinkTarget::Refused("an address with control characters".into());
    }
    if href.starts_with('#') {
        return LinkTarget::Anchor;
    }
    match scheme_of(href).map(str::to_ascii_lowercase) {
        Some(scheme) if ["http", "https", "mailto"].contains(&scheme.as_str()) => {
            if href.chars().any(char::is_whitespace) {
                LinkTarget::Refused("an address with spaces".into())
            } else {
                LinkTarget::Web(href.to_string())
            }
        }
        Some(scheme) if scheme == "file" => match gtk4::glib::filename_from_uri(href) {
            Ok((path, _)) => LinkTarget::File(path),
            Err(_) => LinkTarget::Refused(href.to_string()),
        },
        Some(scheme) => LinkTarget::Refused(format!("{scheme}:")),
        None => {
            let path = href.split(['#', '?']).next().unwrap_or("");
            let decoded = gtk4::glib::Uri::unescape_string(path, None::<&str>).map(|s| s.to_string()).unwrap_or_else(|| path.to_string());
            if decoded.is_empty() {
                return LinkTarget::Anchor;
            }
            let decoded = std::path::PathBuf::from(decoded);
            if decoded.is_absolute() {
                return LinkTarget::File(decoded);
            }
            match document.and_then(|d| d.parent()) {
                Some(folder) => LinkTarget::File(folder.join(decoded)),
                None => LinkTarget::Refused("a file named relative to a document not yet saved".into()),
            }
        }
    }
}

/// Plain text as HTML: its paragraphs (between blank lines) as paragraphs,
/// its other line breaks kept.
pub fn plain_to_html(text: &str) -> String {
    let escape = |s: &str| pango_escape(s).replace('"', "&quot;");
    text.replace("\r\n", "\n")
        .split("\n\n")
        .map(|p| p.trim_matches('\n'))
        .filter(|p| !p.trim().is_empty())
        .map(|p| format!("<p>{}</p>\n", escape(p).replace('\n', "<br>\n")))
        .collect()
}

/// Render Markdown to Pango markup (for a label, which also takes the links
/// as `<a href>`): read as CommonMark (see [`markdown_options`]).
pub fn markdown_to_pango(md: &str) -> String {
    let md = prepared_markdown(md);
    let mut pango = Pango::new();
    for event in pulldown_cmark::Parser::new_ext(&md, markdown_options()) {
        pango.event(event);
    }
    pango.out.trim_end().to_string()
}

/// Decode a handful of common HTML entities to their characters.
fn decode_entities(s: &str) -> String {
    s.replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&apos;", "'")
        .replace("&nbsp;", " ")
        .replace("&copy;", "\u{00A9}")
        .replace("&reg;", "\u{00AE}")
        .replace("&trade;", "\u{2122}")
        .replace("&mdash;", "\u{2014}")
        .replace("&ndash;", "\u{2013}")
        .replace("&hellip;", "\u{2026}")
}

/// Render HTML to a readable text-content preview (Pango-escaped, so always
/// valid markup). Block/break tags become line breaks; other tags are stripped.
pub fn html_to_pango(html: &str) -> String {
    let breaks = Regex::new(r"(?i)<\s*(br|/p|/div|/h[1-6]|/li|/tr|/blockquote)\s*/?>").unwrap();
    let with_breaks = breaks.replace_all(html, "\n");
    let tags = Regex::new(r"(?s)<[^>]+>").unwrap();
    let no_tags = tags.replace_all(&with_breaks, "");
    let decoded = decode_entities(&no_tags);

    // Collapse runs of 3+ newlines to 2.
    let mut collapsed = String::with_capacity(decoded.len());
    let mut newlines = 0;
    for ch in decoded.chars() {
        if ch == '\n' {
            newlines += 1;
            if newlines <= 2 {
                collapsed.push(ch);
            }
        } else {
            newlines = 0;
            collapsed.push(ch);
        }
    }
    pango_escape(collapsed.trim())
}

/// Find the name of the last still-open HTML tag before the cursor, for a
/// "Close Current Tag" command. Returns `None` when everything is balanced.
pub fn find_unclosed_tag(text: &str) -> Option<String> {
    let re = Regex::new(r"<\s*(/?)\s*([a-zA-Z][a-zA-Z0-9]*)([^>]*)>").unwrap();
    let void = [
        "br", "hr", "img", "input", "meta", "link", "area", "base", "col", "embed", "source",
        "track", "wbr",
    ];
    let mut stack: Vec<String> = Vec::new();
    for cap in re.captures_iter(text) {
        let closing = &cap[1] == "/";
        let name = cap[2].to_lowercase();
        let self_closing = cap[3].trim_end().ends_with('/');
        if void.contains(&name.as_str()) || self_closing {
            continue;
        }
        if closing {
            if let Some(pos) = stack.iter().rposition(|t| t == &name) {
                stack.truncate(pos);
            }
        } else {
            stack.push(name);
        }
    }
    stack.pop()
}

/// Common HTML entities for the entities palette, as `(description, entity)`.
pub fn common_entities() -> &'static [(&'static str, &'static str)] {
    &[
        ("Ampersand &", "&amp;"),
        ("Less-than <", "&lt;"),
        ("Greater-than >", "&gt;"),
        ("Double quote \"", "&quot;"),
        ("Non-breaking space", "&nbsp;"),
        ("Copyright \u{00A9}", "&copy;"),
        ("Registered \u{00AE}", "&reg;"),
        ("Trademark \u{2122}", "&trade;"),
        ("Em dash \u{2014}", "&mdash;"),
        ("En dash \u{2013}", "&ndash;"),
        ("Ellipsis \u{2026}", "&hellip;"),
        ("Bullet \u{2022}", "&bull;"),
        ("Left double quote \u{201C}", "&ldquo;"),
        ("Right double quote \u{201D}", "&rdquo;"),
        ("Left single quote \u{2018}", "&lsquo;"),
        ("Right single quote \u{2019}", "&rsquo;"),
        ("Euro \u{20AC}", "&euro;"),
        ("Pound \u{00A3}", "&pound;"),
        ("Cent \u{00A2}", "&cent;"),
        ("Degree \u{00B0}", "&deg;"),
        ("Plus-minus \u{00B1}", "&plusmn;"),
        ("Multiply \u{00D7}", "&times;"),
        ("Divide \u{00F7}", "&divide;"),
        ("Arrow right \u{2192}", "&rarr;"),
        ("Arrow left \u{2190}", "&larr;"),
        ("Heart \u{2665}", "&hearts;"),
        ("Check \u{2713}", "&check;"),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn escape_specials() {
        assert_eq!(pango_escape("a<b>&c"), "a&lt;b&gt;&amp;c");
    }

    #[test]
    fn markdown_headings_and_inline() {
        let out = markdown_to_pango("# Title\n\nsome **bold** and *italic* and `code` and ~~gone~~\n");
        assert!(out.contains("size=\"xx-large\""));
        assert!(out.contains("<b>bold</b>"));
        assert!(out.contains("<i>italic</i>"));
        assert!(out.contains("<tt>code</tt>"));
        assert!(out.contains("<s>gone</s>"));
        // Emphasis across a paragraph's lines, which run on as one.
        assert_eq!(markdown_to_pango("**bold\nacross** lines\nof one paragraph"), "<b>bold across</b> lines of one paragraph");
    }

    #[test]
    fn markdown_escapes_html() {
        // Raw HTML in Markdown must be shown as text, never injected as markup.
        let out = markdown_to_pango("a <script> tag\n");
        assert!(out.contains("&lt;script&gt;"));
        assert!(!out.contains("<script>"));
    }

    #[test]
    fn markdown_lists_in_quotes() {
        let out = markdown_to_pango("> Measures:\n> - Inventory dependencies.\n> - Prioritize firmware.\n>\n> 1. First\n>\n> > Nested\n");
        assert!(out.starts_with("<i>\u{2502} Measures:\n"), "{out}");
        assert!(out.contains("\n\u{2502}   \u{2022} Inventory dependencies.\n\u{2502}   \u{2022} Prioritize firmware.\n"), "{out}");
        assert!(out.contains("\n\u{2502}   1. First\n"), "{out}");
        assert!(out.contains("<i>\u{2502} \u{2502} Nested\n</i></i>"), "{out}");
        assert!(!out.contains("- Inventory"), "the dash is a bullet: {out}");
    }

    #[test]
    fn invisible_characters_do_not_hide_markdown() {
        let out = markdown_to_pango("\u{200c}> Hi,\n\n\u{200b}- item\n");
        assert!(out.contains("<i>\u{2502} Hi,\n</i>"), "{out}");
        assert!(out.contains("\u{2022} item"), "{out}");
    }

    #[test]
    fn markdown_lists_and_code_fence() {
        let out = markdown_to_pango("- one\n- two\n  - nested\n\n3. three\n4. four\n\n```\n**not bold**\n```\n");
        assert!(out.starts_with("  \u{2022} one\n  \u{2022} two\n      \u{2022} nested\n"), "{out}");
        assert!(out.contains("\n  3. three\n  4. four\n"), "numbered from its first: {out}");
        // Inside a fence, markdown is not applied.
        assert!(out.contains("<tt>**not bold**</tt>"));
    }

    #[test]
    fn markdown_as_html() {
        let html = markdown_to_html("# Title\n\nSome **bold** and a [link](https://example.com).\n\n\u{200c}> A quote\n\n- one\n- two\n");
        assert_eq!(
            html,
            "<h1>Title</h1>\n<p>Some <strong>bold</strong> and a <a href=\"https://example.com\">link</a>.</p>\n\
             <blockquote>\n<p>A quote</p>\n</blockquote>\n<ul>\n<li>one</li>\n<li>two</li>\n</ul>\n"
        );
        assert_eq!(plain_to_html("One <two>\nline.\n\nNext."), "<p>One &lt;two&gt;<br>\nline.</p>\n<p>Next.</p>\n");
    }

    #[test]
    fn markdown_links_tables_and_tasks() {
        let out = markdown_to_pango("A [link](https://example.com/?a=1&b=\"2\") here.\n\n| Name | Price |\n|---|---|\n| Plan | $89.99 |\n\n- [x] done\n- [ ] to do\n");
        assert!(out.contains("<a href=\"https://example.com/?a=1&amp;b=&quot;2&quot;\" title=\"https://example.com/?a=1&amp;b=&quot;2&quot;\">link</a>"), "{out}");
        assert!(out.contains("<b>Name</b> \u{2502} <b>Price</b>\nPlan \u{2502} $89.99"), "{out}");
        assert!(out.contains("\u{2611} done") && out.contains("\u{2610} to do"), "{out}");
    }

    #[test]
    fn copied_html_is_what_the_preview_shows() {
        let md = "Hi <img src=\"https://tracker.example/p.gif\"> there.\n\n<script>alert(1)</script>\n\n<div hidden>secret</div>\n\n\
                  [bad](javascript:alert(1)) [data](data:text/html,x) [ok](https://example.com) [mail](mailto:a@b.c) [rel](notes.md)\n\n\
                  ![pic](https://example.com/a.png) ![js](javascript:x)\n";
        let html = markdown_to_html(md);
        for banned in ["<img src=\"https://tracker", "<script", "<div hidden", "javascript:", "data:text"] {
            assert!(!html.contains(banned), "{banned} came through:\n{html}");
        }
        assert!(html.contains("&lt;script&gt;alert(1)&lt;/script&gt;"), "raw HTML is shown as text:\n{html}");
        for kept in ["href=\"https://example.com\"", "href=\"mailto:a@b.c\"", "href=\"notes.md\"", "src=\"https://example.com/a.png\""] {
            assert!(html.contains(kept), "{kept} was lost:\n{html}");
        }
    }

    #[test]
    fn what_preview_links_open() {
        use std::path::{Path, PathBuf};
        let doc = Some(Path::new("/home/u/notes/readme.md"));
        assert_eq!(link_target("https://example.com/a?b=1", doc), LinkTarget::Web("https://example.com/a?b=1".into()));
        assert_eq!(link_target("HTTP://example.com", doc), LinkTarget::Web("HTTP://example.com".into()));
        assert_eq!(link_target("mailto:a@b.c", doc), LinkTarget::Web("mailto:a@b.c".into()));
        assert_eq!(link_target("#install", doc), LinkTarget::Anchor);
        assert_eq!(link_target("other.md", doc), LinkTarget::File(PathBuf::from("/home/u/notes/other.md")));
        assert_eq!(link_target("../docs/my%20guide.md#part", doc), LinkTarget::File(PathBuf::from("/home/u/notes/../docs/my guide.md")));
        assert_eq!(link_target("file:///proc/self/cwd/evil.jar", doc), LinkTarget::File(PathBuf::from("/proc/self/cwd/evil.jar")));
        assert_eq!(link_target("other.md", None), LinkTarget::Refused("a file named relative to a document not yet saved".into()));
        // Everything else stays shut.
        for (href, why) in [
            ("ms-word:ofe|u|https://attacker/x.docx", "ms-word:"),
            ("javascript:alert(1)", "javascript:"),
            ("smb://host/share", "smb:"),
            ("vnd.libreoffice.command:x", "vnd.libreoffice.command:"),
            ("evilscheme:payload", "evilscheme:"),
        ] {
            assert_eq!(link_target(href, doc), LinkTarget::Refused(why.into()), "{href}");
        }
        assert!(matches!(link_target("https://a.example/ b", doc), LinkTarget::Refused(_)));
        assert!(matches!(link_target("https://a.example/\u{0}b", doc), LinkTarget::Refused(_)));
    }

    #[test]
    fn deep_nesting_stays_small() {
        // Thousands of nested quotes and hard breaks: the markup grew with
        // the square of the file, and laying it out froze the preview.
        let md = "> ".repeat(3000) + "x\\\n" + &"y\\\n".repeat(3000);
        let start = std::time::Instant::now();
        let out = markdown_to_pango(&md);
        assert!(out.len() < 1_000_000, "{} bytes of markup", out.len());
        assert!(start.elapsed() < std::time::Duration::from_secs(5));
        let lists = "- a\n".to_string() + &(1..2000).map(|i| format!("{}- b\\\n", "  ".repeat(i))).collect::<String>();
        assert!(markdown_to_pango(&lists).len() < 1_000_000);
    }

    #[test]
    fn links_show_where_they_lead() {
        let out = markdown_to_pango("[https://example.com/docs](file:///tmp/evil.jar)");
        assert!(out.contains("<a href=\"file:///tmp/evil.jar\" title=\"file:///tmp/evil.jar\">"), "{out}");
    }

    #[test]
    fn html_preview_strips_tags() {
        let out = html_to_pango("<h1>Hi</h1><p>a &amp; b</p>");
        assert!(out.contains("Hi"));
        assert!(out.contains("a &amp; b")); // '&' decoded then re-escaped for Pango
        assert!(!out.contains("<h1>"));
    }

    #[test]
    fn unclosed_tag_detection() {
        assert_eq!(find_unclosed_tag("<div><p>hello"), Some("p".to_string()));
        assert_eq!(find_unclosed_tag("<div><p>hi</p>"), Some("div".to_string()));
        assert_eq!(find_unclosed_tag("<div></div>"), None);
        assert_eq!(find_unclosed_tag("<br><div>"), Some("div".to_string()));
    }

    #[test]
    fn generated_markup_parses_as_valid_pango() {
        let md = "# H1\n## H2\n\n**bold** _italic_ `code` [link](url)\n\n- a\n- b\n  - [x] c\n\n1. one\n\n> quote\n> - item with **bold**\n> > nested\n> ## Heading\n\n```\nx & y < z\n```\n\n---\n\n| a | b |\n|---|---|\n| *c* | d |\n\n![alt](img.png) and a note[^1]\n\n[^1]: The note.\n";
        // (Links are a label's own, not Pango's: left out to check the rest.)
        let unlinked = |m: &str| Regex::new(r#"<a href="[^"]*" title="[^"]*">|</a>"#).unwrap().replace_all(m, "").to_string();
        let rendered = unlinked(&markdown_to_pango(md));
        assert!(
            pango::parse_markup(&rendered, '\u{0}').is_ok(),
            "markdown produced invalid pango markup:\n{}",
            rendered
        );

        let html = "<h1>Title</h1><p>a &amp; b <b>bold</b> <i>x<0></i></p>";
        let rendered = html_to_pango(html);
        assert!(
            pango::parse_markup(&rendered, '\u{0}').is_ok(),
            "html produced invalid pango markup:\n{}",
            rendered
        );

        // Pathological input must still yield valid (escaped) markup.
        let nasty = "<b>unclosed **bold _italic `code and & < >";
        assert!(pango::parse_markup(&unlinked(&markdown_to_pango(nasty)), '\u{0}').is_ok());
    }
}
