//! Working out how a document is indented: tabs or spaces, and how many
//! columns per level.
//!
//! Detection looks at how indentation changes from one line to the next, so
//! a file indented four spaces per level is recognised as such even though
//! its deeper lines start with eight or twelve spaces. Changes of a single
//! column are ignored: they come from alignment (the ` * ` of a block
//! comment, arguments lined up under a parenthesis) rather than nesting.
//!
//! This module is UI-free and unit-tested.

/// How a document is indented.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Indentation {
    pub use_tabs: bool,
    /// Columns per level when indenting with spaces. `None` means "same as
    /// the tab width".
    pub width: Option<u32>,
}

/// Lines looked at. The start of a file says how it is indented as well as
/// the whole of it does.
const SAMPLE_LINES: usize = 10_000;

/// Guess how `text` is indented, or `None` if it has no indented lines to go
/// by.
pub fn detect(text: &str) -> Option<Indentation> {
    let mut tab_lines = 0usize;
    let mut space_lines = 0usize;
    // How often each change in indentation (2 to 8 columns) occurs between
    // consecutive non-blank lines indented with spaces.
    let mut steps = [0usize; 9];
    let mut previous: Option<usize> = None;

    for line in text.lines().take(SAMPLE_LINES) {
        if line.trim().is_empty() {
            continue;
        }
        let spaces = line.bytes().take_while(|&b| b == b' ').count();
        if line.starts_with('\t') {
            tab_lines += 1;
            previous = None;
            continue;
        }
        if spaces > 0 {
            space_lines += 1;
        }
        if let Some(previous) = previous {
            let step = spaces.abs_diff(previous);
            if (2..=8).contains(&step) {
                steps[step] += 1;
            }
        }
        previous = Some(spaces);
    }

    if tab_lines == 0 && space_lines == 0 {
        return None;
    }
    if tab_lines > space_lines {
        return Some(Indentation { use_tabs: true, width: None });
    }
    // The most common step wins; on a tie, the smaller (a file indented by
    // two has as many steps of four as one indented by four has of eight).
    // Steps of 5 to 7 columns come from alignment, not indentation.
    let width = [2usize, 3, 4, 8]
        .into_iter()
        .filter(|&w| steps[w] > 0)
        .max_by(|&a, &b| steps[a].cmp(&steps[b]).then(b.cmp(&a)))
        .map(|w| w as u32);
    Some(Indentation { use_tabs: false, width })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spaces(width: u32) -> Option<Indentation> {
        Some(Indentation { use_tabs: false, width: Some(width) })
    }

    #[test]
    fn four_spaces() {
        let src = "fn main() {\n    if x {\n        y();\n            z();\n    }\n}\n";
        assert_eq!(detect(src), spaces(4));
    }

    #[test]
    fn two_spaces() {
        let src = "function f() {\n  if (x) {\n    y();\n    if (z) {\n      w();\n    }\n  }\n}\n";
        assert_eq!(detect(src), spaces(2));
    }

    #[test]
    fn tabs() {
        let src = "all:\n\tgcc -o app main.c\n\t./app\n\nclean:\n\trm app\n";
        assert_eq!(detect(src), Some(Indentation { use_tabs: true, width: None }));
    }

    #[test]
    fn block_comments_do_not_count_as_indentation() {
        // The single-space " * " lines would otherwise suggest a width of 1.
        let src = "/**\n * Docs.\n * More.\n */\nint f() {\n    return 1;\n}\n";
        assert_eq!(detect(src), spaces(4));
    }

    #[test]
    fn aligned_continuation_lines_do_not_change_the_answer() {
        let src = "def f(a,\n      b):\n    if a:\n        return b\n    return a\n\n\nclass C:\n    def g(self):\n        pass\n";
        assert_eq!(detect(src), spaces(4));
    }

    #[test]
    fn blank_lines_are_ignored() {
        let src = "a:\n    b\n\n    c\n\n        d\n";
        assert_eq!(detect(src), spaces(4));
    }

    #[test]
    fn unindented_text_says_nothing() {
        assert_eq!(detect("just prose\nand more prose\n"), None);
        assert_eq!(detect(""), None);
    }

    #[test]
    fn mostly_tabs_with_some_space_alignment() {
        let src = "func f() {\n\tif x {\n\t\ty()\n\t}\n\tz := []int{1,\n\t           2}\n}\n";
        assert_eq!(detect(src), Some(Indentation { use_tabs: true, width: None }));
    }

    #[test]
    fn spaces_with_one_level_only_still_finds_the_width() {
        assert_eq!(detect("key:\n  value\nother:\n  more\n"), spaces(2));
    }
}
