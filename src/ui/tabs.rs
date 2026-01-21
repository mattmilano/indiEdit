use crate::config::Settings;
use crate::editor::EditorView;
use crate::utils::WidgetMarginExt;
use glib::subclass::prelude::ObjectSubclassIsExt;
use gtk4::prelude::*;
use gtk4::{gio, glib};
use std::cell::RefCell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;

glib::wrapper! {
    pub struct TabView(ObjectSubclass<imp::TabView>)
        @extends gtk4::Box, gtk4::Widget,
        @implements gtk4::Accessible, gtk4::Buildable, gtk4::Orientable;
}

impl TabView {
    pub fn new(settings: &Settings) -> Self {
        let obj: Self = glib::Object::new();
        obj.imp().settings.replace(settings.clone());
        obj
    }

    fn setup_ui(&self) {
        self.set_orientation(gtk4::Orientation::Vertical);

        let paned = gtk4::Paned::new(gtk4::Orientation::Horizontal);
        paned.set_vexpand(true);
        self.append(&paned);

        let notebook = self.create_notebook();
        paned.set_start_child(Some(&notebook));

        self.imp().main_paned.replace(Some(paned));
        self.imp().primary_notebook.replace(Some(notebook));
    }

    fn create_notebook(&self) -> gtk4::Notebook {
        let notebook = gtk4::Notebook::new();
        notebook.set_scrollable(true);
        notebook.set_show_border(false);
        notebook.set_vexpand(true);
        notebook.popup_enable();

        notebook.connect_switch_page(glib::clone!(
            #[weak(rename_to = tab_view)]
            self,
            move |_, page, _| {
                if let Some(editor) = page.downcast_ref::<EditorView>() {
                    tab_view.update_active_editor(editor);
                }
            }
        ));

        notebook
    }

    fn create_tab_label(&self, title: &str, page: &gtk4::Widget) -> gtk4::Box {
        let label_box = gtk4::Box::new(gtk4::Orientation::Horizontal, 6);
        label_box.set_margin_start(4);
        label_box.set_margin_end(4);

        let label = gtk4::Label::new(Some(title));
        label.set_ellipsize(pango::EllipsizeMode::End);
        label.set_max_width_chars(25);
        label.set_width_chars(8);  // Minimum width to ensure filename is visible
        label.set_hexpand(false);
        label.set_tooltip_text(Some(title));

        let close_btn = gtk4::Button::from_icon_name("window-close-symbolic");
        close_btn.add_css_class("flat");
        close_btn.add_css_class("circular");
        close_btn.set_valign(gtk4::Align::Center);

        let page_weak = page.downgrade();
        let tab_view = self.clone();
        close_btn.connect_clicked(move |_| {
            if let Some(page) = page_weak.upgrade() {
                tab_view.close_tab(&page);
            }
        });

        label_box.append(&label);
        label_box.append(&close_btn);

        label_box
    }

    pub fn add_new_file(&self) {
        let settings = self.imp().settings.borrow().clone();
        let editor = EditorView::new(&settings);

        let counter = {
            let mut c = self.imp().untitled_counter.borrow_mut();
            *c += 1;
            *c
        };

        let title = format!("Untitled {}", counter);
        self.add_tab(&title, editor, None);
    }

    pub fn open_file(&self, path: &Path) {
        if let Some(existing) = self.find_tab_by_path(path) {
            if let Some(notebook) = self.imp().primary_notebook.borrow().as_ref() {
                let page_num = notebook.page_num(&existing);
                notebook.set_current_page(page_num);
            }
            return;
        }

        let settings = self.imp().settings.borrow().clone();
        let editor = EditorView::new(&settings);

        if let Err(e) = editor.load_file(path) {
            log::error!("Failed to load file: {}", e);
            self.show_error(&format!("Failed to open file: {}", e));
            return;
        }

        let title = path.file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("Unknown");

        self.add_tab(title, editor, Some(path.to_path_buf()));
    }

    fn add_tab(&self, title: &str, editor: EditorView, path: Option<PathBuf>) {
        if let Some(notebook) = self.imp().primary_notebook.borrow().as_ref() {
            let label = self.create_tab_label(title, editor.upcast_ref());
            let menu_label = gtk4::Label::new(Some(title));

            let page_num = notebook.append_page_menu(&editor, Some(&label), Some(&menu_label));
            notebook.set_tab_reorderable(&editor, true);
            notebook.set_current_page(Some(page_num));

            if let Some(p) = path {
                self.imp().file_paths.borrow_mut().insert(
                    editor.clone().upcast::<gtk4::Widget>(),
                    p,
                );
            }

            self.imp().editors.borrow_mut().push(editor.clone());

            let tab_view = self.clone();
            editor.connect_modified_changed(move |modified| {
                tab_view.update_tab_title_modified(modified);
            });
        }
    }

    fn find_tab_by_path(&self, path: &Path) -> Option<gtk4::Widget> {
        let paths = self.imp().file_paths.borrow();
        for (widget, p) in paths.iter() {
            if p == path {
                return Some(widget.clone());
            }
        }
        None
    }

    pub fn focus_file(&self, path: &Path) {
        if let Some(widget) = self.find_tab_by_path(path) {
            if let Some(notebook) = self.imp().primary_notebook.borrow().as_ref() {
                let page_num = notebook.page_num(&widget);
                notebook.set_current_page(page_num);
            }
        }
    }

    pub fn save_file(&self, path: &Path) {
        if let Some(editor) = self.current_editor() {
            if let Err(e) = editor.save_file(path) {
                log::error!("Failed to save file: {}", e);
                self.show_error(&format!("Failed to save file: {}", e));
            }
        }
    }

    pub fn save_file_as(&self, path: &Path) {
        if let Some(editor) = self.current_editor() {
            if let Err(e) = editor.save_file(path) {
                log::error!("Failed to save file: {}", e);
                self.show_error(&format!("Failed to save file: {}", e));
                return;
            }

            if let Some(notebook) = self.imp().primary_notebook.borrow().as_ref() {
                let current = notebook.current_page();
                if let Some(page) = current.and_then(|n| notebook.nth_page(Some(n))) {
                    self.imp().file_paths.borrow_mut().remove(&page);
                    self.imp().file_paths.borrow_mut().insert(page.clone(), path.to_path_buf());

                    let title = path.file_name()
                        .and_then(|n| n.to_str())
                        .unwrap_or("Unknown");
                    let label = self.create_tab_label(title, &page);
                    notebook.set_tab_label(&page, Some(&label));
                }
            }
        }
    }

    fn close_tab(&self, page: &gtk4::Widget) {
        if let Some(editor) = page.downcast_ref::<EditorView>() {
            if editor.is_modified() {
                self.confirm_close(page);
                return;
            }
        }

        self.remove_tab(page);
    }

    fn confirm_close(&self, page: &gtk4::Widget) {
        let dialog = gtk4::Window::builder()
            .title("Save Changes?")
            .modal(true)
            .resizable(false)
            .default_width(400)
            .build();

        // Try to set transient parent for proper centering
        if let Some(root) = self.root() {
            if let Some(window) = root.downcast_ref::<gtk4::Window>() {
                dialog.set_transient_for(Some(window));
            }
        }

        let content = gtk4::Box::new(gtk4::Orientation::Vertical, 12);
        content.set_margin_all(16);

        let label = gtk4::Label::new(Some("The document has been modified. Do you want to save your changes?"));
        label.set_wrap(true);
        content.append(&label);

        let button_box = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
        button_box.set_halign(gtk4::Align::End);

        let discard_btn = gtk4::Button::with_label("Discard");
        discard_btn.add_css_class("destructive-action");

        let cancel_btn = gtk4::Button::with_label("Cancel");

        let save_btn = gtk4::Button::with_label("Save");
        save_btn.add_css_class("suggested-action");

        button_box.append(&discard_btn);
        button_box.append(&cancel_btn);
        button_box.append(&save_btn);
        content.append(&button_box);

        dialog.set_child(Some(&content));

        let page_for_save = page.clone();
        let page_for_discard = page.clone();

        let tab_view = self.clone();
        let dlg = dialog.clone();
        save_btn.connect_clicked(move |_| {
            if let Some(path) = tab_view.imp().file_paths.borrow().get(&page_for_save) {
                if let Some(editor) = page_for_save.downcast_ref::<EditorView>() {
                    let _ = editor.save_file(path);
                }
            }
            tab_view.remove_tab(&page_for_save);
            dlg.close();
        });

        let tab_view = self.clone();
        let dlg = dialog.clone();
        discard_btn.connect_clicked(move |_| {
            tab_view.remove_tab(&page_for_discard);
            dlg.close();
        });

        let dlg = dialog.clone();
        cancel_btn.connect_clicked(move |_| {
            dlg.close();
        });

        dialog.present();
    }

    fn remove_tab(&self, page: &gtk4::Widget) {
        if let Some(notebook) = self.imp().primary_notebook.borrow().as_ref() {
            let page_num = notebook.page_num(page);
            if page_num.is_some() {
                notebook.remove_page(page_num);
            }
        }

        self.imp().file_paths.borrow_mut().remove(page);

        if let Some(editor) = page.downcast_ref::<EditorView>() {
            self.imp().editors.borrow_mut().retain(|e| e != editor);
        }
    }

    pub fn close_current_tab(&self) {
        if let Some(notebook) = self.imp().primary_notebook.borrow().as_ref() {
            if let Some(page_num) = notebook.current_page() {
                if let Some(page) = notebook.nth_page(Some(page_num)) {
                    self.close_tab(&page);
                }
            }
        }
    }

    pub fn next_tab(&self) {
        if let Some(notebook) = self.imp().primary_notebook.borrow().as_ref() {
            let current = notebook.current_page().unwrap_or(0) as i32;
            let n_pages = notebook.n_pages() as i32;
            let next = (current + 1) % n_pages;
            notebook.set_current_page(Some(next as u32));
        }
    }

    pub fn prev_tab(&self) {
        if let Some(notebook) = self.imp().primary_notebook.borrow().as_ref() {
            let current = notebook.current_page().unwrap_or(0) as i32;
            let n_pages = notebook.n_pages() as i32;
            let prev = if current == 0 { n_pages - 1 } else { current - 1 };
            notebook.set_current_page(Some(prev as u32));
        }
    }

    pub fn split(&self, orientation: gtk4::Orientation) {
        if let Some(paned) = self.imp().main_paned.borrow().as_ref() {
            if self.imp().secondary_notebook.borrow().is_some() {
                // If already split, just change orientation
                paned.set_orientation(orientation);
                return;
            }

            paned.set_orientation(orientation);

            let notebook = self.create_notebook();
            paned.set_end_child(Some(&notebook));
            paned.set_position(paned.allocated_width() / 2);

            self.imp().secondary_notebook.replace(Some(notebook));
        }
    }

    pub fn unsplit(&self) {
        // Move all tabs from secondary to primary, then remove secondary
        let secondary = self.imp().secondary_notebook.borrow_mut().take();
        if let Some(secondary_notebook) = secondary {
            let primary = self.imp().primary_notebook.borrow();
            if let Some(primary_notebook) = primary.as_ref() {
                // Move all tabs from secondary to primary
                while secondary_notebook.n_pages() > 0 {
                    if let Some(page) = secondary_notebook.nth_page(Some(0)) {
                        let label = secondary_notebook.tab_label(&page);
                        secondary_notebook.detach_tab(&page);
                        primary_notebook.append_page(&page, label.as_ref());
                    }
                }
            }
            drop(primary);

            // Remove secondary from paned
            if let Some(paned) = self.imp().main_paned.borrow().as_ref() {
                paned.set_end_child(None::<&gtk4::Widget>);
            }
        }
    }

    pub fn is_split(&self) -> bool {
        self.imp().secondary_notebook.borrow().is_some()
    }

    pub fn focus_other_pane(&self) {
        let secondary = self.imp().secondary_notebook.borrow();
        if secondary.is_none() {
            return;
        }

        let primary = self.imp().primary_notebook.borrow();
        let primary_ref = primary.as_ref();
        let secondary_ref = secondary.as_ref();

        if let (Some(primary_nb), Some(secondary_nb)) = (primary_ref, secondary_ref) {
            // Check which notebook currently has focus
            let primary_has_focus = primary_nb.has_focus() ||
                primary_nb.current_page()
                    .and_then(|n| primary_nb.nth_page(Some(n)))
                    .map(|page| page.has_focus() || page.is_ancestor(primary_nb))
                    .unwrap_or(false);

            if primary_has_focus {
                // Focus the secondary pane
                if let Some(page) = secondary_nb.current_page().and_then(|n| secondary_nb.nth_page(Some(n))) {
                    page.grab_focus();
                    if let Some(editor) = page.downcast_ref::<EditorView>() {
                        self.update_active_editor(editor);
                    }
                }
            } else {
                // Focus the primary pane
                if let Some(page) = primary_nb.current_page().and_then(|n| primary_nb.nth_page(Some(n))) {
                    page.grab_focus();
                    if let Some(editor) = page.downcast_ref::<EditorView>() {
                        self.update_active_editor(editor);
                    }
                }
            }
        }
    }

    pub fn move_tab_to_other_pane(&self) {
        let secondary = self.imp().secondary_notebook.borrow();
        if secondary.is_none() {
            return;
        }

        let primary = self.imp().primary_notebook.borrow();
        let primary_ref = primary.as_ref();
        let secondary_ref = secondary.as_ref();

        if let (Some(primary_nb), Some(secondary_nb)) = (primary_ref, secondary_ref) {
            // Determine which notebook has the current tab
            if let Some(page_num) = primary_nb.current_page() {
                if let Some(page) = primary_nb.nth_page(Some(page_num)) {
                    let label = primary_nb.tab_label(&page);
                    primary_nb.detach_tab(&page);
                    secondary_nb.append_page(&page, label.as_ref());
                    secondary_nb.set_current_page(Some(secondary_nb.n_pages() - 1));
                    page.grab_focus();
                }
            }
        }
    }

    pub fn current_editor(&self) -> Option<EditorView> {
        if let Some(notebook) = self.imp().primary_notebook.borrow().as_ref() {
            notebook.current_page()
                .and_then(|n| notebook.nth_page(Some(n)))
                .and_then(|page| page.downcast::<EditorView>().ok())
        } else {
            None
        }
    }

    pub fn current_file_path(&self) -> Option<PathBuf> {
        if let Some(notebook) = self.imp().primary_notebook.borrow().as_ref() {
            notebook.current_page()
                .and_then(|n| notebook.nth_page(Some(n)))
                .and_then(|page| self.imp().file_paths.borrow().get(&page).cloned())
        } else {
            None
        }
    }

    pub fn open_files(&self) -> Vec<(PathBuf, EditorView)> {
        let paths = self.imp().file_paths.borrow();
        let mut result = Vec::new();

        for (widget, path) in paths.iter() {
            if let Some(editor) = widget.downcast_ref::<EditorView>() {
                result.push((path.clone(), editor.clone()));
            }
        }

        result
    }

    pub fn update_font(&self, settings: &Settings) {
        for editor in self.imp().editors.borrow().iter() {
            editor.update_font(settings);
        }
    }

    pub fn update_settings(&self, settings: &Settings) {
        // Update stored settings so new tabs get the current settings
        self.imp().settings.replace(settings.clone());

        // Update all existing editors
        for editor in self.imp().editors.borrow().iter() {
            editor.update_settings(settings);
        }
    }

    fn update_active_editor(&self, editor: &EditorView) {
        self.imp().active_editor.replace(Some(editor.clone()));
    }

    fn update_tab_title_modified(&self, modified: bool) {
        if let Some(notebook) = self.imp().primary_notebook.borrow().as_ref() {
            if let Some(page_num) = notebook.current_page() {
                if let Some(page) = notebook.nth_page(Some(page_num)) {
                    if let Some(label_box) = notebook.tab_label(&page) {
                        if let Some(label_box) = label_box.downcast_ref::<gtk4::Box>() {
                            if let Some(label) = label_box.first_child() {
                                if let Some(label) = label.downcast_ref::<gtk4::Label>() {
                                    let current = label.text().to_string();
                                    let new_text = if modified && !current.ends_with(" •") {
                                        format!("{} •", current)
                                    } else if !modified && current.ends_with(" •") {
                                        current.trim_end_matches(" •").to_string()
                                    } else {
                                        current
                                    };
                                    label.set_text(&new_text);
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    pub fn show_goto_line_dialog(&self, parent: &impl IsA<gtk4::Window>) {
        let dialog = gtk4::Window::builder()
            .title("Go to Line")
            .modal(true)
            .resizable(false)
            .default_width(300)
            .transient_for(parent)
            .build();

        let content = gtk4::Box::new(gtk4::Orientation::Vertical, 12);
        content.set_margin_all(16);

        let entry = gtk4::Entry::new();
        entry.set_input_purpose(gtk4::InputPurpose::Digits);
        entry.set_placeholder_text(Some("Line number"));
        content.append(&entry);

        let button_box = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
        button_box.set_halign(gtk4::Align::End);

        let cancel_btn = gtk4::Button::with_label("Cancel");
        let go_btn = gtk4::Button::with_label("Go");
        go_btn.add_css_class("suggested-action");

        button_box.append(&cancel_btn);
        button_box.append(&go_btn);
        content.append(&button_box);

        dialog.set_child(Some(&content));

        let tab_view = self.clone();
        let dlg = dialog.clone();
        let entry_clone = entry.clone();
        go_btn.connect_clicked(move |_| {
            if let Ok(line) = entry_clone.text().parse::<i32>() {
                if let Some(editor) = tab_view.current_editor() {
                    editor.goto_line(line);
                }
            }
            dlg.close();
        });

        let dlg = dialog.clone();
        cancel_btn.connect_clicked(move |_| {
            dlg.close();
        });

        let tab_view = self.clone();
        let dlg = dialog.clone();
        entry.connect_activate(move |e| {
            if let Ok(line) = e.text().parse::<i32>() {
                if let Some(editor) = tab_view.current_editor() {
                    editor.goto_line(line);
                }
            }
            dlg.close();
        });

        dialog.present();
    }

    fn show_error(&self, message: &str) {
        log::error!("{}", message);
    }
}

mod imp {
    use super::*;
    use glib::subclass::prelude::*;
    use gtk4::subclass::prelude::*;

    pub struct TabView {
        pub settings: RefCell<Settings>,
        pub main_paned: RefCell<Option<gtk4::Paned>>,
        pub primary_notebook: RefCell<Option<gtk4::Notebook>>,
        pub secondary_notebook: RefCell<Option<gtk4::Notebook>>,
        pub file_paths: RefCell<HashMap<gtk4::Widget, PathBuf>>,
        pub editors: RefCell<Vec<EditorView>>,
        pub active_editor: RefCell<Option<EditorView>>,
        pub untitled_counter: RefCell<u32>,
    }

    impl Default for TabView {
        fn default() -> Self {
            Self {
                settings: RefCell::new(Settings::default()),
                main_paned: RefCell::new(None),
                primary_notebook: RefCell::new(None),
                secondary_notebook: RefCell::new(None),
                file_paths: RefCell::new(HashMap::new()),
                editors: RefCell::new(Vec::new()),
                active_editor: RefCell::new(None),
                untitled_counter: RefCell::new(0),
            }
        }
    }

    #[glib::object_subclass]
    impl ObjectSubclass for TabView {
        const NAME: &'static str = "IndiTextTabView";
        type Type = super::TabView;
        type ParentType = gtk4::Box;
    }

    impl ObjectImpl for TabView {
        fn constructed(&self) {
            self.parent_constructed();
            self.obj().setup_ui();
        }
    }

    impl WidgetImpl for TabView {}
    impl BoxImpl for TabView {}
}
