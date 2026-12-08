//! Scripts and plugins: commands, written in any language, that indiEdit
//! runs with the document (or the selection) as their input, putting what
//! they print where they say: in place of the selection, in a new
//! document, in the status bar...
//!
//! A script is an executable file in the `scripts` folder of the
//! configuration folder; comments near its top say how to run it:
//!
//! ```text
//! #!/bin/sh
//! # indiedit-name: Sort Lines
//! # indiedit-input: selection        (selection, document, none)
//! # indiedit-output: replace         (replace, document, insert, new, notice, panel, clipboard, nothing)
//! # indiedit-shortcut: <Control><Alt>o
//! # indiedit-languages: python, sh
//! # indiedit-on: save                (run after the document is saved)
//! sort
//! ```
//!
//! A plugin is a folder in the `plugins` folder with a `plugin.toml`
//! naming its commands the same way, so a set of them can be shared (or
//! cloned with Git) as one.

pub mod run;

use serde::Deserialize;
use std::path::{Path, PathBuf};

/// What a command is given on its standard input.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Input {
    /// The selection, or the whole document when nothing is selected.
    #[default]
    Selection,
    Document,
    None,
}

/// Where what a command prints goes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Output {
    /// In place of its input (the selection, or the document).
    #[default]
    Replace,
    /// In place of the whole document.
    Document,
    /// At the cursor.
    Insert,
    /// In a new document.
    New,
    /// Its first line in the status bar.
    Notice,
    /// In the Output tab of the bottom panel.
    Panel,
    /// On the clipboard.
    Clipboard,
    /// Nowhere.
    Nothing,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Command {
    pub name: String,
    /// What to run: a program and its arguments.
    pub run: Vec<String>,
    pub input: Input,
    pub output: Output,
    /// The languages it is offered for (GtkSourceView ids); all if none.
    pub languages: Vec<String>,
    /// A shortcut, as GTK writes them (`<Control><Alt>o`).
    pub shortcut: Option<String>,
    /// Run after the document is saved.
    pub on_save: bool,
    /// The plugin it comes from, if any.
    pub plugin: Option<String>,
    /// The file it is defined in (the script, or the plugin's manifest).
    pub source: PathBuf,
}

impl Command {
    pub fn applies_to(&self, language: Option<&str>) -> bool {
        self.languages.is_empty() || language.is_some_and(|l| self.languages.iter().any(|x| x == l))
    }

    /// A name unique among commands, for the action that runs it.
    pub fn id(&self) -> String {
        match &self.plugin {
            Some(plugin) => format!("{}/{}", plugin, self.name),
            None => self.name.clone(),
        }
    }
}

fn parse_input(text: &str) -> Option<Input> {
    match text.trim().to_lowercase().as_str() {
        "selection" => Some(Input::Selection),
        "document" | "file" => Some(Input::Document),
        "none" | "nothing" => Some(Input::None),
        _ => None,
    }
}

fn parse_output(text: &str) -> Option<Output> {
    match text.trim().to_lowercase().as_str() {
        "replace" | "replace-selection" => Some(Output::Replace),
        "document" | "replace-document" => Some(Output::Document),
        "insert" => Some(Output::Insert),
        "new" | "new-document" => Some(Output::New),
        "notice" | "status" => Some(Output::Notice),
        "panel" | "output" => Some(Output::Panel),
        "clipboard" => Some(Output::Clipboard),
        "nothing" | "none" | "discard" => Some(Output::Nothing),
        _ => None,
    }
}

fn list(text: &str) -> Vec<String> {
    text.split(',').map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect()
}

/// The `indiedit-` settings in a script's first lines, after any comment
/// leader (`#`, `//`, `--`, `;`).
pub fn header(text: &str) -> Vec<(String, String)> {
    text.lines()
        .take(40)
        .filter_map(|line| {
            let at = line.find("indiedit-")?;
            let rest = &line[at + "indiedit-".len()..];
            let (key, value) = rest.split_once(':')?;
            let key = key.trim();
            (!key.is_empty() && key.chars().all(|c| c.is_ascii_alphanumeric() || c == '-'))
                .then(|| (key.to_lowercase(), value.trim().to_string()))
        })
        .collect()
}

/// How to run a script file: itself if it is executable, otherwise with
/// the interpreter its `#!` line or its extension names.
fn how_to_run(path: &Path, text: &str) -> Option<Vec<String>> {
    use std::os::unix::fs::PermissionsExt;
    let executable = std::fs::metadata(path).is_ok_and(|m| m.permissions().mode() & 0o111 != 0);
    let path_text = path.to_string_lossy().to_string();
    if executable {
        return Some(vec![path_text]);
    }
    if let Some(shebang) = text.lines().next().and_then(|l| l.strip_prefix("#!")) {
        let mut words: Vec<String> = shebang.split_whitespace().map(String::from).collect();
        if !words.is_empty() {
            words.push(path_text);
            return Some(words);
        }
    }
    let interpreter = match path.extension().and_then(|e| e.to_str())? {
        "sh" => "sh",
        "bash" => "bash",
        "py" => "python3",
        "rb" => "ruby",
        "pl" => "perl",
        "js" | "mjs" => "node",
        "lua" => "lua",
        "php" => "php",
        _ => return None,
    };
    Some(vec![interpreter.to_string(), path_text])
}

/// The script at `path` as a command, if it can be run.
pub fn script(path: &Path) -> Option<Command> {
    let text = std::fs::read(path).ok()?;
    let text = String::from_utf8_lossy(&text[..text.len().min(8192)]).to_string();
    let run = how_to_run(path, &text)?;
    let mut command = Command {
        name: path.file_stem()?.to_string_lossy().replace(['_', '-'], " "),
        run,
        input: Input::default(),
        output: Output::default(),
        languages: Vec::new(),
        shortcut: None,
        on_save: false,
        plugin: None,
        source: path.to_path_buf(),
    };
    for (key, value) in header(&text) {
        match key.as_str() {
            "name" if !value.is_empty() => command.name = value,
            "input" => command.input = parse_input(&value).unwrap_or(command.input),
            "output" => command.output = parse_output(&value).unwrap_or(command.output),
            "languages" | "language" => command.languages = list(&value),
            "shortcut" if !value.is_empty() => command.shortcut = Some(value),
            "on" => command.on_save = list(&value).iter().any(|e| e == "save"),
            _ => {}
        }
    }
    Some(command)
}

/// The scripts in `folder`, by name.
pub fn scripts_in(folder: &Path) -> Vec<Command> {
    let Ok(entries) = std::fs::read_dir(folder) else { return Vec::new() };
    let mut found: Vec<Command> = entries
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| p.is_file() && !p.file_name().is_some_and(|n| n.to_string_lossy().starts_with('.')))
        .filter(|p| !p.extension().is_some_and(|e| e == "md" || e == "txt" || e == "toml"))
        .filter_map(|p| script(&p))
        .collect();
    found.sort_by_key(|c| c.name.to_lowercase());
    found
}

#[derive(Deserialize)]
struct Manifest {
    name: Option<String>,
    #[serde(default, rename = "command")]
    commands: Vec<ManifestCommand>,
}

#[derive(Deserialize)]
struct ManifestCommand {
    name: String,
    /// A program and its arguments, run in the plugin's folder: a string
    /// (split like a shell) or a list.
    run: RunSpec,
    #[serde(default)]
    input: Option<String>,
    #[serde(default)]
    output: Option<String>,
    #[serde(default)]
    languages: Vec<String>,
    #[serde(default)]
    shortcut: Option<String>,
    #[serde(default)]
    on: Vec<String>,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum RunSpec {
    Line(String),
    Words(Vec<String>),
}

/// The commands of the plugin in `folder`; or why its manifest could not
/// be read.
pub fn plugin(folder: &Path) -> Result<Vec<Command>, String> {
    let manifest_path = folder.join("plugin.toml");
    let text = std::fs::read_to_string(&manifest_path).map_err(|e| e.to_string())?;
    let manifest: Manifest = toml::from_str(&text).map_err(|e| e.message().to_string())?;
    let name = manifest
        .name
        .unwrap_or_else(|| folder.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default());
    Ok(manifest
        .commands
        .into_iter()
        .map(|c| {
            let mut run = match c.run {
                RunSpec::Line(line) => crate::debug::adapters::split_arguments(&line),
                RunSpec::Words(words) => words,
            };
            // A program in the plugin's folder is run from there.
            if let Some(first) = run.first_mut() {
                let local = folder.join(&*first);
                if !first.starts_with('/') && first.contains('/') || local.is_file() {
                    *first = local.to_string_lossy().to_string();
                }
            }
            Command {
                name: c.name,
                run,
                input: c.input.as_deref().and_then(parse_input).unwrap_or_default(),
                output: c.output.as_deref().and_then(parse_output).unwrap_or_default(),
                languages: c.languages,
                shortcut: c.shortcut.filter(|s| !s.is_empty()),
                on_save: c.on.iter().any(|e| e == "save"),
                plugin: Some(name.clone()),
                source: manifest_path.clone(),
            }
        })
        .collect())
}

/// Where scripts are kept.
pub fn scripts_folder() -> PathBuf {
    crate::config::Settings::config_dir().join("scripts")
}

/// Where plugins are kept.
pub fn plugins_folder() -> PathBuf {
    crate::config::Settings::config_dir().join("plugins")
}

/// Every command: the scripts, then each plugin's. Plugins whose manifest
/// cannot be read are reported in the second list.
pub fn all() -> (Vec<Command>, Vec<(String, String)>) {
    let mut commands = scripts_in(&scripts_folder());
    let mut problems = Vec::new();
    if let Ok(entries) = std::fs::read_dir(plugins_folder()) {
        let mut folders: Vec<PathBuf> = entries.filter_map(Result::ok).map(|e| e.path()).filter(|p| p.join("plugin.toml").is_file()).collect();
        folders.sort();
        for folder in folders {
            match plugin(&folder) {
                Ok(found) => commands.extend(found),
                Err(e) => problems.push((folder.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default(), e)),
            }
        }
    }
    (commands, problems)
}

/// The README written to the plugins folder the first time it is opened, to
/// say what goes in it.
pub const PLUGINS_README: &str = "indiEdit plugins
================

Each plugin is a folder here with a plugin.toml naming its commands, so a
set of commands can be shared, or cloned with Git, as one. For example, a
folder called json with this plugin.toml in it:

    name = \"JSON\"
    [[command]]
    name = \"Format JSON\"
    run = \"python3 -m json.tool --indent 2\"
    output = \"replace\"
    languages = [\"json\"]
    shortcut = \"<Control><Alt>j\"

Its commands are listed in Tools > Scripts and in the command palette, given
the selection (or the whole document) on their input, and what they print
goes where output says: replace, document, insert, new, notice, panel,
clipboard, or nothing. Programs named by a path are run from the plugin's
folder. indiEdit reads plugins again as soon as this folder changes.

For a single command, a script is simpler: any executable file in the
scripts folder (Tools > Open Scripts Folder) is one.
";

/// An example script, written to the scripts folder the first time it is
/// opened, to show how they work.
pub const EXAMPLE: &str = "#!/bin/sh
# An example indiEdit script: it sorts the selected lines (or the whole
# document). Edit it, copy it, or delete it: any executable file here is a
# script, listed in Tools > Scripts and in the command palette.
#
# indiedit-name: Sort Lines (Example)
# indiedit-input: selection
# indiedit-output: replace
#
# The settings: input is selection (or the document, with nothing
# selected), document, or none. output is replace, document, insert, new,
# notice, panel, clipboard, or nothing. Also indiedit-shortcut (such as
# <Control><Alt>o), indiedit-languages (such as python, sh), and
# indiedit-on: save (run after saving).
#
# Scripts are given the document's details in the environment:
# INDIEDIT_FILE, INDIEDIT_FILE_NAME, INDIEDIT_FILE_DIR, INDIEDIT_LANGUAGE,
# INDIEDIT_LINE, INDIEDIT_COLUMN, INDIEDIT_WORD, INDIEDIT_SELECTION,
# INDIEDIT_PROJECT. They run in the document's folder.
sort
";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn headers() {
        let text = "#!/usr/bin/env python3\n# indiedit-name: Upper Case\n// indiedit-output: new\n-- indiedit-languages: python, rust\nprint(1)\n";
        assert_eq!(
            header(text),
            [
                ("name".to_string(), "Upper Case".to_string()),
                ("output".to_string(), "new".to_string()),
                ("languages".to_string(), "python, rust".to_string())
            ]
        );
    }

    #[test]
    fn scripts_and_plugins() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("indiedit-scripts-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("scripts")).unwrap();
        let sorter = dir.join("scripts/sort_lines");
        std::fs::write(&sorter, "#!/bin/sh\n# indiedit-output: notice\n# indiedit-on: save\n# indiedit-shortcut: <Control><Alt>o\nsort\n").unwrap();
        std::fs::set_permissions(&sorter, std::fs::Permissions::from_mode(0o755)).unwrap();
        std::fs::write(dir.join("scripts/count.py"), "# indiedit-name: Count\n# indiedit-input: document\nimport sys\n").unwrap();
        std::fs::write(dir.join("scripts/README.md"), "notes").unwrap();
        std::fs::write(dir.join("scripts/data.bin"), "no way to run this").unwrap();
        let found = scripts_in(&dir.join("scripts"));
        assert_eq!(found.iter().map(|c| c.name.as_str()).collect::<Vec<_>>(), ["Count", "sort lines"]);
        let sort = &found[1];
        assert_eq!(sort.run, [sorter.to_string_lossy().to_string()]);
        assert_eq!((sort.input, sort.output, sort.on_save), (Input::Selection, Output::Notice, true));
        assert_eq!(sort.shortcut.as_deref(), Some("<Control><Alt>o"));
        assert_eq!(found[0].run[0], "python3", "run by its extension");
        assert_eq!(found[0].input, Input::Document);

        std::fs::create_dir_all(dir.join("plugins/tidy")).unwrap();
        std::fs::write(
            dir.join("plugins/tidy/plugin.toml"),
            "name = \"Tidy\"\n[[command]]\nname = \"Format JSON\"\nrun = \"python3 -m json.tool --indent 2\"\noutput = \"replace\"\nlanguages = [\"json\"]\n\n[[command]]\nname = \"Local\"\nrun = [\"bin/tool\", \"--fast\"]\non = [\"save\"]\n",
        )
        .unwrap();
        let commands = plugin(&dir.join("plugins/tidy")).unwrap();
        assert_eq!(commands[0].run, ["python3", "-m", "json.tool", "--indent", "2"]);
        assert_eq!(commands[0].plugin.as_deref(), Some("Tidy"));
        assert_eq!(commands[0].id(), "Tidy/Format JSON");
        assert!(commands[0].applies_to(Some("json")) && !commands[0].applies_to(Some("c")));
        assert_eq!(commands[1].run[0], dir.join("plugins/tidy/bin/tool").to_string_lossy());
        assert!(commands[1].on_save);
        std::fs::write(dir.join("plugins/tidy/plugin.toml"), "[[command]\n").unwrap();
        assert!(plugin(&dir.join("plugins/tidy")).is_err());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
