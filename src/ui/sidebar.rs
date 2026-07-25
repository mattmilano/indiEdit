// This module still uses GTK's TreeView/ListStore widgets, deprecated in
// GTK 4.10 in favour of ListView/ColumnView. They remain functional; porting
// them is tracked as separate work, so allow the deprecation warnings here
// rather than let them drown out the rest of the build output.
#![allow(deprecated)]

use glib::subclass::prelude::ObjectSubclassIsExt;
use gtk4::prelude::*;
use gtk4::{gio, glib};
use std::cell::RefCell;
use std::path::{Path, PathBuf};

glib::wrapper! {
    pub struct Sidebar(ObjectSubclass<imp::Sidebar>)
        @extends gtk4::Box, gtk4::Widget,
        @implements gtk4::Accessible, gtk4::Buildable, gtk4::Orientable;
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

        let tree_view = self.create_tree_view();
        scrolled.set_child(Some(&tree_view));

        self.append(&scrolled);

        self.imp().tree_view.replace(Some(tree_view));
        self.imp().folder_btn.replace(Some(folder_btn.clone()));
        self.imp().refresh_btn.replace(Some(refresh_btn.clone()));

        self.connect_signals();
    }

    fn create_tree_view(&self) -> gtk4::TreeView {
        let store = gtk4::TreeStore::new(&[
            glib::Type::STRING,
            glib::Type::STRING,
            glib::Type::BOOL,
        ]);

        let tree_view = gtk4::TreeView::new();
        tree_view.set_model(Some(&store));
        tree_view.set_headers_visible(false);
        tree_view.set_enable_tree_lines(true);

        let column = gtk4::TreeViewColumn::new();

        let icon_renderer = gtk4::CellRendererPixbuf::new();
        column.pack_start(&icon_renderer, false);
        column.add_attribute(&icon_renderer, "icon-name", 1);

        let text_renderer = gtk4::CellRendererText::new();
        column.pack_start(&text_renderer, true);
        column.add_attribute(&text_renderer, "text", 0);

        tree_view.append_column(&column);

        self.imp().tree_store.replace(Some(store));

        tree_view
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

        if let Some(tree_view) = self.imp().tree_view.borrow().as_ref() {
            let sidebar = self.clone();
            tree_view.connect_row_activated(move |view, path, _| {
                if let Some(model) = view.model() {
                    if let Some(iter) = model.iter(path) {
                        let is_dir: bool = model.get_value(&iter, 2).get().unwrap_or(false);
                        if !is_dir {
                            let file_path = sidebar.get_full_path(&model, &iter);
                            if let Some(callback) = sidebar.imp().file_activated_callback.borrow().as_ref() {
                                callback(file_path);
                            }
                        }
                    }
                }
            });

            let sidebar = self.clone();
            tree_view.connect_row_expanded(move |_view, iter, _| {
                if let Some(store) = sidebar.imp().tree_store.borrow().as_ref() {
                    let file_path = sidebar.get_full_path_from_store(store, iter);
                    sidebar.populate_children(store, iter, &file_path);
                }
            });
        }
    }

    fn show_folder_chooser(&self) {
        let dialog = gtk4::FileDialog::builder()
            .title("Open Folder")
            .modal(true)
            .build();

        let sidebar = self.clone();
        dialog.select_folder(
            gtk4::Window::NONE,
            gio::Cancellable::NONE,
            move |result| {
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

        if let Some(store) = self.imp().tree_store.borrow().as_ref() {
            store.clear();

            let name = path.file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("Project");

            let iter = store.append(None);
            store.set(&iter, &[
                (0, &name.to_value()),
                (1, &"folder-symbolic".to_value()),
                (2, &true.to_value()),
            ]);

            self.populate_children(store, &iter, path);

            if let Some(tree_view) = self.imp().tree_view.borrow().as_ref() {
                let path = gtk4::TreePath::from_indices(&[0]);
                tree_view.expand_row(&path, false);
            }
        }
    }

    fn populate_children(&self, store: &gtk4::TreeStore, parent: &gtk4::TreeIter, path: &Path) {
        if let Some(child) = store.iter_children(Some(parent)) {
            let first_name: String = store.get_value(&child, 0).get().unwrap_or_default();
            if first_name.is_empty() {
                store.remove(&child);
            } else {
                return;
            }
        }

        let mut entries: Vec<_> = match std::fs::read_dir(path) {
            Ok(entries) => entries.filter_map(|e| e.ok()).collect(),
            Err(_) => return,
        };

        entries.sort_by(|a, b| {
            let a_is_dir = a.path().is_dir();
            let b_is_dir = b.path().is_dir();
            match (a_is_dir, b_is_dir) {
                (true, false) => std::cmp::Ordering::Less,
                (false, true) => std::cmp::Ordering::Greater,
                _ => a.file_name().cmp(&b.file_name()),
            }
        });

        for entry in entries {
            let entry_path = entry.path();
            let name = entry.file_name().to_string_lossy().to_string();

            if name.starts_with('.') {
                continue;
            }

            let is_dir = entry_path.is_dir();
            let icon = if is_dir {
                "folder-symbolic"
            } else {
                self.get_file_icon(&entry_path)
            };

            let iter = store.append(Some(parent));
            store.set(&iter, &[
                (0, &name.to_value()),
                (1, &icon.to_value()),
                (2, &is_dir.to_value()),
            ]);

            if is_dir {
                let placeholder = store.append(Some(&iter));
                store.set(&placeholder, &[
                    (0, &"".to_value()),
                    (1, &"".to_value()),
                    (2, &false.to_value()),
                ]);
            }
        }
    }

    fn get_file_icon(&self, path: &Path) -> &'static str {
        let ext = path.extension()
            .and_then(|e| e.to_str())
            .unwrap_or("");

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
            "json" => "text-x-generic-symbolic",
            "xml" => "text-xml-symbolic",
            "md" | "markdown" => "text-x-markdown-symbolic",
            "sh" | "bash" | "zsh" => "text-x-script-symbolic",
            "sql" => "text-x-sql-symbolic",
            "toml" | "yaml" | "yml" => "text-x-generic-symbolic",
            "txt" => "text-x-generic-symbolic",
            _ => "text-x-generic-symbolic",
        }
    }

    fn get_full_path(&self, model: &gtk4::TreeModel, iter: &gtk4::TreeIter) -> PathBuf {
        let mut parts = Vec::new();
        let mut current = iter.clone();

        loop {
            let name: String = model.get_value(&current, 0).get().unwrap_or_default();
            parts.push(name);

            if let Some(parent) = model.iter_parent(&current) {
                current = parent;
            } else {
                break;
            }
        }

        parts.reverse();

        if let Some(root) = self.imp().root_path.borrow().as_ref() {
            let mut path = root.parent().unwrap_or(root).to_path_buf();
            for part in parts {
                path = path.join(part);
            }
            path
        } else {
            PathBuf::from(parts.join("/"))
        }
    }

    fn get_full_path_from_store(&self, store: &gtk4::TreeStore, iter: &gtk4::TreeIter) -> PathBuf {
        self.get_full_path(&store.clone().upcast::<gtk4::TreeModel>(), iter)
    }

    pub fn refresh(&self) {
        if let Some(path) = self.imp().root_path.borrow().clone() {
            self.set_root_path(&path);
        }
    }

    pub fn current_directory(&self) -> Option<PathBuf> {
        self.imp().root_path.borrow().clone()
    }

    pub fn connect_file_activated<F: Fn(PathBuf) + 'static>(&self, callback: F) {
        self.imp().file_activated_callback.replace(Some(Box::new(callback)));
    }
}

impl Default for Sidebar {
    fn default() -> Self {
        Self::new()
    }
}

mod imp {
    use super::*;
    use glib::subclass::prelude::*;
    use gtk4::subclass::prelude::*;

    pub struct Sidebar {
        pub tree_view: RefCell<Option<gtk4::TreeView>>,
        pub tree_store: RefCell<Option<gtk4::TreeStore>>,
        pub root_path: RefCell<Option<PathBuf>>,
        pub folder_btn: RefCell<Option<gtk4::Button>>,
        pub refresh_btn: RefCell<Option<gtk4::Button>>,
        pub file_activated_callback: RefCell<Option<Box<dyn Fn(PathBuf)>>>,
    }

    impl Default for Sidebar {
        fn default() -> Self {
            Self {
                tree_view: RefCell::new(None),
                tree_store: RefCell::new(None),
                root_path: RefCell::new(None),
                folder_btn: RefCell::new(None),
                refresh_btn: RefCell::new(None),
                file_activated_callback: RefCell::new(None),
            }
        }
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
