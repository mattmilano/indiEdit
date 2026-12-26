use crate::config::Settings;
use crate::editor::EditorView;
use crate::utils::WidgetMarginExt;
use glib::subclass::prelude::ObjectSubclassIsExt;
use gtk4::prelude::*;
use gtk4::glib;
use gtk4::gio;
use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};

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
        // Neither side can be made narrower than it needs.
        paned.set_shrink_start_child(false);
        paned.set_shrink_end_child(false);

        self.imp().main_paned.replace(Some(paned));
        self.imp().primary_notebook.replace(Some(notebook));
    }

    fn create_notebook(&self) -> gtk4::Notebook {
        let notebook = gtk4::Notebook::new();
        notebook.set_scrollable(true);
        notebook.set_show_border(false);
        notebook.set_vexpand(true);
        notebook.popup_enable();
        // No tabs in focus mode.
        notebook.set_show_tabs(!self.imp().focus_mode.get());

        notebook.connect_switch_page(glib::clone!(
            #[weak(rename_to = tab_view)]
            self,
            move |notebook, page, _| {
                tab_view.imp().active_notebook.set(Some(notebook));
                if let Some(editor) = page.downcast_ref::<EditorView>() {
                    if let Some(callback) = tab_view.imp().current_changed.borrow().as_ref() {
                        callback(editor);
                    }
                }
            }
        ));
        // Clicking or typing in a pane makes it the one commands act on, and
        // it stays so while a menu or dialog has the focus.
        let focus = gtk4::EventControllerFocus::new();
        focus.connect_enter(glib::clone!(
            #[weak(rename_to = tab_view)]
            self,
            #[weak]
            notebook,
            move |_| tab_view.set_active_notebook(&notebook)
        ));
        notebook.add_controller(focus);

        notebook
    }

    /// Make `notebook` the pane commands act on, telling the window if that
    /// brings another document forward.
    fn set_active_notebook(&self, notebook: &gtk4::Notebook) {
        if self.imp().active_notebook.upgrade().as_ref() == Some(notebook) {
            return;
        }
        self.imp().active_notebook.set(Some(notebook));
        let editor = notebook.current_page().and_then(|n| notebook.nth_page(Some(n))).and_downcast::<EditorView>();
        if let (Some(editor), Some(callback)) = (editor, self.imp().current_changed.borrow().as_ref()) {
            callback(&editor);
        }
    }

    /// The panes, the first first; in focus mode, only the one that shows.
    fn panes(&self) -> Vec<gtk4::Notebook> {
        let imp = self.imp();
        let mut panes: Vec<gtk4::Notebook> = imp.primary_notebook.borrow().iter().cloned().collect();
        if !imp.focus_mode.get() {
            panes.extend(imp.secondary_notebook.borrow().iter().cloned());
        }
        panes
    }

    /// The pane the user is working in: the one last clicked, typed in or
    /// switched, while it is still there and has a tab; else the first with
    /// a tab. Save, Close, Undo and the rest act on its document in front.
    fn current_notebook(&self) -> Option<gtk4::Notebook> {
        let panes = self.panes();
        let active = self.imp().active_notebook.upgrade().filter(|a| panes.contains(a));
        active.into_iter().chain(panes).find(|notebook| notebook.n_pages() > 0)
    }

    /// The pane new tabs open in: the one being worked in.
    fn target_notebook(&self) -> Option<gtk4::Notebook> {
        let panes = self.panes();
        self.imp().active_notebook.upgrade().filter(|a| panes.contains(a)).or_else(|| panes.into_iter().next())
    }

    /// Bring `page` forward in its own pane, and work in that pane.
    fn bring_forward(&self, page: &gtk4::Widget) {
        if let Some(notebook) = self.notebook_of(page) {
            notebook.set_current_page(notebook.page_num(page));
            self.set_active_notebook(&notebook);
        }
    }

    fn create_tab_label(&self, title: &str, page: &gtk4::Widget) -> gtk4::Box {
        // The title, then the unsaved-changes marker apart from it, so a
        // title cut short ("…") never takes the marker with it.
        let label_box = gtk4::Box::new(gtk4::Orientation::Horizontal, 0);
        label_box.set_margin_start(4);
        label_box.set_margin_end(4);

        let label = gtk4::Label::new(Some(title));
        label.set_ellipsize(pango::EllipsizeMode::End);
        label.set_hexpand(false);
        label.set_tooltip_text(Some(title));
        // The notebook gives a tab its label's least width, so that is
        // made the whole title's, up to TAB_TITLE_CHARS; and kept so as
        // the title changes (renamed on saving) or the font does.
        fit_tab_label(&label);
        label.connect_label_notify(fit_tab_label);
        label.connect_map(fit_tab_label);

        let close_btn = gtk4::Button::from_icon_name("window-close-symbolic");
        close_btn.add_css_class("flat");
        close_btn.add_css_class("circular");
        close_btn.set_valign(gtk4::Align::Center);
        close_btn.set_margin_start(6);

        let marker = gtk4::Label::new(Some(MODIFIED_MARKER));
        marker.set_visible(false);
        marker.set_tooltip_text(Some("Unsaved changes"));

        let page_weak = page.downgrade();
        let tab_view = self.clone();
        close_btn.connect_clicked(move |_| {
            if let Some(page) = page_weak.upgrade() {
                tab_view.close_tab(&page);
            }
        });

        label_box.append(&label);
        label_box.append(&marker);
        label_box.append(&close_btn);

        label_box
    }

    pub fn add_new_file(&self) {
        let settings = self.imp().settings.borrow().clone();
        let editor = EditorView::new(&settings);
        if !settings.new_document_language.is_empty() {
            editor.set_language(&settings.new_document_language);
        }

        // "Untitled", numbered only beside other untitled documents.
        let taken: Vec<String> = self
            .editors()
            .iter()
            .filter(|e| self.path_of(e).is_none())
            .map(|e| self.title_of(e))
            .collect();
        self.add_tab(&untitled_name(&taken), editor, None);
    }

    pub fn open_file(&self, path: &Path) {
        if let Some(existing) = self.find_tab_by_path(path) {
            self.bring_forward(&existing);
            return;
        }

        let settings = self.imp().settings.borrow().clone();
        let editor = EditorView::new(&settings);

        if let Err(e) = editor.load_file(path) {
            let name = path
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_else(|| path.display().to_string());
            self.show_error(&format!("Could not open \u{201c}{}\u{201d}", name), &e.to_string());
            return;
        }

        let title = path.file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("Unknown");

        self.add_tab(title, editor, Some(path.to_path_buf()));
    }

    /// The blank document a window starts with, while it is the only tab
    /// and still untouched (for a restored draft to go in).
    pub(crate) fn blank_tab(&self) -> Option<EditorView> {
        self.placeholder()
    }

    /// The blank document a window starts with, while it is the only tab
    /// and still untouched: a file opened then takes its place.
    fn placeholder(&self) -> Option<EditorView> {
        let editors = self.imp().editors.borrow().clone();
        let [editor] = editors.as_slice() else { return None };
        let untouched = self.path_of(editor).is_none() && !editor.is_modified() && editor.text().is_empty();
        untouched.then(|| editor.clone())
    }

    fn add_tab(&self, title: &str, editor: EditorView, path: Option<PathBuf>) {
        let replaced = path.as_ref().and_then(|_| self.placeholder());
        self.append_tab(title, editor, path);
        if let Some(blank) = replaced {
            self.remove_tab(blank.upcast_ref());
        }
    }

    fn append_tab(&self, title: &str, editor: EditorView, path: Option<PathBuf>) {
        if let Some(notebook) = self.target_notebook().as_ref() {
            let label = self.create_tab_label(title, editor.upcast_ref());
            let menu_label = gtk4::Label::new(Some(title));

            // Record the file before adding the page: adding it switches to
            // it, and whatever follows the switch should know the file.
            if let Some(p) = path {
                self.imp().file_paths.borrow_mut().insert(
                    editor.clone().upcast::<gtk4::Widget>(),
                    p,
                );
            }

            let page_num = notebook.append_page_menu(&editor, Some(&label), Some(&menu_label));
            notebook.set_tab_reorderable(&editor, true);
            notebook.set_current_page(Some(page_num));

            self.imp().editors.borrow_mut().push(editor.clone());
            if self.imp().focus_mode.get() {
                editor.set_focus_mode(true);
            }

            // Mark this editor's own tab, which need not be the current one:
            // auto-save, for one, saves tabs in the background.
            let tab_view = self.downgrade();
            let page = editor.clone().upcast::<gtk4::Widget>().downgrade();
            editor.connect_modified_changed(move |modified| {
                if let (Some(tab_view), Some(page)) = (tab_view.upgrade(), page.upgrade()) {
                    tab_view.set_tab_modified(&page, modified);
                }
            });
        }
    }

    fn find_tab_by_path(&self, path: &Path) -> Option<gtk4::Widget> {
        let paths = self.imp().file_paths.borrow();
        if let Some((widget, _)) = paths.iter().find(|(_, p)| p.as_path() == path) {
            return Some(widget.clone());
        }
        // The same file by another name: where /home is a link to /var/home,
        // a language server may say one for the other.
        let real = path.canonicalize().ok()?;
        paths.iter().find(|(_, p)| p.canonicalize().is_ok_and(|p| p == real)).map(|(widget, _)| widget.clone())
    }

    pub fn focus_file(&self, path: &Path) {
        if let Some(widget) = self.find_tab_by_path(path) {
            self.bring_forward(&widget);
        }
    }

    /// The file `editor` is saved to, or `None` for an untitled document.
    pub fn path_of(&self, editor: &EditorView) -> Option<PathBuf> {
        self.imp().file_paths.borrow().get(editor.upcast_ref::<gtk4::Widget>()).cloned()
    }

    /// The name shown on `editor`'s tab, without the unsaved-changes marker.
    pub fn title_of(&self, editor: &EditorView) -> String {
        self.tab_label(editor.upcast_ref())
            .map(|label| label.text().to_string())
            .unwrap_or_else(|| "Untitled".to_string())
    }

    /// Every open document with changes that have not been saved, in the order
    /// the documents were opened.
    /// Every document open, saved or not, with a file or not.
    pub fn editors(&self) -> Vec<EditorView> {
        self.imp().editors.borrow().clone()
    }

    pub fn unsaved_editors(&self) -> Vec<EditorView> {
        self.imp()
            .editors
            .borrow()
            .iter()
            .filter(|editor| editor.is_modified())
            .cloned()
            .collect()
    }

    /// Supply the folder the Save As dialog starts in for untitled documents,
    /// such as the folder open in the sidebar.
    pub fn set_default_folder<F: Fn() -> Option<PathBuf> + 'static>(&self, folder: F) {
        self.imp().default_folder.replace(Some(Box::new(folder)));
    }

    /// Write `editor` to `path`. When that is a new location the tab takes the
    /// new name. On failure nothing changes and the document stays unsaved.
    pub fn save_editor(&self, editor: &EditorView, path: &Path) -> Result<(), String> {
        editor.save_file(path).map_err(|e| e.to_string())?;

        let page = editor.clone().upcast::<gtk4::Widget>();
        let moved = self.imp().file_paths.borrow().get(&page).map(PathBuf::as_path) != Some(path);
        if moved {
            self.imp().file_paths.borrow_mut().insert(page.clone(), path.to_path_buf());
            let title = path
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_else(|| path.display().to_string());
            self.set_tab_title(&page, &title, &path.display().to_string());
            // Saved as "notes.py", it is highlighted as Python.
            editor.adopt_language_of(path);
        }
        // A copy of a remote document goes back to its server.
        crate::editor::remote::saved(editor, path);
        if let Some(callback) = self.imp().saved.borrow().as_ref() {
            callback(editor, path);
        }
        Ok(())
    }

    /// Be told when a document has been saved.
    pub fn connect_saved<F: Fn(&EditorView, &Path) + 'static>(&self, callback: F) {
        self.imp().saved.replace(Some(Box::new(callback)));
    }

    /// Show `tooltip` on `editor`'s tab (where a remote document is from).
    pub fn set_tooltip(&self, editor: &EditorView, tooltip: &str) {
        let page = editor.clone().upcast::<gtk4::Widget>();
        if let Some(label) = self.tab_label(&page) {
            label.set_tooltip_text(Some(tooltip));
        }
    }

    /// Be told which document a tab switch brings forward. Called during the
    /// switch, before [`Self::current_editor`] reflects it.
    pub fn connect_current_changed<F: Fn(&EditorView) + 'static>(&self, callback: F) {
        self.imp().current_changed.replace(Some(Box::new(callback)));
    }

    /// Save `editor`, first asking for a file name if it is untitled. Calls
    /// `done(true)` once it is saved, or `done(false)` if the user cancelled or
    /// the save failed (failures are reported to the user).
    ///
    /// Asks first if saving would overwrite changes another program made to
    /// the file, or change parts of it the user never edited (bytes that could
    /// not be read in its encoding).
    pub fn save_interactive<F: FnOnce(bool) + 'static>(&self, editor: &EditorView, done: F) {
        if self.path_of(editor).is_none() || !editor.changed_on_disk() {
            self.save_unless_risky(editor, done);
            return;
        }
        let tab_view = self.clone();
        let target = editor.clone();
        self.ask(
            format!("\u{201c}{}\u{201d} was changed by another program", self.title_of(editor)),
            "Saving replaces that program's changes with yours.".to_string(),
            "Overwrite",
            move |overwrite| {
                if overwrite {
                    target.keep_my_version();
                    tab_view.save_unless_risky(&target, done);
                } else {
                    done(false);
                }
            },
        );
    }

    fn save_unless_risky<F: FnOnce(bool) + 'static>(&self, editor: &EditorView, done: F) {
        let Some(risk) = editor.save_risk() else {
            self.save_unchecked(editor, done);
            return;
        };
        let tab_view = self.clone();
        let target = editor.clone();
        self.ask(
            format!("Save \u{201c}{}\u{201d} anyway?", self.title_of(editor)),
            format!(
                "{}\n\nTo read the file differently instead, choose Document \u{25b8} Reopen with Encoding.",
                risk
            ),
            "Save Anyway",
            move |save| {
                if save {
                    tab_view.save_unchecked(&target, done);
                } else {
                    done(false);
                }
            },
        );
    }

    /// Ask a yes-or-no question whose "yes" is `confirm_label`; Cancel is the
    /// default, as the "yes" here always risks losing something.
    fn ask<F: FnOnce(bool) + 'static>(&self, message: String, detail: String, confirm_label: &str, then: F) {
        let dialog = gtk4::AlertDialog::builder()
            .modal(true)
            .message(message)
            .detail(detail)
            .buttons(["Cancel", confirm_label])
            .cancel_button(0)
            .default_button(0)
            .build();
        dialog.choose(self.parent_window().as_ref(), gio::Cancellable::NONE, move |result| {
            then(matches!(result, Ok(1)));
        });
    }

    /// Look for outside changes to every open file (see
    /// [`EditorView::check_disk`]).
    pub fn check_disk_changes(&self) {
        let editors = self.imp().editors.borrow().clone();
        for editor in editors {
            editor.check_disk();
        }
    }

    fn save_unchecked<F: FnOnce(bool) + 'static>(&self, editor: &EditorView, done: F) {
        match self.path_of(editor) {
            Some(path) => done(self.save_reporting_errors(editor, &path)),
            None => self.save_as_interactive(editor, done),
        }
    }

    /// The name Save As offers: the document's own, or for one never saved,
    /// "untitled" with its language's extension.
    pub(crate) fn save_as_name(&self, editor: &EditorView) -> String {
        self.path_of(editor)
            .and_then(|p| p.file_name().map(|n| n.to_string_lossy().to_string()))
            .unwrap_or_else(|| editor.suggested_file_name())
    }

    /// Ask where to save `editor`, then save it there. Calls `done` as
    /// [`Self::save_interactive`] does.
    pub fn save_as_interactive<F: FnOnce(bool) + 'static>(&self, editor: &EditorView, done: F) {
        // Bring the document forward so it is clear which one is being named.
        self.focus_editor(editor);

        let current = self.path_of(editor);
        let folder = current
            .as_ref()
            .and_then(|p| p.parent().map(Path::to_path_buf))
            .or_else(|| self.imp().default_folder.borrow().as_ref().and_then(|f| f()))
            .or_else(dirs::home_dir);
        let name = self.save_as_name(editor);

        let dialog = gtk4::FileDialog::builder().title("Save As").modal(true).build();
        if let Some(folder) = &folder {
            dialog.set_initial_folder(Some(&gio::File::for_path(folder)));
        }
        dialog.set_initial_name(Some(name.as_str()));
        crate::ui::file_dialogs::before();

        let tab_view = self.clone();
        let editor = editor.clone();
        dialog.save(self.parent_window().as_ref(), gio::Cancellable::NONE, move |result| {
            crate::ui::file_dialogs::after(folder.as_deref());
            match result.ok().and_then(|file| file.path()) {
                Some(path) => done(tab_view.save_reporting_errors(&editor, &path)),
                // Dismissing the dialog is how the user cancels.
                None => done(false),
            }
        });
    }

    /// Before `editors` are closed, ask whether to save their changes. Calls
    /// `done(true)` when they may close (saved, or the user chose to discard
    /// the changes) and `done(false)` when they must stay open.
    pub fn confirm_close<F: FnOnce(bool) + 'static>(&self, editors: Vec<EditorView>, done: F) {
        if editors.is_empty() {
            done(true);
            return;
        }

        let names: Vec<String> = editors.iter().map(|e| self.title_of(e)).collect();
        let (message, detail) = if names.len() == 1 {
            (
                format!("Save changes to \u{201c}{}\u{201d} before closing?", names[0]),
                "If you close without saving, your changes will be lost.".to_string(),
            )
        } else {
            let list: String = names.iter().map(|n| format!("\u{2022} {}\n", n)).collect();
            (
                format!("Save changes to {} documents before closing?", names.len()),
                format!("{}\nIf you close without saving, your changes will be lost.", list),
            )
        };
        let any_untitled = editors.iter().any(|e| self.path_of(e).is_none());
        let save_label = match (editors.len(), any_untitled) {
            (1, true) => "Save As\u{2026}",
            (1, false) => "Save",
            _ => "Save All",
        };

        let dialog = gtk4::AlertDialog::builder()
            .modal(true)
            .message(message)
            .detail(detail)
            .buttons(["Cancel", "Close Without Saving", save_label])
            .cancel_button(0)
            .default_button(2)
            .build();

        let tab_view = self.clone();
        dialog.choose(self.parent_window().as_ref(), gio::Cancellable::NONE, move |result| {
            let choice = match result {
                Ok(1) => CloseChoice::Discard,
                Ok(2) => CloseChoice::Save,
                _ => CloseChoice::Cancel,
            };
            tab_view.resolve_close(editors, choice, done);
        });
    }

    /// Carry out the user's answer to [`Self::confirm_close`].
    pub(crate) fn resolve_close<F: FnOnce(bool) + 'static>(
        &self,
        editors: Vec<EditorView>,
        choice: CloseChoice,
        done: F,
    ) {
        match choice {
            CloseChoice::Cancel => done(false),
            CloseChoice::Discard => done(true),
            CloseChoice::Save => self.save_each(editors.into(), Box::new(done)),
        }
    }

    /// Save the documents one at a time, stopping at the first that is not
    /// saved: a failure, or a Save As dialog the user dismissed.
    fn save_each(&self, mut editors: VecDeque<EditorView>, done: Box<dyn FnOnce(bool)>) {
        let Some(editor) = editors.pop_front() else {
            done(true);
            return;
        };
        let tab_view = self.clone();
        self.save_interactive(&editor, move |saved| {
            if saved {
                tab_view.save_each(editors, done);
            } else {
                done(false);
            }
        });
    }

    /// Save every modified document that already has a file, without asking.
    /// Untitled documents are left alone, as are documents that need the
    /// user's go-ahead to save (see [`Self::save_interactive`]). Returns how
    /// many were saved.
    pub fn auto_save(&self) -> usize {
        let mut saved = 0;
        for editor in self.unsaved_editors() {
            let Some(path) = self.path_of(&editor) else { continue };
            if editor.save_risk().is_some() {
                continue;
            }
            if editor.changed_on_disk() || editor.missing_on_disk() {
                // Never overwrite another program's changes unasked, nor
                // bring back a file it deleted or moved; make sure the user
                // hears about them instead.
                editor.check_disk();
                continue;
            }
            match self.save_editor(&editor, &path) {
                Ok(()) => {
                    log::debug!("Auto-saved {:?}", path);
                    saved += 1;
                }
                // Said in the document rather than in a dialog every
                // interval. The tab keeps its unsaved marker, and the
                // file is as it was (see safe_write).
                Err(e) => {
                    log::warn!("Auto-save of {:?} failed: {}", path, e);
                    editor.show_message_banner(&format!(
                        "Auto-save couldn't save this document ({e}). Your changes are still here, not saved."
                    ));
                }
            }
        }
        saved
    }

    fn save_reporting_errors(&self, editor: &EditorView, path: &Path) -> bool {
        match self.save_editor(editor, path) {
            Ok(()) => true,
            Err(e) => {
                let name = path
                    .file_name()
                    .map(|n| n.to_string_lossy().to_string())
                    .unwrap_or_else(|| path.display().to_string());
                self.show_error(&format!("Could not save \u{201c}{}\u{201d}", name), &e);
                false
            }
        }
    }

    /// Close `editor`'s tab: at once if `discard`, otherwise asking first
    /// about unsaved changes, as the tab's close button does.
    pub fn close_editor(&self, editor: &EditorView, discard: bool) {
        let page = editor.clone().upcast::<gtk4::Widget>();
        if discard {
            self.remove_tab(&page);
        } else {
            self.close_tab(&page);
        }
    }

    /// Save `editor` to `path`, reporting a failure to the user. Returns
    /// whether it was saved.
    pub fn save_to(&self, editor: &EditorView, path: &Path) -> bool {
        self.save_reporting_errors(editor, path)
    }

    fn close_tab(&self, page: &gtk4::Widget) {
        let Some(editor) = page.downcast_ref::<EditorView>() else {
            self.remove_tab(page);
            return;
        };
        if !editor.is_modified() {
            self.remove_tab(page);
            return;
        }
        let tab_view = self.clone();
        let page = page.clone();
        self.confirm_close(vec![editor.clone()], move |close| {
            if close {
                tab_view.remove_tab(&page);
            }
        });
    }

    fn parent_window(&self) -> Option<gtk4::Window> {
        self.root().and_downcast::<gtk4::Window>()
    }

    /// The notebook holding `page`, which is in the second pane after a split.
    fn notebook_of(&self, page: &gtk4::Widget) -> Option<gtk4::Notebook> {
        let imp = self.imp();
        [imp.primary_notebook.borrow().clone(), imp.secondary_notebook.borrow().clone()]
            .into_iter()
            .flatten()
            .find(|notebook| notebook.page_num(page).is_some())
    }

    /// Bring `editor`'s tab forward.
    pub(crate) fn focus_editor(&self, editor: &EditorView) {
        self.bring_forward(editor.upcast_ref());
    }

    fn tab_label(&self, page: &gtk4::Widget) -> Option<gtk4::Label> {
        self.notebook_of(page)?
            .tab_label(page)?
            .first_child()?
            .downcast::<gtk4::Label>()
            .ok()
    }

    /// The "•" shown after the title while there are unsaved changes.
    fn tab_marker(&self, page: &gtk4::Widget) -> Option<gtk4::Label> {
        self.tab_label(page)?.next_sibling()?.downcast::<gtk4::Label>().ok()
    }

    fn set_tab_title(&self, page: &gtk4::Widget, title: &str, tooltip: &str) {
        if let Some(label) = self.tab_label(page) {
            label.set_text(title);
            label.set_tooltip_text(Some(tooltip));
        }
        if let Some(notebook) = self.notebook_of(page) {
            notebook.set_menu_label_text(page, title);
        }
    }

    /// The tab's label, to see how much of it shows.
    #[cfg(test)]
    pub(crate) fn tab_label_for_test(&self, editor: &EditorView) -> gtk4::Label {
        self.tab_label(editor.upcast_ref()).unwrap()
    }

    /// The tab's label exactly as shown, marker included.
    #[cfg(test)]
    pub(crate) fn tab_text(&self, editor: &EditorView) -> String {
        let page = editor.upcast_ref();
        let marker = self.tab_marker(page).filter(|m| m.get_visible()).map(|m| m.text().to_string());
        self.tab_label(page).map(|label| label.text().to_string()).unwrap_or_default() + &marker.unwrap_or_default()
    }

    /// Drag `editor`'s tab to `position`, as the user can.
    #[cfg(test)]
    pub(crate) fn move_tab_for_test(&self, editor: &EditorView, position: u32) {
        let page = editor.upcast_ref::<gtk4::Widget>();
        self.notebook_of(page).unwrap().reorder_child(page, Some(position));
    }

    /// The tab's unsaved-changes marker, to see where it shows.
    #[cfg(test)]
    pub(crate) fn tab_marker_for_test(&self, editor: &EditorView) -> gtk4::Label {
        self.tab_marker(editor.upcast_ref()).unwrap()
    }

    fn set_tab_modified(&self, page: &gtk4::Widget, modified: bool) {
        if let Some(marker) = self.tab_marker(page) {
            marker.set_visible(modified);
        }
    }

    fn remove_tab(&self, page: &gtk4::Widget) {
        // From whichever pane holds it: a tab left showing once forgotten
        // here would be edited with nothing to save it or ask about it.
        if let Some(notebook) = self.notebook_of(page) {
            notebook.remove_page(notebook.page_num(page));
        }

        self.imp().file_paths.borrow_mut().remove(page);

        if let Some(editor) = page.downcast_ref::<EditorView>() {
            self.imp().editors.borrow_mut().retain(|e| e != editor);
            // Closed (its changes saved, or let go): no draft to keep.
            editor.forget_draft();
            // Tell its language server the document is closed.
            crate::lsp::manager().detach(editor);
        }
    }

    pub fn close_current_tab(&self) {
        let page = self.current_notebook().and_then(|n| n.current_page().and_then(|i| n.nth_page(Some(i))));
        if let Some(page) = page {
            self.close_tab(&page);
        }
    }

    /// The next tab in the pane being worked in, after the last the first.
    pub fn next_tab(&self) {
        self.step_tab(1);
    }

    pub fn prev_tab(&self) {
        self.step_tab(-1);
    }

    fn step_tab(&self, by: i32) {
        if let Some(notebook) = self.current_notebook() {
            let pages = notebook.n_pages() as i32;
            let current = notebook.current_page().unwrap_or(0) as i32;
            notebook.set_current_page(Some((current + by).rem_euclid(pages) as u32));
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
            // In focus mode, the document in front alone shows.
            notebook.set_visible(!self.imp().focus_mode.get());
            paned.set_end_child(Some(&notebook));
            paned.set_position(paned.width() / 2);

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
        // (In focus mode, the other pane is hidden.)
        if secondary.is_none() || self.imp().focus_mode.get() {
            return;
        }

        drop(secondary);
        if let Some(other) = self.other_pane() {
            self.set_active_notebook(&other);
            if let Some(page) = other.current_page().and_then(|n| other.nth_page(Some(n))) {
                page.grab_focus();
            }
        }
    }

    /// The pane not being worked in, when the view is split.
    fn other_pane(&self) -> Option<gtk4::Notebook> {
        let imp = self.imp();
        let (Some(primary), Some(secondary)) = (imp.primary_notebook.borrow().clone(), imp.secondary_notebook.borrow().clone()) else {
            return None;
        };
        let working = imp.active_notebook.upgrade().filter(|a| *a == secondary).or_else(|| self.current_notebook());
        Some(if working.as_ref() == Some(&secondary) { primary } else { secondary })
    }

    pub fn move_tab_to_other_pane(&self) {
        let secondary = self.imp().secondary_notebook.borrow();
        if secondary.is_none() || self.imp().focus_mode.get() {
            return;
        }

        drop(secondary);
        let (Some(from), Some(to)) = (self.current_notebook(), self.other_pane()) else { return };
        let Some(page) = from.current_page().and_then(|n| from.nth_page(Some(n))) else { return };
        let label = from.tab_label(&page);
        from.detach_tab(&page);
        to.append_page(&page, label.as_ref());
        to.set_tab_reorderable(&page, true);
        to.set_current_page(Some(to.n_pages() - 1));
        self.set_active_notebook(&to);
        page.grab_focus();
    }

    /// The document in front in the pane being worked in.
    pub fn current_editor(&self) -> Option<EditorView> {
        self.current_page().and_downcast::<EditorView>()
    }

    pub fn current_file_path(&self) -> Option<PathBuf> {
        self.current_page().and_then(|page| self.imp().file_paths.borrow().get(&page).cloned())
    }

    fn current_page(&self) -> Option<gtk4::Widget> {
        self.current_notebook().and_then(|n| n.current_page().and_then(|i| n.nth_page(Some(i))))
    }

    /// The documents open from files, in the order of their tabs (those of
    /// a split's second pane after the first's).
    pub fn open_files(&self) -> Vec<(PathBuf, EditorView)> {
        let paths = self.imp().file_paths.borrow();
        self.pages_in_order()
            .into_iter()
            .filter_map(|page| {
                let path = paths.get(&page)?.clone();
                Some((path, page.downcast::<EditorView>().ok()?))
            })
            .collect()
    }

    /// Every tab's page, left to right, the first pane's and then the second's.
    fn pages_in_order(&self) -> Vec<gtk4::Widget> {
        let notebooks = [self.imp().primary_notebook.borrow().clone(), self.imp().secondary_notebook.borrow().clone()];
        notebooks
            .into_iter()
            .flatten()
            .flat_map(|notebook| (0..notebook.n_pages()).filter_map(move |n| notebook.nth_page(Some(n))))
            .collect()
    }

    /// Focus mode: no tabs, the document in front alone (not the other
    /// pane of a split), and every document shown for writing (see
    /// EditorView::set_focus_mode), new ones too.
    pub fn set_focus_mode(&self, on: bool) {
        self.imp().focus_mode.set(on);
        if let Some(notebook) = self.imp().primary_notebook.borrow().as_ref() {
            notebook.set_show_tabs(!on);
        }
        if let Some(notebook) = self.imp().secondary_notebook.borrow().as_ref() {
            notebook.set_show_tabs(!on);
            notebook.set_visible(!on);
        }
        for editor in self.imp().editors.borrow().iter() {
            editor.set_focus_mode(on);
        }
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

    /// Tell the user something went wrong. Logging alone is not enough here:
    /// a failed save the user never hears about is how work gets lost.
    fn show_error(&self, message: &str, detail: &str) {
        log::error!("{}: {}", message, detail);
        let dialog = gtk4::AlertDialog::builder()
            .modal(true)
            .message(message)
            .detail(detail)
            .build();
        dialog.show(self.parent_window().as_ref());
    }
}

/// Appended to a tab's title while its document has unsaved changes.
const MODIFIED_MARKER: &str = " \u{2022}";

/// The answer to "save changes before closing?".
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CloseChoice {
    Cancel,
    Discard,
    Save,
}

/// The name for a new document beside untitled ones named `taken`:
/// "Untitled", or, when that is in use, the lowest "Untitled 2", "Untitled
/// 3"... that is free. (So it is plain "Untitled" unless another untitled
/// document is open.)
pub fn untitled_name(taken: &[String]) -> String {
    std::iter::once("Untitled".to_string())
        .chain((2..).map(|n| format!("Untitled {n}")))
        .find(|name| !taken.contains(name))
        .unwrap()
}

/// Tabs show up to this many characters of their title, then "…".
const TAB_TITLE_CHARS: usize = 50;

/// Size a tab's label to its whole title, or to its first
/// [`TAB_TITLE_CHARS`] characters and "…" when it is longer.
fn fit_tab_label(label: &gtk4::Label) {
    let title = label.text();
    let shown = if title.chars().count() <= TAB_TITLE_CHARS {
        title.to_string()
    } else {
        title.chars().take(TAB_TITLE_CHARS).chain(['\u{2026}']).collect()
    };
    let (width, _) = label.create_pango_layout(Some(&shown)).pixel_size();
    if label.width_request() != width {
        label.set_size_request(width, -1);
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
        /// The pane last clicked, typed in or switched: see `current_notebook`.
        pub active_notebook: glib::WeakRef<gtk4::Notebook>,
        pub default_folder: RefCell<Option<Box<dyn Fn() -> Option<PathBuf>>>>,
        pub current_changed: RefCell<Option<Box<dyn Fn(&EditorView)>>>,
        pub saved: RefCell<Option<Box<dyn Fn(&EditorView, &Path)>>>,
        /// Whether focus mode is on.
        pub focus_mode: std::cell::Cell<bool>,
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
                active_notebook: glib::WeakRef::new(),
                default_folder: RefCell::new(None),
                current_changed: RefCell::new(None),
                saved: RefCell::new(None),
                focus_mode: std::cell::Cell::new(false),
            }
        }
    }

    #[glib::object_subclass]
    impl ObjectSubclass for TabView {
        const NAME: &'static str = "IndiEditTabView";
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

#[cfg(test)]
mod tests {
    use super::untitled_name;

    #[test]
    fn untitled_is_numbered_only_beside_other_untitled_documents() {
        let taken = |names: &[&str]| names.iter().map(|n| n.to_string()).collect::<Vec<_>>();
        assert_eq!(untitled_name(&[]), "Untitled");
        assert_eq!(untitled_name(&taken(&["Untitled"])), "Untitled 2");
        assert_eq!(untitled_name(&taken(&["Untitled", "Untitled 2"])), "Untitled 3");
        // The lowest free one: a closed or saved document's name is free again.
        assert_eq!(untitled_name(&taken(&["Untitled 2"])), "Untitled");
        assert_eq!(untitled_name(&taken(&["Untitled", "Untitled 3"])), "Untitled 2");
    }
}
