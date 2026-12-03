//! Web-authoring helpers: a lightweight Markdown/HTML preview renderer plus
//! tag utilities.
//!
//! Full HTML rendering would require an embedded browser engine (WebKitGTK).
//! To stay dependency-free the preview instead renders to Pango markup, which
//! GtkLabel can display: this gives a faithful Markdown preview and a readable
//! (text-content) preview for HTML. All functions here are UI-free and tested.

use regex::Regex;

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

/// Apply inline Markdown (code, bold, italic, links) to already-escaped text,
/// producing Pango markup. Code spans are protected so their contents are not
/// re-formatted.
fn inline(escaped: &str) -> String {
    let code_re = Regex::new(r"`([^`]+)`").unwrap();
    let mut codes = Vec::new();
    let protected = code_re
        .replace_all(escaped, |c: &regex::Captures| {
            codes.push(c[1].to_string());
            format!("\u{0}{}\u{0}", codes.len() - 1)
        })
        .to_string();

    let bold_re = Regex::new(r"\*\*([^*]+)\*\*|__([^_]+)__").unwrap();
    let s = bold_re
        .replace_all(&protected, |c: &regex::Captures| {
            let inner = c.get(1).or_else(|| c.get(2)).map(|m| m.as_str()).unwrap_or("");
            format!("<b>{}</b>", inner)
        })
        .to_string();

    let italic_re = Regex::new(r"\*([^*]+)\*|_([^_]+)_").unwrap();
    let s = italic_re
        .replace_all(&s, |c: &regex::Captures| {
            let inner = c.get(1).or_else(|| c.get(2)).map(|m| m.as_str()).unwrap_or("");
            format!("<i>{}</i>", inner)
        })
        .to_string();

    let link_re = Regex::new(r"\[([^\]]+)\]\(([^)]+)\)").unwrap();
    let mut out = link_re
        .replace_all(&s, |c: &regex::Captures| format!("<u>{}</u>", &c[1]))
        .to_string();

    for (i, code) in codes.iter().enumerate() {
        out = out.replace(&format!("\u{0}{}\u{0}", i), &format!("<tt>{}</tt>", code));
    }
    out
}

/// The patterns a line of Markdown is read with.
struct Blocks {
    heading: Regex,
    hr: Regex,
    ulist: Regex,
    olist: Regex,
    quote: Regex,
}

/// Render Markdown to Pango markup.
pub fn markdown_to_pango(md: &str) -> String {
    let blocks = Blocks {
        heading: Regex::new(r"^(#{1,6})\s+(.*)$").unwrap(),
        hr: Regex::new(r"^\s*(?:-{3,}|\*{3,}|_{3,})\s*$").unwrap(),
        ulist: Regex::new(r"^\s*[-*+]\s+(.*)$").unwrap(),
        olist: Regex::new(r"^\s*(\d+)\.\s+(.*)$").unwrap(),
        quote: Regex::new(r"^\s{0,3}>\s?(.*)$").unwrap(),
    };

    let mut out = String::new();
    let mut in_code = false;
    for line in md.split('\n') {
        let t = line.trim_end_matches('\r');
        if t.trim_start().starts_with("```") {
            in_code = !in_code;
            continue;
        }
        if in_code {
            out.push_str(&format!("<tt>{}</tt>\n", pango_escape(t)));
            continue;
        }
        // Invisible characters before a line's first (copied with it from
        // an email, say) do not stop it being a quote, a list item...
        let (t, _) = crate::editor::transforms::trim_invisible_line_starts(t, true);
        if t.trim().is_empty() {
            out.push('\n');
            continue;
        }
        out.push_str(&block_line(&t, &blocks));
        out.push('\n');
    }
    out
}

/// One line of Markdown (outside code) as Pango markup, without its line
/// break. A quoted line is its quoted text rendered the same way (a list
/// item, a heading, a quote in the quote...) behind the quote's bar.
fn block_line(t: &str, blocks: &Blocks) -> String {
    if let Some(c) = blocks.quote.captures(t) {
        let inner = block_line(&c[1], blocks);
        let gap = if inner.starts_with(' ') { "" } else { " " };
        return format!("<i>\u{2502}{}{}</i>", gap, inner);
    }
    if let Some(c) = blocks.heading.captures(t) {
        let size = match c[1].len() {
            1 => "xx-large",
            2 => "x-large",
            3 => "large",
            4 => "medium",
            _ => "small",
        };
        return format!("<span size=\"{}\" weight=\"bold\">{}</span>", size, inline(&pango_escape(&c[2])));
    }
    if blocks.hr.is_match(t) {
        return "\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}".to_string();
    }
    if let Some(c) = blocks.ulist.captures(t) {
        return format!("  \u{2022} {}", inline(&pango_escape(&c[1])));
    }
    if let Some(c) = blocks.olist.captures(t) {
        return format!("  {}. {}", &c[1], inline(&pango_escape(&c[2])));
    }
    inline(&pango_escape(t))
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
        let out = markdown_to_pango("# Title\n\nsome **bold** and *italic* and `code`\n");
        assert!(out.contains("size=\"xx-large\""));
        assert!(out.contains("<b>bold</b>"));
        assert!(out.contains("<i>italic</i>"));
        assert!(out.contains("<tt>code</tt>"));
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
        let out = markdown_to_pango("> Measures:\n> - Inventory dependencies.\n> - Prioritize firmware.\n> 1. First\n>\n> > Nested\n");
        assert!(out.contains("<i>\u{2502} Measures:</i>"), "{out}");
        assert!(out.contains("<i>\u{2502}  \u{2022} Inventory dependencies.</i>"), "{out}");
        assert!(out.contains("<i>\u{2502}  \u{2022} Prioritize firmware.</i>"), "{out}");
        assert!(out.contains("<i>\u{2502}  1. First</i>"), "{out}");
        assert!(out.contains("<i>\u{2502} <i>\u{2502} Nested</i></i>"), "{out}");
        assert!(!out.contains("- Inventory"), "the dash is a bullet: {out}");
    }

    #[test]
    fn invisible_characters_do_not_hide_markdown() {
        let out = markdown_to_pango("\u{200c}> Hi,\n\u{200b}- item\n");
        assert!(out.contains("<i>\u{2502} Hi,</i>"), "{out}");
        assert!(out.contains("\u{2022} item"), "{out}");
    }

    #[test]
    fn markdown_lists_and_code_fence() {
        let out = markdown_to_pango("- one\n- two\n\n```\n**not bold**\n```\n");
        assert!(out.contains("\u{2022} one"));
        // Inside a fence, markdown is not applied.
        assert!(out.contains("<tt>**not bold**</tt>"));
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
        let md = "# H1\n## H2\n\n**bold** _italic_ `code` [link](url)\n\n- a\n- b\n\n1. one\n\n> quote\n> - item with **bold**\n> > nested\n> ## Heading\n\n```\nx & y < z\n```\n\n---\n";
        let rendered = markdown_to_pango(md);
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
        assert!(pango::parse_markup(&markdown_to_pango(nasty), '\u{0}').is_ok());
    }
}
