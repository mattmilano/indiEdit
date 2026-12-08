use glib::subclass::prelude::ObjectSubclassIsExt;
use gtk4::prelude::*;
use gtk4::{gio, glib};
use crate::editor::git::{FileStatus, Status};
use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;

/// Name labels shown in the tree, with the letter beside each and its file,
/// so their Git status can be shown again when it changes.
type Shown = Rc<RefCell<Vec<(glib::WeakRef<gtk4::Label>, glib::WeakRef<gtk4::Label>, PathBuf)>>>;

/// Colour a file's name, and set the letter beside it, by its Git status.
fn show_status(name: &gtk4::Label, letter: &gtk4::Label, status: Option<FileStatus>) {
    for class in ["git-ignored", "git-added", "git-modified", "git-conflicted"] {
        name.remove_css_class(class);
        letter.remove_css_class(class);
    }
    letter.set_text(status.map_or("", |s| s.letter()));
    if let Some(status) = status {
        name.add_css_class(status.css_class());
        letter.add_css_class(status.css_class());
    }
}

/// The colours of Git states, once per display.
fn install_git_css() {
    thread_local! {
        static INSTALLED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    }
    if INSTALLED.with(|i| i.replace(true)) {
        return;
    }
    let Some(display) = gtk4::gdk::Display::default() else { return };
    let provider = gtk4::CssProvider::new();
    provider.load_from_string(
        ".git-modified { color: #c17d11; } .git-added { color: #26a269; } \
         .git-conflicted { color: #c01c28; } .git-ignored { opacity: 0.5; }",
    );
    gtk4::style_context_add_provider_for_display(&display, &provider, gtk4::STYLE_PROVIDER_PRIORITY_APPLICATION);
}

glib::wrapper! {
    pub struct Sidebar(ObjectSubclass<imp::Sidebar>)
        @extends gtk4::Box, gtk4::Widget,
        @implements gtk4::Accessible, gtk4::Buildable, gtk4::Orientable;
}

/// List the visible entries of `dir`: directories first, then files, each
/// group in name order. Hidden (dot) entries are skipped, and a directory that
/// cannot be read yields an empty list.
pub(crate) fn list_dir(dir: &Path) -> Vec<(PathBuf, bool)> {
    let mut entries: Vec<_> = match std::fs::read_dir(dir) {
        Ok(entries) => entries.filter_map(|e| e.ok()).collect(),
        Err(_) => return Vec::new(),
    };

    entries.retain(|e| !e.file_name().to_string_lossy().starts_with('.'));

    let mut listed: Vec<(PathBuf, bool)> = entries
        .into_iter()
        .map(|e| {
            let path = e.path();
            let is_dir = path.is_dir();
            (path, is_dir)
        })
        .collect();

    listed.sort_by(|(a, a_dir), (b, b_dir)| match (a_dir, b_dir) {
        (true, false) => std::cmp::Ordering::Less,
        (false, true) => std::cmp::Ordering::Greater,
        _ => a.file_name().cmp(&b.file_name()),
    });
    listed
}

fn file_icon(path: &Path) -> &'static str {
    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("");

    match ext.to_lowercase().as_str() {
        "rs" => "text-x-rust-symbolic",
        "py" => "text-x-python-symbolic",
        "js" | "mjs" => "text-x-javascript-symbolic",
        "ts" | "tsx" => "text-x-typescript-symbolic",
        "c" | "h" => "text-x-c-symbolic",
        "cpp" | "hpp" | "cc" | "cxx" => "text-x-cpp-symbolic",
        "java" => "text-x-java-symbolic",
        "go" => "text-x-go-symbolic",
        "rb" => "text-x-ruby-symbolic",
        "php" => "text-x-php-symbolic",
        "html" | "htm" => "text-html-symbolic",
        "css" | "scss" | "sass" => "text-css-symbolic",
        "xml" => "text-xml-symbolic",
        "md" | "markdown" => "text-x-markdown-symbolic",
        "sh" | "bash" | "zsh" => "text-x-script-symbolic",
        "sql" => "text-x-sql-symbolic",
        _ => "text-x-generic-symbolic",
    }
}

impl Sidebar {
    pub fn new() -> Self {
        glib::Object::new()
    }

    fn setup_ui(&self) {
        self.set_orientation(gtk4::Orientation::Vertical);
        self.set_width_request(200);

        let header_box = gtk4::Box::new(gtk4::Orientation::Horizontal, 4);
        header_box.set_margin_start(8);
        header_box.set_margin_end(8);
        header_box.set_margin_top(8);
        header_box.set_margin_bottom(4);

        let folder_btn = gtk4::Button::from_icon_name("folder-open-symbolic");
        folder_btn.set_tooltip_text(Some("Open Folder"));
        folder_btn.add_css_class("flat");

        let refresh_btn = gtk4::Button::from_icon_name("view-refresh-symbolic");
        refresh_btn.set_tooltip_text(Some("Refresh"));
        refresh_btn.add_css_class("flat");

        header_box.append(&folder_btn);
        header_box.append(&refresh_btn);

        self.append(&header_box);

        let scrolled = gtk4::ScrolledWindow::new();
        scrolled.set_vexpand(true);
        scrolled.set_policy(gtk4::PolicyType::Automatic, gtk4::PolicyType::Automatic);

        let list_view = self.create_list_view();
        scrolled.set_child(Some(&list_view));

        self.append(&scrolled);

        self.imp().list_view.replace(Some(list_view));
        self.imp().folder_btn.replace(Some(folder_btn));
        self.imp().refresh_btn.replace(Some(refresh_btn));

        self.connect_signals();
    }

    /// Build the file tree: a TreeListModel over the project root, shown in a
    /// ListView whose rows are TreeExpanders. Directory contents are listed
    /// the first time GTK asks for them (to draw an expander or to expand).
    fn create_list_view(&self) -> gtk4::ListView {
        let root_store = gio::ListStore::new::<FileNode>();

        let tree_model = gtk4::TreeListModel::new(root_store.clone(), false, false, |item| {
            let node = item.downcast_ref::<FileNode>()?;
            node.is_dir()
                .then(|| node.children().upcast::<gio::ListModel>())
        });

        let selection = gtk4::SingleSelection::new(Some(tree_model.clone()));

        let factory = gtk4::SignalListItemFactory::new();
        install_git_css();
        factory.connect_setup(|_, obj| {
            let Some(item) = obj.downcast_ref::<gtk4::ListItem>() else { return };

            let row_box = gtk4::Box::new(gtk4::Orientation::Horizontal, 6);
            let icon = gtk4::Image::new();
            let label = gtk4::Label::new(None);
            label.set_xalign(0.0);
            label.set_hexpand(true);
            label.set_ellipsize(pango::EllipsizeMode::End);
            // The file's Git status, as a letter.
            let letter = gtk4::Label::new(None);
            letter.set_margin_end(6);
            letter.add_css_class("caption");
            row_box.append(&icon);
            row_box.append(&label);
            row_box.append(&letter);

            let expander = gtk4::TreeExpander::new();
            expander.set_child(Some(&row_box));
            item.set_child(Some(&expander));
        });
        let shown: Shown = Rc::default();
        let git_status: Rc<RefCell<Option<Status>>> = Rc::default();
        let (bound, status) = (shown.clone(), git_status.clone());
        factory.connect_bind(move |_, obj| {
            let Some(item) = obj.downcast_ref::<gtk4::ListItem>() else { return };
            let Some(expander) = item.child().and_downcast::<gtk4::TreeExpander>() else { return };
            let Some(row) = item.item().and_downcast::<gtk4::TreeListRow>() else { return };
            let Some(node) = row.item().and_downcast::<FileNode>() else { return };

            expander.set_list_row(Some(&row));

            let Some(row_box) = expander.child() else { return };
            let Some(icon) = row_box.first_child().and_downcast::<gtk4::Image>() else { return };
            let Some(label) = icon.next_sibling().and_downcast::<gtk4::Label>() else { return };
            let Some(letter) = label.next_sibling().and_downcast::<gtk4::Label>() else { return };

            let path = node.path();
            icon.set_icon_name(Some(if node.is_dir() {
                "folder-symbolic"
            } else {
                file_icon(&path)
            }));
            label.set_text(&node.name());
            show_status(&label, &letter, status.borrow().as_ref().and_then(|s| s.of(&path)));
            let mut bound = bound.borrow_mut();
            bound.retain(|(l, _, _)| l.upgrade().is_some_and(|l| l != label));
            bound.push((label.downgrade(), letter.downgrade(), path));
        });
        let bound = shown.clone();
        factory.connect_unbind(move |_, obj| {
            let Some(item) = obj.downcast_ref::<gtk4::ListItem>() else { return };
            if let Some(expander) = item.child().and_downcast::<gtk4::TreeExpander>() {
                let label = expander.child().and_then(|b| b.first_child()).and_then(|i| i.next_sibling());
                if let Some(label) = label {
                    bound.borrow_mut().retain(|(l, _, _)| l.upgrade().is_some_and(|l| l.upcast_ref::<gtk4::Widget>() != &label));
                }
                expander.set_list_row(None);
            }
        });
        self.imp().shown.replace(shown);
        self.imp().git_status.replace(git_status);

        let list_view = gtk4::ListView::new(Some(selection), Some(factory));

        self.imp().root_store.replace(Some(root_store));
        self.imp().tree_model.replace(Some(tree_model));

        list_view
    }

    fn connect_signals(&self) {
        if let Some(folder_btn) = self.imp().folder_btn.borrow().as_ref() {
            let sidebar = self.clone();
            folder_btn.connect_clicked(move |_| {
                sidebar.show_folder_chooser();
            });
        }

        if let Some(refresh_btn) = self.imp().refresh_btn.borrow().as_ref() {
            let sidebar = self.clone();
            refresh_btn.connect_clicked(move |_| {
                sidebar.refresh();
            });
        }

        if let Some(list_view) = self.imp().list_view.borrow().as_ref() {
            let sidebar = self.clone();
            list_view.connect_activate(move |view, position| {
                let Some(row) = view
                    .model()
                    .and_then(|m| m.item(position))
                    .and_downcast::<gtk4::TreeListRow>()
                else {
                    return;
                };
                let Some(node) = row.item().and_downcast::<FileNode>() else { return };

                if node.is_dir() {
                    // Activating a folder (double-click or Enter) toggles it.
                    row.set_expanded(!row.is_expanded());
                } else if let Some(callback) = sidebar.imp().file_activated_callback.borrow().as_ref() {
                    callback(node.path());
                }
            });
        }
    }

    fn show_folder_chooser(&self) {
        let dialog = gtk4::FileDialog::builder()
            .title("Open Folder")
            .modal(true)
            .build();

        crate::ui::file_dialogs::before();
        let sidebar = self.clone();
        dialog.select_folder(
            gtk4::Window::NONE,
            gio::Cancellable::NONE,
            move |result| {
                crate::ui::file_dialogs::after(None);
                if let Ok(folder) = result {
                    if let Some(path) = folder.path() {
                        sidebar.set_root_path(&path);
                    }
                }
            },
        );
    }

    pub fn set_root_path(&self, path: &Path) {
        self.imp().root_path.replace(Some(path.to_path_buf()));
        if let Some(callback) = self.imp().root_changed_callback.borrow().as_ref() {
            callback(path.to_path_buf());
        }

        if let Some(root_store) = self.imp().root_store.borrow().as_ref() {
            root_store.remove_all();
            root_store.append(&FileNode::new(path.to_path_buf(), true));
        }

        // Show the project's top level straight away.
        if let Some(tree_model) = self.imp().tree_model.borrow().as_ref() {
            if let Some(row) = tree_model.row(0) {
                row.set_expanded(true);
            }
        }
    }

    pub fn refresh(&self) {
        // Take the path out before calling set_root_path, which replaces it. A
        // borrow in the `if let` itself would live for the whole block and make
        // that replace panic with "already borrowed".
        let path = self.imp().root_path.borrow().clone();
        if let Some(path) = path {
            self.set_root_path(&path);
        }
    }

    /// Show the files' Git status (or none, outside a checkout).
    pub fn set_git_status(&self, status: Option<Status>) {
        let shared = self.imp().git_status.borrow().clone();
        shared.replace(status);
        let status = shared.borrow();
        let shown = self.imp().shown.borrow().clone();
        shown.borrow_mut().retain(|(name, letter, path)| match (name.upgrade(), letter.upgrade()) {
            (Some(name), Some(letter)) => {
                show_status(&name, &letter, status.as_ref().and_then(|s| s.of(path)));
                true
            }
            _ => false,
        });
    }

    /// The Git letter shown beside `path`, and whether its name is coloured,
    /// for tests.
    #[cfg(test)]
    pub(crate) fn shown_status(&self, path: &Path) -> Option<(String, bool)> {
        let shown = self.imp().shown.borrow().clone();
        let shown = shown.borrow();
        shown.iter().find(|(_, _, p)| p == path).and_then(|(name, letter, _)| {
            let (name, letter) = (name.upgrade()?, letter.upgrade()?);
            Some((letter.text().to_string(), name.css_classes().iter().any(|c| c.starts_with("git-"))))
        })
    }

    pub fn current_directory(&self) -> Option<PathBuf> {
        self.imp().root_path.borrow().clone()
    }

    /// Be told when another folder is shown (or the same one refreshed).
    pub fn connect_root_changed<F: Fn(PathBuf) + 'static>(&self, callback: F) {
        self.imp().root_changed_callback.replace(Some(Box::new(callback)));
    }

    pub fn connect_file_activated<F: Fn(PathBuf) + 'static>(&self, callback: F) {
        self.imp().file_activated_callback.replace(Some(Box::new(callback)));
    }

    #[cfg(test)]
    pub(crate) fn tree_model(&self) -> Option<gtk4::TreeListModel> {
        self.imp().tree_model.borrow().clone()
    }

    #[cfg(test)]
    pub(crate) fn list_view(&self) -> Option<gtk4::ListView> {
        self.imp().list_view.borrow().clone()
    }
}

impl Default for Sidebar {
    fn default() -> Self {
        Self::new()
    }
}

glib::wrapper! {
    /// One file or directory in the sidebar tree.
    pub struct FileNode(ObjectSubclass<node_imp::FileNode>);
}

impl FileNode {
    pub fn new(path: PathBuf, is_dir: bool) -> Self {
        let node: Self = glib::Object::new();
        node.imp().path.replace(path);
        node.imp().is_dir.set(is_dir);
        node
    }

    pub fn path(&self) -> PathBuf {
        self.imp().path.borrow().clone()
    }

    pub fn is_dir(&self) -> bool {
        self.imp().is_dir.get()
    }

    pub fn name(&self) -> String {
        let path = self.imp().path.borrow();
        path.file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_else(|| path.to_string_lossy().to_string())
    }

    /// This directory's contents, read on first use and then cached for the
    /// node's lifetime. GTK may ask several times (to decide whether to draw an
    /// expander, then again to expand), so the cache avoids re-reading the
    /// directory. Refreshing the sidebar builds fresh nodes.
    pub fn children(&self) -> gio::ListStore {
        if let Some(children) = self.imp().children.borrow().as_ref() {
            return children.clone();
        }

        let store = gio::ListStore::new::<FileNode>();
        let nodes: Vec<FileNode> = list_dir(&self.path())
            .into_iter()
            .map(|(path, is_dir)| FileNode::new(path, is_dir))
            .collect();
        store.extend_from_slice(&nodes);

        self.imp().children.replace(Some(store.clone()));
        store
    }
}

mod node_imp {
    use super::*;
    use glib::subclass::prelude::*;
    use std::cell::Cell;

    #[derive(Default)]
    pub struct FileNode {
        pub path: RefCell<PathBuf>,
        pub is_dir: Cell<bool>,
        pub children: RefCell<Option<gio::ListStore>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for FileNode {
        const NAME: &'static str = "IndiEditFileNode";
        type Type = super::FileNode;
    }

    impl ObjectImpl for FileNode {}
}

mod imp {
    use super::*;
    use glib::subclass::prelude::*;
    use gtk4::subclass::prelude::*;

    #[derive(Default)]
    pub struct Sidebar {
        pub list_view: RefCell<Option<gtk4::ListView>>,
        pub root_store: RefCell<Option<gio::ListStore>>,
        pub tree_model: RefCell<Option<gtk4::TreeListModel>>,
        pub root_path: RefCell<Option<PathBuf>>,
        pub folder_btn: RefCell<Option<gtk4::Button>>,
        pub refresh_btn: RefCell<Option<gtk4::Button>>,
        pub file_activated_callback: RefCell<Option<Box<dyn Fn(PathBuf)>>>,
        pub root_changed_callback: RefCell<Option<Box<dyn Fn(PathBuf)>>>,
        /// Rows on screen, and the Git status they show.
        pub shown: RefCell<Shown>,
        pub git_status: RefCell<Rc<RefCell<Option<Status>>>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for Sidebar {
        const NAME: &'static str = "IndiEditSidebar";
        type Type = super::Sidebar;
        type ParentType = gtk4::Box;
    }

    impl ObjectImpl for Sidebar {
        fn constructed(&self) {
            self.parent_constructed();
            self.obj().setup_ui();
        }
    }

    impl WidgetImpl for Sidebar {}
    impl BoxImpl for Sidebar {}
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::test_support::TempTree;

    #[test]
    fn list_dir_orders_dirs_first_and_skips_hidden() {
        let tree = TempTree::new(&["b.txt", "a.txt", "zdir/x.rs", "adir/y.rs", ".hidden", ".git/config"]);
        let names: Vec<(String, bool)> = list_dir(tree.path())
            .into_iter()
            .map(|(p, d)| (p.file_name().unwrap().to_string_lossy().to_string(), d))
            .collect();
        assert_eq!(
            names,
            vec![
                ("adir".to_string(), true),
                ("zdir".to_string(), true),
                ("a.txt".to_string(), false),
                ("b.txt".to_string(), false),
            ]
        );
    }

    #[test]
    fn list_dir_of_missing_directory_is_empty() {
        assert!(list_dir(Path::new("/definitely/not/a/real/dir")).is_empty());
    }

    #[test]
    fn file_icons() {
        assert_eq!(file_icon(Path::new("main.rs")), "text-x-rust-symbolic");
        assert_eq!(file_icon(Path::new("README.MD")), "text-x-markdown-symbolic");
        assert_eq!(file_icon(Path::new("Makefile")), "text-x-generic-symbolic");
    }
}
