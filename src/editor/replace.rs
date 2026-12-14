//! Replace in Files: applying a search's replacement to text and to files.
//!
//! Replacement works line by line, as the search does, so `^` and `$` mean
//! the start and end of a line and a match never spans lines: exactly the
//! matches the results listed are the ones replaced. Files are read and
//! written through [`crate::editor::codec`], so they keep their encoding and
//! line endings; a file that could not be written back exactly as it was,
//! apart from the replacements, is left alone.
//!
//! This module is UI-free and unit-tested.

use crate::editor::codec;
use regex::{NoExpand, Regex};
use std::path::Path;

/// What replaces each match. In a regular-expression search, `$1` or
/// `${name}` insert captured groups (`$$` is a dollar sign); otherwise the
/// text is used exactly as typed.
#[derive(Clone, Debug)]
pub struct Replacement {
    pub text: String,
    pub expand_groups: bool,
}

/// The lines of `text`, decoded as [`codec::decode_text`] gives it, as Find
/// in Files lists them and Replace All changes them: the two must see the
/// same lines, or the results would not show what is replaced. A final line
/// break ends the last line; it does not start an empty one after it.
pub fn lines(text: &str) -> std::str::Split<'_, char> {
    text.strip_suffix('\n').unwrap_or(text).split('\n')
}

/// The changed lines of `text` (see [`lines`]), as (line index, new line,
/// matches replaced in it), in order.
pub fn changed_lines(text: &str, re: &Regex, with: &Replacement) -> Vec<(usize, String, usize)> {
    lines(text)
        .enumerate()
        .filter_map(|(index, line)| {
            let count = re.find_iter(line).count();
            if count == 0 {
                return None;
            }
            let new = if with.expand_groups {
                re.replace_all(line, with.text.as_str())
            } else {
                re.replace_all(line, NoExpand(&with.text))
            };
            (new != line).then(|| (index, new.into_owned(), count))
        })
        .collect()
}

/// `text` with every match replaced, and how many there were.
pub fn replace_text(text: &str, re: &Regex, with: &Replacement) -> (String, usize) {
    let changes = changed_lines(text, re, with);
    if changes.is_empty() {
        return (text.to_string(), 0);
    }
    let count = changes.iter().map(|(_, _, n)| n).sum();
    let mut changes = changes.into_iter().peekable();
    let lines: Vec<String> = text
        .split('\n')
        .enumerate()
        .map(|(index, line)| match changes.peek() {
            Some((at, _, _)) if *at == index => changes.next().unwrap().1,
            _ => line.to_string(),
        })
        .collect();
    (lines.join("\n"), count)
}

/// Replace every match in the file at `path`, writing it back in the same
/// encoding and with the same line endings. Returns how many matches were
/// replaced (0 leaves the file untouched), or why the file was left alone.
pub fn replace_in_file(path: &Path, re: &Regex, with: &Replacement) -> Result<usize, String> {
    let bytes = std::fs::read(path).map_err(|e| e.to_string())?;
    let decoded = codec::decode(&bytes, None).map_err(|e| e.to_string())?;
    if decoded.inexact.is_some() {
        return Err("saving it would change more than the matches (it mixes line endings, or has bytes that \
                    are not valid in its encoding)"
            .to_string());
    }
    let (text, count) = replace_text(&decoded.text, re, with);
    if count == 0 {
        return Ok(0);
    }
    let new_bytes = codec::encode(&text, &decoded.format).map_err(|e| e.to_string())?;
    // Written as a save is, so a failure leaves the file as it was.
    super::safe_write::write(path, &new_bytes).map_err(|e| e.to_string())?;
    Ok(count)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::test_support::TempTree;

    /// Find in Files shows exactly the lines Replace All changes, whatever
    /// the file's encoding or line endings.
    #[test]
    fn search_shows_what_replacing_changes() {
        let tree = TempTree::new(&[]);
        let utf16: Vec<u8> = [0xFF, 0xFE].into_iter().chain("old one\nkeep\nold two\n".encode_utf16().flat_map(u16::to_le_bytes)).collect();
        let fixtures: [(&str, Vec<u8>, usize); 5] = [
            ("utf8.txt", b"old one\nkeep\n".to_vec(), 1),
            ("utf16.txt", utf16, 2),
            ("cp1252.txt", b"old caf\xe9 cr\xe8me\nkeep \xe0 la\n".to_vec(), 1),
            ("bom.txt", b"\xEF\xBB\xBFold one\nkeep\n".to_vec(), 1),
            ("cr.txt", b"old one\rold two\rkeep\r".to_vec(), 2),
        ];
        for (name, bytes, _) in &fixtures {
            std::fs::write(tree.path().join(name), bytes).unwrap();
        }
        let re = Regex::new("^old").unwrap();
        let found = crate::ui::find_in_files(tree.path(), &re, "");
        let with = Replacement { text: "new".into(), expand_groups: false };
        for (name, bytes, lines) in &fixtures {
            let shown = found.iter().filter(|m| m.file == *name).count();
            let path = tree.path().join(name);
            let replaced = replace_in_file(&path, &re, &with).unwrap();
            assert_eq!((shown, replaced), (*lines, *lines), "{name}: lines shown, matches replaced");
            let after = codec::decode(&std::fs::read(&path).unwrap(), None).unwrap();
            let before = codec::decode(bytes, None).unwrap();
            assert_eq!(after.format, before.format, "{name} kept its encoding and line endings");
            assert_eq!(after.text, before.text.replace("old", "new"), "{name}");
        }
        // The lines shown are the file's own, numbered as the editor does.
        let cr: Vec<(u32, &str)> = found.iter().filter(|m| m.file == "cr.txt").map(|m| (m.line, m.text.as_str())).collect();
        assert_eq!(cr, [(1, "old one"), (2, "old two")]);
        let bom = found.iter().find(|m| m.file == "bom.txt").unwrap();
        assert_eq!((bom.line, bom.text.as_str()), (1, "old one"), "no byte order mark in the line");

        // Blank lines: the one between, not an imagined one after the end.
        let blank = tree.path().join("blank.txt");
        std::fs::write(&blank, "a\n\nb\n").unwrap();
        let empty = Regex::new("^$").unwrap();
        let shown = crate::ui::find_in_files(tree.path(), &empty, "blank.txt").len();
        let replaced = replace_in_file(&blank, &empty, &Replacement { text: "-".into(), expand_groups: false }).unwrap();
        assert_eq!((shown, replaced), (1, 1));
        assert_eq!(std::fs::read_to_string(&blank).unwrap(), "a\n-\nb\n");
    }

    fn literal(text: &str) -> Replacement {
        Replacement { text: text.into(), expand_groups: false }
    }

    fn groups(text: &str) -> Replacement {
        Replacement { text: text.into(), expand_groups: true }
    }

    #[test]
    fn replaces_every_match_and_counts_them() {
        let re = Regex::new("cat").unwrap();
        assert_eq!(
            replace_text("cat and cat\nno match\ncatalog\n", &re, &literal("dog")),
            ("dog and dog\nno match\ndogalog\n".to_string(), 3)
        );
        assert_eq!(replace_text("nothing here", &re, &literal("dog")), ("nothing here".to_string(), 0));
    }

    #[test]
    fn anchors_apply_to_each_line_as_in_the_search() {
        let re = Regex::new(r"^\s*- ").unwrap();
        assert_eq!(replace_text("- a\n  - b\nx - c\n", &re, &literal("* ")).0, "* a\n* b\nx - c\n");
        let re = Regex::new(r"\s+$").unwrap();
        assert_eq!(replace_text("a  \nb\t\nc\n", &re, &literal("")), ("a\nb\nc\n".to_string(), 2));
    }

    #[test]
    fn groups_expand_only_in_regular_expression_searches() {
        let re = Regex::new(r"(\w+)@(\w+)").unwrap();
        assert_eq!(replace_text("me@home", &re, &groups("$2 for ${1}")).0, "home for me");
        // Typed literally, "$1" is just text.
        assert_eq!(replace_text("me@home", &re, &literal("$1")).0, "$1");
    }

    #[test]
    fn a_match_replaced_by_itself_is_no_change() {
        let re = Regex::new("same").unwrap();
        assert!(changed_lines("same\n", &re, &literal("same")).is_empty());
    }

    #[test]
    fn files_keep_their_encoding_and_line_endings() {
        let tree = TempTree::new(&[]);
        let path = tree.path().join("win.txt");
        std::fs::write(&path, b"\xEF\xBB\xBFold value\r\nkeep\r\nold again\r\n").unwrap();
        let re = Regex::new("old").unwrap();
        assert_eq!(replace_in_file(&path, &re, &literal("new")), Ok(2));
        assert_eq!(std::fs::read(&path).unwrap(), b"\xEF\xBB\xBFnew value\r\nkeep\r\nnew again\r\n");

        let latin = tree.path().join("latin.txt");
        std::fs::write(&latin, b"caf\xe9 old\n").unwrap();
        assert_eq!(replace_in_file(&latin, &re, &literal("cr\u{e8}me")), Ok(1));
        assert_eq!(std::fs::read(&latin).unwrap(), b"caf\xe9 cr\xe8me\n");
    }

    #[test]
    fn files_that_cannot_be_kept_exactly_are_left_alone() {
        let tree = TempTree::new(&[]);
        let re = Regex::new("old").unwrap();

        let mixed = tree.path().join("mixed.txt");
        std::fs::write(&mixed, b"old\r\nold\n").unwrap();
        assert!(replace_in_file(&mixed, &re, &literal("new")).unwrap_err().contains("mixes line endings"));
        assert_eq!(std::fs::read(&mixed).unwrap(), b"old\r\nold\n");

        let binary = tree.path().join("data.bin");
        std::fs::write(&binary, b"old\0").unwrap();
        assert!(replace_in_file(&binary, &re, &literal("new")).is_err());

        // A replacement the file's encoding cannot hold.
        let latin = tree.path().join("latin.txt");
        std::fs::write(&latin, b"caf\xe9 old\n").unwrap();
        assert!(replace_in_file(&latin, &re, &literal("\u{65e5}")).is_err());
        assert_eq!(std::fs::read(&latin).unwrap(), b"caf\xe9 old\n");

        // No matches: the file is not touched at all.
        let plain = tree.path().join("plain.txt");
        std::fs::write(&plain, "nothing\n").unwrap();
        let before = std::fs::metadata(&plain).unwrap().modified().unwrap();
        assert_eq!(replace_in_file(&plain, &re, &literal("new")), Ok(0));
        assert_eq!(std::fs::metadata(&plain).unwrap().modified().unwrap(), before);
    }
}
