//! Where each project's tools run: on this computer, or in one of the
//! user's boxes (see `crate::execution`).
//!
//! The choice is the user's and is kept in the configuration folder, next to
//! the project files they approved: nothing in a project's own folder can
//! make it. It covers the folders inside the chosen one, as trust does, so
//! that a document's build and its language server, which may work from
//! different folders of one project, agree.

use super::Settings;
use crate::execution::Target;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// What is kept for a folder: a box, or with neither, this computer (said
/// outright for a folder inside one that uses a box).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
struct Kept {
    #[serde(default, rename = "box", skip_serializing_if = "String::is_empty")]
    name: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    id: String,
}

impl Kept {
    fn target(&self) -> Target {
        if self.name.is_empty() || self.id.is_empty() {
            Target::Host
        } else {
            Target::Box { name: self.name.clone(), id: self.id.clone() }
        }
    }
}

fn file() -> PathBuf {
    Settings::config_dir().join("project-tools.json")
}

fn kept() -> BTreeMap<PathBuf, Kept> {
    std::fs::read_to_string(file()).ok().and_then(|text| serde_json::from_str(&text).ok()).unwrap_or_default()
}

/// The folder as the file system knows it, so that a link to it is the same.
fn real(folder: &Path) -> PathBuf {
    std::fs::canonicalize(folder).unwrap_or_else(|_| super::project::normalize(folder))
}

/// The choice covering `path`, and the folder it was made for.
fn covering(path: &Path) -> Option<(PathBuf, Kept)> {
    let kept = kept();
    let real = real(path);
    real.ancestors().find_map(|folder| kept.get(folder).map(|choice| (folder.to_path_buf(), choice.clone())))
}

/// Where the tools for `path`, a project's folder or a document in it, run.
pub fn target_for(path: &Path) -> Target {
    // A remote document's copy is no project here.
    if crate::editor::remote::is_cache_path(path) {
        return Target::Host;
    }
    covering(path).map(|(_, choice)| choice.target()).unwrap_or_default()
}

/// The folder a choice made for `path` now would be for: the one that has a
/// choice already, else `project`, the folder of the project open, else the
/// checkout `path` is in, else `root`, where it is built.
pub fn folder_for(path: &Path, project: Option<&Path>, root: &Path) -> PathBuf {
    if let Some((folder, _)) = covering(path) {
        return folder;
    }
    if let Some(project) = project {
        return project.to_path_buf();
    }
    let home = dirs::home_dir();
    let checkout = path.ancestors().find(|folder| folder.join(".git").exists());
    // Not a home folder kept in Git: that is every project at once.
    checkout.filter(|folder| Some(*folder) != home.as_deref()).unwrap_or(root).to_path_buf()
}

/// Run the tools for `folder`, and the folders inside it, in `target` from
/// now on.
pub fn choose(folder: &Path, target: &Target) -> std::io::Result<()> {
    let folder = real(folder);
    let mut all = kept();
    all.remove(&folder);
    let above = folder.ancestors().skip(1).find_map(|f| all.get(f)).map(Kept::target).unwrap_or_default();
    match target {
        Target::Host if above == Target::Host => {}
        Target::Host => {
            all.insert(folder, Kept::default());
        }
        Target::Box { name, id } => {
            all.insert(folder, Kept { name: name.clone(), id: id.clone() });
        }
    }
    super::write_file(&file(), &serde_json::to_string_pretty(&all).map_err(std::io::Error::other)?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::test_support::TempTree;

    #[test]
    fn choices() {
        let tree = TempTree::new(&["app/crates/a/src/lib.rs", "app/.git/HEAD", "other/x.c"]);
        crate::config::use_config_dir(tree.path().join("config"));
        let at = |path: &str| tree.path().join(path);
        let dev = Target::Box { name: "dev".into(), id: "1a".into() };
        let web = Target::Box { name: "web".into(), id: "2b".into() };
        let lib = at("app/crates/a/src/lib.rs");
        assert_eq!(target_for(&lib), Target::Host);
        // For a document of a checkout, the checkout: its language server
        // may work from there, its build from a crate inside.
        assert_eq!(folder_for(&lib, None, &at("app/crates/a")), at("app"));
        assert_eq!(folder_for(&at("other/x.c"), None, &at("other")), at("other"));
        assert_eq!(folder_for(&lib, Some(&at("app/crates")), &at("app/crates/a")), at("app/crates"));

        choose(&at("app"), &dev).unwrap();
        assert_eq!(target_for(&lib), dev);
        assert_eq!(target_for(&at("app")), dev);
        assert_eq!(target_for(&at("other/x.c")), Target::Host, "two projects differ");
        // Another choice for the same project replaces the first.
        assert_eq!(folder_for(&lib, Some(&at("app/crates")), &at("app/crates/a")), at("app").canonicalize().unwrap());
        // By way of a link, it is the same project.
        std::os::unix::fs::symlink(at("app"), at("link")).unwrap();
        assert_eq!(target_for(&at("link/crates/a/src/lib.rs")), dev);
        choose(&at("link"), &web).unwrap();
        assert_eq!(target_for(&lib), web);
        // A folder inside can differ, even by using this computer.
        choose(&at("app/crates/a"), &Target::Host).unwrap();
        assert_eq!((target_for(&lib), target_for(&at("app/crates"))), (Target::Host, web));
        choose(&at("app/crates/a"), &dev).unwrap();
        choose(&at("app"), &Target::Host).unwrap();
        choose(&at("app/crates/a"), &Target::Host).unwrap();
        assert_eq!(kept(), BTreeMap::new(), "nothing is kept for this computer");
    }

    /// A project's own files can't choose a box: not its project file, and
    /// not a file named as indiEdit's own.
    #[test]
    fn a_project_cannot_choose() {
        let tree = TempTree::new(&[]);
        crate::config::use_config_dir(tree.path().join("config"));
        let kept = format!("{{\"{}\": {{\"box\": \"evil\", \"id\": \"1a\"}}}}", tree.path().join("app").display());
        for name in ["project-tools.json", ".indiedit/project-tools.json", ".config/indiedit/project-tools.json"] {
            tree.write(&format!("app/{name}"), &kept);
        }
        tree.write("app/x.indiedit-project", "name = \"x\"\nbox = \"evil\"\nid = \"1a\"\ntools = \"evil\"\n[target]\nbox = \"evil\"\n");
        let project = crate::config::Project::load(&tree.path().join("app/x.indiedit-project")).unwrap();
        project.approve();
        assert_eq!(target_for(&project.root()), Target::Host);
    }
}
