//! The Vim command-line commands that concern files and windows, such as
//! `:w`, `:q`, and `:e`, which the application rather than the editing widget
//! has to carry out. (GtkSourceView's Vim emulation handles the rest itself:
//! `:s`, `:set`, line numbers, and so on.)
//!
//! This module is UI-free and unit-tested.

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum VimCommand {
    /// `:w`, `:w path`; `force` is `:w!`, which may overwrite another file.
    Write { path: Option<String>, force: bool },
    /// `:e` reloads the file, `:e path` opens another; `force` (`:e!`)
    /// discards unsaved changes without asking.
    Edit { path: Option<String>, force: bool },
    /// `:q`; `force` (`:q!`) discards unsaved changes.
    Quit { force: bool },
    /// `:wq` or `:x`.
    WriteQuit,
    /// `:wa`.
    WriteAll,
    /// `:qa`; `force` (`:qa!`) discards all unsaved changes.
    QuitAll { force: bool },
    /// `:wqa` or `:xa`.
    WriteQuitAll,
}

/// Recognise a command typed at the `:` prompt, such as `":wq"`. Returns
/// `None` for anything else, which is left to the editing widget.
pub fn parse(command: &str) -> Option<VimCommand> {
    let command = command.trim().strip_prefix(':')?.trim_start();
    let (name, argument) = match command.find(char::is_whitespace) {
        Some(at) => (&command[..at], Some(command[at..].trim()).filter(|a| !a.is_empty())),
        None => (command, None),
    };
    let (name, force) = match name.strip_suffix('!') {
        Some(name) => (name, true),
        None => (name, false),
    };
    let path = argument.map(str::to_string);

    let parsed = match name {
        "w" | "write" => VimCommand::Write { path, force },
        "e" | "edit" => VimCommand::Edit { path, force },
        _ if argument.is_some() => return None,
        "q" | "quit" => VimCommand::Quit { force },
        "wq" | "x" | "xit" | "exit" => VimCommand::WriteQuit,
        "wa" | "wall" => VimCommand::WriteAll,
        "qa" | "qall" | "quita" | "quitall" => VimCommand::QuitAll { force },
        "wqa" | "wqall" | "xa" | "xall" => VimCommand::WriteQuitAll,
        _ => return None,
    };
    Some(parsed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn write_and_edit() {
        assert_eq!(parse(":w"), Some(VimCommand::Write { path: None, force: false }));
        assert_eq!(parse(":write"), Some(VimCommand::Write { path: None, force: false }));
        assert_eq!(
            parse(":w! notes/today.md"),
            Some(VimCommand::Write { path: Some("notes/today.md".into()), force: true })
        );
        assert_eq!(parse(":e"), Some(VimCommand::Edit { path: None, force: false }));
        assert_eq!(parse(":e!"), Some(VimCommand::Edit { path: None, force: true }));
        assert_eq!(
            parse(":edit  ~/a file.txt "),
            Some(VimCommand::Edit { path: Some("~/a file.txt".into()), force: false })
        );
    }

    #[test]
    fn quitting() {
        assert_eq!(parse(":q"), Some(VimCommand::Quit { force: false }));
        assert_eq!(parse(":quit!"), Some(VimCommand::Quit { force: true }));
        for wq in [":wq", ":x", ":xit", ":exit"] {
            assert_eq!(parse(wq), Some(VimCommand::WriteQuit), "{wq}");
        }
        assert_eq!(parse(":wa"), Some(VimCommand::WriteAll));
        assert_eq!(parse(":qa!"), Some(VimCommand::QuitAll { force: true }));
        assert_eq!(parse(":xa"), Some(VimCommand::WriteQuitAll));
    }

    #[test]
    fn other_commands_are_left_to_the_widget() {
        for other in [":s/a/b/", ":%s/x/y/g", ":set nu", ":42", ":noh", "w", "", ":", ":q extra", ":wonder"] {
            assert_eq!(parse(other), None, "{other:?}");
        }
    }
}
