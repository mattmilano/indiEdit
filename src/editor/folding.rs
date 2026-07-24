//! Brace-based code folding support.
//!
//! GtkSourceView 5 has no native code folding, so the editor implements a
//! lightweight version by hiding a block's body with an invisible text tag.
//! This module computes *which* lines to hide; the GTK side applies the tag.
//!
//! The heuristic counts `{` / `}` per line (ignoring strings and comments, so
//! it is approximate) and is unit-tested here.

/// Given the full buffer `text` and a 0-based `cursor_line`, return the
/// `(start_line, end_line)` of the brace-delimited block that opens on the
/// cursor's line, or `None` if that line does not open a foldable block.
///
/// Both bounds are 0-based line indices: `start_line` holds the opening brace
/// and `end_line` holds the matching close. The caller hides the lines strictly
/// between them.
pub fn fold_region(text: &str, cursor_line: usize) -> Option<(usize, usize)> {
    let lines: Vec<&str> = text.split('\n').collect();
    if cursor_line >= lines.len() {
        return None;
    }

    let opening_delta = brace_delta(lines[cursor_line]);
    if opening_delta <= 0 {
        return None; // the cursor line does not open a block
    }

    let mut depth = opening_delta;
    for (offset, line) in lines.iter().enumerate().skip(cursor_line + 1) {
        depth += brace_delta(line);
        if depth <= 0 {
            // `offset` is the closing line. Only worth folding if there is at
            // least one body line between open and close.
            if offset > cursor_line + 1 {
                return Some((cursor_line, offset));
            }
            return None;
        }
    }
    None
}

/// Net brace depth contributed by a line (`{` count minus `}` count).
fn brace_delta(line: &str) -> i32 {
    line.matches('{').count() as i32 - line.matches('}').count() as i32
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folds_multiline_block() {
        let src = "fn f() {\n    a();\n    b();\n}\n";
        assert_eq!(fold_region(src, 0), Some((0, 3)));
    }

    #[test]
    fn does_not_fold_single_line_block() {
        assert_eq!(fold_region("fn f() {}\n", 0), None);
    }

    #[test]
    fn does_not_fold_empty_block() {
        // open on line 0, close on line 1 -> no body lines between.
        assert_eq!(fold_region("fn f() {\n}\n", 0), None);
    }

    #[test]
    fn non_opening_line_returns_none() {
        let src = "fn f() {\n    a();\n}\n";
        assert_eq!(fold_region(src, 1), None);
    }

    #[test]
    fn handles_nested_braces() {
        let src = "fn f() {\n    if x {\n        y();\n    }\n    z();\n}\n";
        assert_eq!(fold_region(src, 0), Some((0, 5)));
    }

    #[test]
    fn out_of_range_line() {
        assert_eq!(fold_region("a\n", 9), None);
    }
}
