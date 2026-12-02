//! Words and characters, as the status bar counts them.
//!
//! A word is a run of text between spaces (or dashes: "insurer—is" is two
//! words, "long-time" one) with a letter or digit in it, so a dash or a
//! bullet on its own is not one. Characters are all but line breaks, as
//! word processors count them.

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Counts {
    pub words: usize,
    pub characters: usize,
    /// Characters other than spaces (and tabs).
    pub without_spaces: usize,
    pub lines: usize,
}

/// What separates words besides space: em and en dashes.
fn separates(c: char) -> bool {
    c.is_whitespace() || c == '\u{2014}' || c == '\u{2013}'
}

pub fn count(text: &str) -> Counts {
    let mut counts = Counts::default();
    let mut word_has_letters = false;
    for c in text.chars() {
        if c != '\n' && c != '\r' {
            counts.characters += 1;
            if !c.is_whitespace() {
                counts.without_spaces += 1;
            }
        }
        if separates(c) {
            if word_has_letters {
                counts.words += 1;
            }
            word_has_letters = false;
        } else if c.is_alphanumeric() {
            word_has_letters = true;
        }
    }
    if word_has_letters {
        counts.words += 1;
    }
    counts.lines = if text.is_empty() { 0 } else { text.lines().count() };
    counts
}

/// `n` with its thousands grouped: 1,234,567.
pub fn grouped(n: usize) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (i, d) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(d);
    }
    out
}

/// "1 word" or "2 words".
fn noun(n: usize, one: &str, many: &str) -> String {
    format!("{} {}", grouped(n), if n == 1 { one } else { many })
}

/// What the status bar says: the document's words and characters, or, with
/// text selected, the selection's of the document's.
pub fn summary(document: &Counts, selection: Option<&Counts>) -> String {
    match selection {
        None => format!(
            "{}, {}",
            noun(document.words, "word", "words"),
            noun(document.characters, "character", "characters")
        ),
        Some(selected) => format!(
            "{} of {} words, {} of {} characters",
            grouped(selected.words),
            grouped(document.words),
            grouped(selected.characters),
            grouped(document.characters)
        ),
    }
}

/// The fuller account, for its tooltip.
pub fn details(document: &Counts, selection: Option<&Counts>) -> String {
    let mut text = format!(
        "Words: {}\nCharacters: {} ({} without spaces)\nLines: {}",
        grouped(document.words),
        grouped(document.characters),
        grouped(document.without_spaces),
        grouped(document.lines)
    );
    if let Some(selected) = selection {
        text.push_str(&format!(
            "\n\nSelected: {}, {} ({} without spaces), {}",
            noun(selected.words, "word", "words"),
            noun(selected.characters, "character", "characters"),
            grouped(selected.without_spaces),
            noun(selected.lines, "line", "lines")
        ));
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn words_are_counted_as_a_writer_would() {
        assert_eq!(count("").words, 0);
        assert_eq!(count("one").words, 1);
        assert_eq!(count("  one two\tthree\nfour  ").words, 4);
        assert_eq!(count("the world's largest insurer\u{2014}is warning").words, 6, "an em dash parts words");
        assert_eq!(count("a long-time executive").words, 3, "a hyphen does not");
        assert_eq!(count("1.5\u{b0}C, 2\u{b0}C, 3\u{b0}C").words, 3);
        assert_eq!(count("# Heading\n\n- item \u{2014} more\n> quote").words, 4, "marks alone are no words");
        assert_eq!(count("caf\u{e9} na\u{ef}ve G\u{fc}nther").words, 3);
    }

    #[test]
    fn characters_leave_out_line_breaks() {
        let counts = count("ab c\r\nd\n");
        assert_eq!(counts.characters, 5);
        assert_eq!(counts.without_spaces, 4);
        assert_eq!(counts.lines, 2);
        assert_eq!(count("Günther").characters, 7, "letters, not bytes");
    }

    #[test]
    fn the_summary_reads_plainly() {
        assert_eq!(grouped(0), "0");
        assert_eq!(grouped(999), "999");
        assert_eq!(grouped(1234), "1,234");
        assert_eq!(grouped(1234567), "1,234,567");
        let document = count("one two three four");
        assert_eq!(summary(&document, None), "4 words, 18 characters");
        assert_eq!(summary(&count("one"), None), "1 word, 3 characters");
        assert_eq!(summary(&document, Some(&count("two three"))), "2 of 4 words, 9 of 18 characters");
        assert!(details(&document, None).contains("(15 without spaces)"));
    }
}
