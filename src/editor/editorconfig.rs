//! Reading a file's settings from `.editorconfig` files (editorconfig.org).
//!
//! `ec4rs` finds and parses the `.editorconfig` files that apply to a path,
//! from its directory up to the nearest one marked `root = true`, with the
//! standard precedence and glob matching. This module turns its properties
//! into the editor's own types and ignores values that make no sense, such
//! as an indent size of zero.
//!
//! This module is UI-free and unit-tested.

use crate::editor::codec::{encoding_choice, EncodingChoice, LineEnding};
use ec4rs::property as prop;
use std::path::Path;

/// The settings `.editorconfig` files give for one file. `None` means unset.
#[derive(Clone, Copy, Debug, Default)]
pub struct ProjectStyle {
    pub use_tabs: Option<bool>,
    /// Columns per indentation level; `Some(None)` means "the tab width".
    pub indent_width: Option<Option<u32>>,
    pub tab_width: Option<u32>,
    pub line_ending: Option<LineEnding>,
    pub charset: Option<&'static EncodingChoice>,
    pub trim_trailing_whitespace: Option<bool>,
    pub final_newline: Option<bool>,
    pub max_line_length: Option<u32>,
}

impl ProjectStyle {
    /// Whether any setting applies at all.
    pub fn is_empty(&self) -> bool {
        self.use_tabs.is_none()
            && self.indent_width.is_none()
            && self.tab_width.is_none()
            && self.line_ending.is_none()
            && self.charset.is_none()
            && self.trim_trailing_whitespace.is_none()
            && self.final_newline.is_none()
            && self.max_line_length.is_none()
    }
}

/// The settings for the file at `path` (which need not exist yet). A
/// malformed `.editorconfig` is logged and treated as absent.
pub fn for_file(path: &Path) -> ProjectStyle {
    let mut props = match ec4rs::properties_of(path) {
        Ok(props) => props,
        Err(e) => {
            log::warn!("Ignoring .editorconfig settings for {:?}: {}", path, e);
            return ProjectStyle::default();
        }
    };
    // Fill in what the spec implies, such as tab_width from indent_size.
    props.use_fallbacks();

    let size = |n: usize| u32::try_from(n).ok().filter(|n| (1..=32).contains(n));

    ProjectStyle {
        use_tabs: props.get::<prop::IndentStyle>().ok().map(|s| s == prop::IndentStyle::Tabs),
        indent_width: match props.get::<prop::IndentSize>() {
            Ok(prop::IndentSize::Value(n)) => size(n).map(Some),
            Ok(prop::IndentSize::UseTabWidth) => Some(None),
            Err(_) => None,
        },
        tab_width: match props.get::<prop::TabWidth>() {
            Ok(prop::TabWidth::Value(n)) => size(n),
            Err(_) => None,
        },
        line_ending: props.get::<prop::EndOfLine>().ok().map(|e| match e {
            prop::EndOfLine::Lf => LineEnding::Lf,
            prop::EndOfLine::CrLf => LineEnding::CrLf,
            prop::EndOfLine::Cr => LineEnding::Cr,
        }),
        charset: props.get::<prop::Charset>().ok().and_then(|c| {
            encoding_choice(match c {
                prop::Charset::Utf8 => "utf-8",
                prop::Charset::Utf8Bom => "utf-8-bom",
                // Windows-1252 is the superset browsers and encoding_rs use
                // for ISO-8859-1.
                prop::Charset::Latin1 => "windows-1252",
                prop::Charset::Utf16Le => "utf-16le",
                prop::Charset::Utf16Be => "utf-16be",
            })
        }),
        trim_trailing_whitespace: match props.get::<prop::TrimTrailingWs>() {
            Ok(prop::TrimTrailingWs::Value(b)) => Some(b),
            Err(_) => None,
        },
        final_newline: match props.get::<prop::FinalNewline>() {
            Ok(prop::FinalNewline::Value(b)) => Some(b),
            Err(_) => None,
        },
        max_line_length: match props.get::<prop::MaxLineLen>() {
            Ok(prop::MaxLineLen::Value(n)) => u32::try_from(n).ok().filter(|&n| n > 0),
            _ => None,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::test_support::TempTree;

    #[test]
    fn no_editorconfig_means_no_settings() {
        let tree = TempTree::new(&["src/main.rs"]);
        // A root file with nothing in it stops the search climbing out of
        // the temporary directory.
        tree.write(".editorconfig", "root = true\n");
        assert!(for_file(&tree.path().join("src/main.rs")).is_empty());
    }

    #[test]
    fn sections_match_by_glob_and_nearer_files_win() {
        let tree = TempTree::new(&[]);
        tree.write(
            ".editorconfig",
            "root = true\n\n[*]\nindent_style = space\nindent_size = 4\nend_of_line = lf\n\
             trim_trailing_whitespace = true\ninsert_final_newline = true\n\n\
             [Makefile]\nindent_style = tab\n\n[*.{js,json}]\nindent_size = 2\nmax_line_length = 100\n",
        );
        tree.write("web/.editorconfig", "[*.js]\nindent_size = 3\nend_of_line = crlf\n");

        let rust = for_file(&tree.path().join("src/lib.rs"));
        assert_eq!(rust.use_tabs, Some(false));
        assert_eq!(rust.indent_width, Some(Some(4)));
        assert_eq!(rust.tab_width, Some(4), "tab_width falls back to indent_size");
        assert_eq!(rust.line_ending, Some(LineEnding::Lf));
        assert_eq!(rust.trim_trailing_whitespace, Some(true));
        assert_eq!(rust.final_newline, Some(true));
        assert_eq!(rust.max_line_length, None);

        let make = for_file(&tree.path().join("Makefile"));
        assert_eq!(make.use_tabs, Some(true));

        let json = for_file(&tree.path().join("data/x.json"));
        assert_eq!(json.indent_width, Some(Some(2)));
        assert_eq!(json.max_line_length, Some(100));

        // The nearer file overrides the root one for files beneath it.
        let js = for_file(&tree.path().join("web/app.js"));
        assert_eq!(js.indent_width, Some(Some(3)));
        assert_eq!(js.line_ending, Some(LineEnding::CrLf));
        assert_eq!(js.trim_trailing_whitespace, Some(true), "still inherited from the root file");
    }

    #[test]
    fn tab_indentation_and_charsets() {
        let tree = TempTree::new(&[]);
        tree.write(
            ".editorconfig",
            "root = true\n[*.go]\nindent_style = tab\ntab_width = 8\n[*.txt]\ncharset = latin1\n\
             [*.bat]\ncharset = utf-8-bom\nend_of_line = crlf\n",
        );
        let go = for_file(&tree.path().join("main.go"));
        assert_eq!(go.use_tabs, Some(true));
        assert_eq!(go.indent_width, Some(Some(8)), "indent_size falls back to tab_width");
        assert_eq!(go.tab_width, Some(8));

        assert_eq!(for_file(&tree.path().join("a.txt")).charset.unwrap().id, "windows-1252");
        let bat = for_file(&tree.path().join("run.bat"));
        assert_eq!(bat.charset.unwrap().id, "utf-8-bom");
        assert_eq!(bat.line_ending, Some(LineEnding::CrLf));
    }

    #[test]
    fn nonsense_values_are_ignored() {
        let tree = TempTree::new(&[]);
        tree.write(
            ".editorconfig",
            "root = true\n[*]\nindent_size = 0\ntab_width = banana\nmax_line_length = off\nend_of_line = sideways\n",
        );
        let style = for_file(&tree.path().join("x.c"));
        assert_eq!(style.indent_width, None);
        assert_eq!(style.tab_width, None);
        assert_eq!(style.max_line_length, None);
        assert_eq!(style.line_ending, None);
    }
}
