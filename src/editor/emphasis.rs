//! Bold and italic in Markdown, over a selection of any length.
//!
//! Markdown's emphasis does not reach across paragraphs: "**" before one and
//! after the next makes neither bold. So each paragraph, list item, quote line
//! and heading of the selection is emphasised on its own, inside its own
//! markers ("- **item**", "> **quote**", "## **Heading**"); or, when all of
//! them are emphasised already, the emphasis comes off.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Emphasis {
    Bold,
    Italic,
}

impl Emphasis {
    /// What marks it: "**" or "*".
    pub fn marker(self) -> &'static str {
        match self {
            Emphasis::Bold => "**",
            Emphasis::Italic => "*",
        }
    }
}

fn is_space(c: u8) -> bool {
    c == b' ' || c == b'\t'
}

/// How much of `line` is Markdown that starts a line (indentation, quote marks,
/// a heading's hashes, a list marker and its task box), which emphasis goes
/// after.
pub(crate) fn block_prefix(line: &str) -> usize {
    let b = line.as_bytes();
    let skip_spaces = |i: &mut usize| {
        while *i < b.len() && is_space(b[*i]) {
            *i += 1;
        }
    };
    let mut i = 0;
    skip_spaces(&mut i);
    // Quote marks, any number ("> > ").
    while i < b.len() && b[i] == b'>' {
        i += 1;
        skip_spaces(&mut i);
    }
    // A heading's hashes.
    let hashes = b[i..].iter().take_while(|&&c| c == b'#').count();
    if (1..=6).contains(&hashes) && b.get(i + hashes).copied().is_some_and(is_space) {
        i += hashes;
        skip_spaces(&mut i);
        return i;
    }
    // A list marker: "-", "*" or "+", or "1." or "1)", then a space.
    let bullet = matches!(b.get(i), Some(b'-' | b'*' | b'+')) && b.get(i + 1).copied().is_some_and(is_space);
    let digits = b[i..].iter().take_while(|c| c.is_ascii_digit()).count();
    let ordered = (1..=9).contains(&digits)
        && matches!(b.get(i + digits), Some(b'.' | b')'))
        && b.get(i + digits + 1).copied().is_some_and(is_space);
    if bullet || ordered {
        i += if bullet { 1 } else { digits + 1 };
        skip_spaces(&mut i);
        // A task's box.
        if b.len() > i + 3 && b[i] == b'[' && matches!(b[i + 1], b' ' | b'x' | b'X') && b[i + 2] == b']' && is_space(b[i + 3]) {
            i += 3;
            skip_spaces(&mut i);
        }
    }
    i
}

/// A line emphasis is not for: a horizontal rule, or a table's row.
fn left_alone(line: &str) -> bool {
    let t = line.trim();
    let rule = t.len() >= 3
        && ['-', '*', '_'].iter().any(|&c| t.chars().all(|x| x == c || x == ' ') && t.chars().filter(|&x| x == c).count() >= 3);
    rule || t.starts_with('|')
}

/// The run of `c` at each end of `core` (not overlapping).
fn runs(core: &str, c: char) -> (usize, usize) {
    let lead = core.chars().take_while(|&x| x == c).count();
    let trail = core.chars().rev().take_while(|&x| x == c).count();
    let len = core.chars().count();
    (lead.min(len), trail.min(len.saturating_sub(lead)))
}

/// How `core` is emphasised already: the marker character and how many of
/// them each side.
fn marks(core: &str) -> (char, usize) {
    for c in ['*', '_'] {
        let (lead, trail) = runs(core, c);
        if lead > 0 && trail > 0 {
            return (c, lead.min(trail).min(3));
        }
    }
    ('*', 0)
}

fn has(core: &str, emphasis: Emphasis) -> bool {
    let (_, n) = marks(core);
    match emphasis {
        Emphasis::Bold => n >= 2,
        Emphasis::Italic => n == 1 || n == 3,
    }
}

fn add(core: &str, emphasis: Emphasis) -> String {
    let m = emphasis.marker();
    format!("{m}{core}{m}")
}

fn remove(core: &str, emphasis: Emphasis) -> String {
    let (_, n) = marks(core);
    let take = match (emphasis, n) {
        (Emphasis::Bold, _) => 2,
        (Emphasis::Italic, _) => 1,
    };
    let chars: Vec<char> = core.chars().collect();
    chars[take..chars.len() - take].iter().collect()
}

/// `text` (a selection) with `emphasis` added to each of its paragraphs, list
/// items, quote lines and headings, or, when every one has it already, taken
/// off. Its first line counts as a whole line if `starts_line` (the selection
/// starts a line); otherwise it is emphasised from where the selection starts.
/// Lines in a fenced code block, horizontal rules and table rows are left
/// alone, and so are spaces at the ends of what is emphasised (Markdown wants
/// "**" against the text).
pub fn toggle(text: &str, starts_line: bool, emphasis: Emphasis) -> String {
    // Each line: where its text to emphasise is (byte range), if it has any.
    let mut lines: Vec<(&str, Option<(usize, usize)>)> = Vec::new();
    let mut fenced = false;
    for (k, piece) in text.split_inclusive('\n').enumerate() {
        let body = piece.trim_end_matches(['\n', '\r']);
        let fence = body.trim_start().starts_with("```") || body.trim_start().starts_with("~~~");
        let whole = k > 0 || starts_line;
        let span = if fence || fenced || (whole && left_alone(body)) {
            None
        } else {
            let from = if whole { block_prefix(body) } else { 0 };
            let rest = &body[from..];
            let start = from + (rest.len() - rest.trim_start().len());
            let end = body.trim_end().len();
            (start < end).then_some((start, end))
        };
        if fence {
            fenced = !fenced;
        }
        lines.push((piece, span));
    }

    let cores: Vec<&str> = lines.iter().filter_map(|(p, s)| s.map(|(a, b)| &p[a..b])).collect();
    let all_have = !cores.is_empty() && cores.iter().all(|c| has(c, emphasis));
    let mut out = String::with_capacity(text.len() + cores.len() * 4);
    for (piece, span) in lines {
        let Some((a, b)) = span else {
            out.push_str(piece);
            continue;
        };
        let core = &piece[a..b];
        out.push_str(&piece[..a]);
        out.push_str(&if all_have {
            remove(core, emphasis)
        } else if has(core, emphasis) {
            core.to_string()
        } else {
            add(core, emphasis)
        });
        out.push_str(&piece[b..]);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use Emphasis::*;

    #[test]
    fn each_paragraph_is_emphasised_on_its_own() {
        let text = "First paragraph here.\n\nSecond one, longer.\n";
        assert_eq!(toggle(text, true, Bold), "**First paragraph here.**\n\n**Second one, longer.**\n");
        assert_eq!(toggle(text, true, Italic), "*First paragraph here.*\n\n*Second one, longer.*\n");
    }

    #[test]
    fn markers_stay_outside() {
        let text = "## A heading\n- an item\n* another\n3. third\n- [ ] a task\n> a quote\n> > nested\n";
        assert_eq!(
            toggle(text, true, Bold),
            "## **A heading**\n- **an item**\n* **another**\n3. **third**\n- [ ] **a task**\n> **a quote**\n> > **nested**\n"
        );
        // Quoted list items, and a hard line break's spaces.
        assert_eq!(toggle("> - one  \n> - two", true, Italic), "> - *one*  \n> - *two*");
    }

    #[test]
    fn it_comes_off_again() {
        let text = "Alpha.\n\n> Beta.\n";
        let bold = toggle(text, true, Bold);
        assert_eq!(toggle(&bold, true, Bold), text);
        // Bold and italic together, and apart.
        let both = toggle(&bold, true, Italic);
        assert_eq!(both, "***Alpha.***\n\n> ***Beta.***\n");
        assert_eq!(toggle(&both, true, Bold), "*Alpha.*\n\n> *Beta.*\n");
        assert_eq!(toggle(&both, true, Italic), bold);
        // Underscores come off too.
        assert_eq!(toggle("__strong__", true, Bold), "strong");
        // (Not bold as a whole: bold is added.)
        assert_eq!(toggle("__strong__ and _soft_", true, Bold), "**__strong__ and _soft_**");
        assert_eq!(toggle("_soft_", true, Italic), "soft");
        // Some emphasised, some not: all are.
        assert_eq!(toggle("**One.**\nTwo.\n", true, Bold), "**One.**\n**Two.**\n");
    }

    #[test]
    fn part_of_a_line() {
        // A phrase from the middle of a line: no markers to skip.
        assert_eq!(toggle("this phrase", false, Bold), "**this phrase**");
        assert_eq!(toggle(" padded ", false, Italic), " *padded* ");
        // From mid-line into the next lines.
        assert_eq!(toggle("end of one\n- next item", false, Bold), "**end of one**\n- **next item**");
    }

    #[test]
    fn some_lines_are_left_alone() {
        let text = "Prose.\n```\ncode = 1\n```\n---\n| a | b |\nMore.";
        assert_eq!(toggle(text, true, Bold), "**Prose.**\n```\ncode = 1\n```\n---\n| a | b |\n**More.**");
        assert_eq!(toggle("\n\n", true, Bold), "\n\n");
        assert_eq!(toggle("- ", true, Bold), "- ");
    }
}
