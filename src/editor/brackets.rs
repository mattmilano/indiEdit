//! Brackets and quotes that close themselves as they are typed: which ones
//! (Preferences ▸ Editor), and when. A quote typed just after a letter is an
//! apostrophe ("don't"), and one that ends a string closes nothing. In plain
//! text and prose (Markdown, LaTeX...) quotes are left alone unless asked
//! for, as they are mostly apostrophes there. Typed with text selected, an
//! opening one puts the pair around it instead.

use crate::config::Settings;

/// Each opening bracket or quote, and its closing one.
pub const PAIRS: [(char, char); 6] = [('(', ')'), ('[', ']'), ('{', '}'), ('"', '"'), ('\'', '\''), ('`', '`')];

/// The opening ones that close themselves by default: all of them.
pub const DEFAULT_OPENERS: &str = "([{\"'`";

/// GtkSourceView's languages for prose rather than code.
const PROSE: &[&str] = &["markdown", "rst", "asciidoc", "latex", "texinfo", "t2t", "mediawiki"];

/// What follows the cursor where a pair may go: nothing, or space, or the
/// end of something.
const ROOM_FOR_PAIR: &str = ")]}>,;:.";

fn is_quote(c: char) -> bool {
    matches!(c, '"' | '\'' | '`')
}

/// Whether `language` (a GtkSourceView id, `None` for plain text) is prose.
pub fn is_prose(language: Option<&str>) -> bool {
    language.is_none_or(|id| PROSE.contains(&id))
}

/// Which brackets and quotes close themselves.
#[derive(Debug, Clone, PartialEq)]
pub struct Closing {
    pub enabled: bool,
    /// The opening ones that do, such as "([{".
    pub openers: String,
    /// Quotes close themselves in plain text and prose too.
    pub quotes_in_prose: bool,
    /// Typed with text selected, an opening one puts the pair around it.
    pub surround: bool,
}

impl Default for Closing {
    fn default() -> Self {
        Closing { enabled: true, openers: DEFAULT_OPENERS.to_string(), quotes_in_prose: false, surround: true }
    }
}

impl Closing {
    pub fn from_settings(settings: &Settings) -> Self {
        Closing {
            enabled: settings.auto_close_brackets,
            openers: settings.auto_close_pairs.clone(),
            quotes_in_prose: settings.auto_close_quotes_in_prose,
            surround: settings.auto_close_surround,
        }
    }

    /// The closing one to put after selected text, with `open` before it,
    /// when `open` is typed over a selection. (In prose too: with text
    /// selected, a quote is no apostrophe.)
    pub fn surround(&self, open: char) -> Option<char> {
        if !(self.enabled && self.surround && self.openers.contains(open)) {
            return None;
        }
        PAIRS.iter().find(|&&(o, _)| o == open).map(|&(_, close)| close)
    }

    /// Whether `open` closes itself in `language`.
    pub fn closes(&self, open: char, language: Option<&str>) -> bool {
        self.enabled && self.openers.contains(open) && (!is_quote(open) || self.quotes_in_prose || !is_prose(language))
    }
}

/// What typing a character does.
#[derive(Debug, PartialEq)]
pub enum Typed {
    /// It goes in with its closing one after it, the cursor between.
    Pair(char),
    /// The same character is next: the cursor steps over it.
    StepOver,
    /// It goes in as usual.
    Plain,
}

/// What typing `c` does, with `line_before` the text of its line before the
/// cursor and `after` the character after the cursor (`None` at the end).
pub fn typed(c: char, line_before: &str, after: Option<char>, language: Option<&str>, closing: &Closing) -> Typed {
    // A closing one typed where it already is (put there with its opening one).
    if after == Some(c) && PAIRS.iter().any(|&(open, close)| close == c && closing.closes(open, language)) {
        return Typed::StepOver;
    }
    let Some(&(_, close)) = PAIRS.iter().find(|&&(open, _)| open == c) else { return Typed::Plain };
    if !closing.closes(c, language) {
        return Typed::Plain;
    }
    // Not in front of a word, where the closing one would be in the way.
    if !after.is_none_or(|next| next.is_whitespace() || ROOM_FOR_PAIR.contains(next)) {
        return Typed::Plain;
    }
    if is_quote(c) {
        let before = line_before.chars().last();
        // An apostrophe (don't, Matt's), or after another quote.
        if before.is_some_and(|b| b.is_alphanumeric() || b == c) {
            return Typed::Plain;
        }
        // The end of a string begun earlier on the line.
        if line_before.matches(c).count() % 2 == 1 {
            return Typed::Plain;
        }
    }
    Typed::Pair(close)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn code(c: char, before: &str, after: Option<char>) -> Typed {
        typed(c, before, after, Some("rust"), &Closing::default())
    }

    #[test]
    fn brackets_and_quotes_close_in_code() {
        assert_eq!(code('(', "foo", None), Typed::Pair(')'));
        assert_eq!(code('[', "let a = ", Some('\n')), Typed::Pair(']'));
        assert_eq!(code('{', "fn main() ", Some(' ')), Typed::Pair('}'));
        assert_eq!(code('(', "w", Some(';')), Typed::Pair(')'));
        assert_eq!(code('"', "let s = ", None), Typed::Pair('"'));
        assert_eq!(code('\'', "let c = ", None), Typed::Pair('\''));
        assert_eq!(code('`', "", None), Typed::Pair('`'));
        // Nothing else does.
        assert_eq!(code('<', "Vec", None), Typed::Plain);
        assert_eq!(code('a', "", None), Typed::Plain);
    }

    #[test]
    fn closing_ones_are_stepped_over() {
        assert_eq!(code(')', "foo(a", Some(')')), Typed::StepOver);
        assert_eq!(code('"', "let s = \"hi", Some('"')), Typed::StepOver);
        assert_eq!(code(')', "foo(a", None), Typed::Plain);
    }

    #[test]
    fn apostrophes_and_ends_of_strings_close_nothing() {
        assert_eq!(code('\'', "don", None), Typed::Plain);
        assert_eq!(code('\'', "Matt", Some(' ')), Typed::Plain);
        assert_eq!(code('"', "say(\"hi", None), Typed::Plain, "the end of a string");
        assert_eq!(code('"', "x = \"\"", None), Typed::Plain, "a third quote");
        // Nor in front of a word.
        assert_eq!(code('(', "", Some('x')), Typed::Plain);
        assert_eq!(code('"', "", Some('w')), Typed::Plain);
    }

    #[test]
    fn prose_leaves_quotes_alone() {
        let closing = Closing::default();
        for language in [None, Some("markdown"), Some("latex")] {
            assert_eq!(typed('\'', "say ", None, language, &closing), Typed::Plain, "{language:?}");
            assert_eq!(typed('"', "", None, language, &closing), Typed::Plain, "{language:?}");
            assert_eq!(typed('(', "see ", None, language, &closing), Typed::Pair(')'), "{language:?}");
        }
        let everywhere = Closing { quotes_in_prose: true, ..Closing::default() };
        assert_eq!(typed('"', "", None, None, &everywhere), Typed::Pair('"'));
        assert_eq!(typed('\'', "don", None, None, &everywhere), Typed::Plain, "still an apostrophe");
    }

    #[test]
    fn selected_text_is_put_in_the_pair() {
        let closing = Closing::default();
        assert_eq!(closing.surround('['), Some(']'));
        assert_eq!(closing.surround('\''), Some('\''), "quotes too, prose or not");
        assert_eq!(closing.surround(']'), None, "only opening ones");
        assert_eq!(closing.surround('a'), None);
        assert_eq!(Closing { surround: false, ..Closing::default() }.surround('('), None);
        assert_eq!(Closing { openers: "(".into(), ..Closing::default() }.surround('"'), None);
        assert_eq!(Closing { enabled: false, ..Closing::default() }.surround('('), None);
    }

    #[test]
    fn only_the_chosen_ones_close() {
        let brackets_only = Closing { openers: "([{".into(), ..Closing::default() };
        assert_eq!(typed('"', "x = ", None, Some("c"), &brackets_only), Typed::Plain);
        assert_eq!(typed('(', "f", None, Some("c"), &brackets_only), Typed::Pair(')'));
        let no_braces = Closing { openers: "([\"'`".into(), ..Closing::default() };
        assert_eq!(typed('{', "if x ", None, Some("c"), &no_braces), Typed::Plain);
        // Nor is a closing one stepped over when its pair is not chosen.
        assert_eq!(typed('}', "{", Some('}'), Some("c"), &no_braces), Typed::Plain);
        let off = Closing { enabled: false, ..Closing::default() };
        assert_eq!(typed('(', "f", None, Some("c"), &off), Typed::Plain);
        assert_eq!(typed(')', "f(", Some(')'), Some("c"), &off), Typed::Plain);
    }
}
