//! A document's Git view: bars in the gutter where lines were added (green),
//! changed (blue), or removed (red) since the last commit, and an optional
//! blame column saying who last changed each line. The committed version is
//! read in the background when the file is opened, saved, or the window
//! comes back into focus; the bars follow typing.

use super::git::{self, BlameLine, ChangeKind, Hunk};
use super::EditorView;
use gtk4::prelude::*;
use sourceview5::prelude::*;
use sourceview5::subclass::prelude::*;
use glib::subclass::prelude::*;
use gtk4::subclass::prelude::*;
use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Duration;

/// How long after typing stops the bars are brought up to date.
const CHANGE_DELAY: Duration = Duration::from_millis(250);
/// And the blame column, which asks git.
const BLAME_DELAY: Duration = Duration::from_millis(1200);

/// How long every comparison is made to take, for tests of answers that
/// come late. Read when the comparison starts.
#[cfg(test)]
pub static DIFF_DELAY_MS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// What the document is compared with.
#[derive(Clone, Debug, PartialEq)]
enum Base {
    /// Not known yet, or not in a checkout, or not in the last commit.
    None,
    Committed(String),
}

type CommitHandler = Box<dyn Fn(PathBuf, String)>;

thread_local! {
    /// Told whenever a document's Git state has been read again (after
    /// opening or saving it), so the window can update the files' status.
    static REFRESHED: RefCell<Vec<Box<dyn Fn()>>> = RefCell::new(Vec::new());
}

/// Be told whenever a document's Git state has been read again.
pub fn connect_refreshed(f: impl Fn() + 'static) {
    REFRESHED.with(|r| r.borrow_mut().push(Box::new(f)));
}

fn refreshed() {
    // Listeners may refresh things that refresh again; do not hold the list.
    let listeners = REFRESHED.with(|r| r.take());
    for listener in &listeners {
        listener();
    }
    REFRESHED.with(|r| {
        let mut current = r.borrow_mut();
        let added = std::mem::take(&mut *current);
        *current = listeners;
        current.extend(added);
    });
}

pub struct GitGutter {
    editor: glib::WeakRef<EditorView>,
    view: sourceview5::View,
    changes: ChangesRenderer,
    blame: BlameRenderer,
    base: RefCell<Base>,
    hunks: RefCell<Vec<Hunk>>,
    timer: RefCell<Option<glib::SourceId>>,
    blame_timer: RefCell<Option<glib::SourceId>>,
    /// Counts refreshes and blames, so a late answer to an old one is dropped.
    generation: Cell<u64>,
    /// Counts comparisons, so one that finishes after a later one started
    /// (the text changed meanwhile) is dropped.
    diff_generation: Cell<u64>,
    blame_generation: Cell<u64>,
    enabled: Cell<bool>,
    on_show_commit: RefCell<Option<CommitHandler>>,
}

impl GitGutter {
    pub fn new(editor: &EditorView, view: &sourceview5::View) -> Rc<Self> {
        let gutter = sourceview5::prelude::ViewExt::gutter(view, gtk4::TextWindowType::Left);
        let changes = ChangesRenderer::new();
        // Next to the text, right of line numbers and marks.
        gutter.insert(&changes, -5);
        changes.set_visible(false);
        let blame = BlameRenderer::new();
        // Left of the line numbers.
        gutter.insert(&blame, -40);
        blame.set_visible(false);

        let git = Rc::new(GitGutter {
            editor: editor.downgrade(),
            view: view.clone(),
            changes,
            blame,
            base: RefCell::new(Base::None),
            hunks: RefCell::new(Vec::new()),
            timer: RefCell::new(None),
            blame_timer: RefCell::new(None),
            generation: Cell::new(0),
            diff_generation: Cell::new(0),
            blame_generation: Cell::new(0),
            enabled: Cell::new(true),
            on_show_commit: RefCell::new(None),
        });
        let weak = Rc::downgrade(&git);
        view.buffer().connect_changed(move |_| {
            if let Some(git) = weak.upgrade() {
                git.text_changed();
            }
        });
        let weak = Rc::downgrade(&git);
        git.blame.imp().on_activate.replace(Some(Box::new(move |commit| {
            let Some(git) = weak.upgrade() else { return };
            let root = git.path().and_then(|p| p.parent().map(|d| d.to_path_buf()));
            let handler = git.on_show_commit.borrow();
            if let (Some(root), Some(handler)) = (root, handler.as_ref()) {
                handler(root, commit);
            }
        })));
        git
    }

    fn path(&self) -> Option<PathBuf> {
        self.editor.upgrade().and_then(|e| e.file_path())
    }

    /// Turn the change bars on or off.
    pub fn set_enabled(self: &Rc<Self>, enabled: bool) {
        if self.enabled.replace(enabled) != enabled {
            self.refresh();
        }
    }

    /// Read the committed version again, then compare.
    pub fn refresh(self: &Rc<Self>) {
        let generation = self.generation.get() + 1;
        self.generation.set(generation);
        let (Some(path), Some(editor), true) = (self.path(), self.editor.upgrade(), self.enabled.get()) else {
            self.base.replace(Base::None);
            self.recompute();
            return;
        };
        let encoding = editor.format().encoding;
        let weak = Rc::downgrade(self);
        glib::MainContext::default().spawn_local(async move {
            let committed = gio::spawn_blocking(move || git::committed_version(&path)).await;
            let Some(git) = weak.upgrade() else { return };
            if git.generation.get() != generation {
                return;
            }
            let base = match committed {
                // Read in the document's own encoding, line breaks as \n.
                Ok(Ok(Some(bytes))) => super::codec::decode(&bytes, Some(encoding))
                    .map(|d| Base::Committed(d.text))
                    .unwrap_or(Base::None),
                _ => Base::None,
            };
            git.base.replace(base);
            git.recompute();
            refreshed();
            if git.blame.is_visible() {
                git.update_blame();
            }
        });
    }

    fn text_changed(self: &Rc<Self>) {
        if matches!(*self.base.borrow(), Base::Committed(_)) {
            if let Some(timer) = self.timer.take() {
                timer.remove();
            }
            let weak = Rc::downgrade(self);
            let timer = glib::timeout_add_local_once(CHANGE_DELAY, move || {
                if let Some(git) = weak.upgrade() {
                    git.timer.replace(None);
                    git.recompute();
                }
            });
            self.timer.replace(Some(timer));
        }
        if self.blame.is_visible() {
            self.schedule_blame();
        }
    }

    /// Compare the text with the committed version, on a thread of its
    /// own: a long file changed throughout takes a while, and the window
    /// mustn't wait. A comparison that finishes after a later one started
    /// is dropped, as it describes text that has changed since.
    pub fn recompute(self: &Rc<Self>) {
        let generation = self.diff_generation.get() + 1;
        self.diff_generation.set(generation);
        let base = match &*self.base.borrow() {
            Base::Committed(base) => Some(base.clone()),
            Base::None => None,
        };
        let (Some(base), Some(editor)) = (base, self.editor.upgrade()) else {
            self.show_hunks(Vec::new());
            return;
        };
        let text = editor.text();
        #[cfg(test)]
        let delay = DIFF_DELAY_MS.load(std::sync::atomic::Ordering::Relaxed);
        let weak = Rc::downgrade(self);
        glib::MainContext::default().spawn_local(async move {
            let hunks = gio::spawn_blocking(move || {
                #[cfg(test)]
                std::thread::sleep(Duration::from_millis(delay));
                git::hunks(&base, &text)
            })
            .await
            .unwrap_or_default();
            let Some(git) = weak.upgrade() else { return };
            if git.diff_generation.get() == generation {
                git.show_hunks(hunks);
            }
        });
    }

    fn show_hunks(&self, hunks: Vec<Hunk>) {
        let lines = self.view.buffer().line_count().max(0) as usize;
        self.changes.set_hunks(&hunks, lines);
        self.changes.set_visible(matches!(*self.base.borrow(), Base::Committed(_)));
        self.hunks.replace(hunks);
    }

    pub fn hunks(&self) -> Vec<Hunk> {
        self.hunks.borrow().clone()
    }

    /// The text as last committed, if the file is in the last commit.
    pub fn committed_text(&self) -> Option<String> {
        match &*self.base.borrow() {
            Base::Committed(text) => Some(text.clone()),
            Base::None => None,
        }
    }

    /// Move the cursor to the next change (or the one before), going round.
    /// Returns false if there are none.
    pub fn step(&self, forward: bool) -> bool {
        let hunks = self.hunks.borrow();
        if hunks.is_empty() {
            return false;
        }
        let buffer = self.view.buffer();
        let line = buffer.iter_at_mark(&buffer.get_insert()).line().max(0) as usize;
        let target = if forward {
            hunks.iter().find(|h| h.start > line).unwrap_or(&hunks[0])
        } else {
            // The start of the change before the one the cursor is in.
            let current = hunks.iter().position(|h| h.contains(line) || h.start >= line).unwrap_or(hunks.len());
            let before = hunks[..current].iter().rev().find(|h| h.start < line);
            before.unwrap_or(&hunks[hunks.len() - 1])
        };
        let mut iter = buffer.iter_at_line(target.start as i32).unwrap_or_else(|| buffer.end_iter());
        if target.start as i32 >= buffer.line_count() {
            iter = buffer.end_iter();
        }
        buffer.place_cursor(&iter);
        self.view.scroll_to_mark(&buffer.get_insert(), 0.1, false, 0.0, 0.3);
        true
    }

    /// Put the change at the cursor back as it was committed, in one undoable
    /// step. Returns false if the cursor is not on a change.
    pub fn revert_at_cursor(self: &Rc<Self>) -> bool {
        let Some(editor) = self.editor.upgrade() else { return false };
        let Some(base) = self.committed_text() else { return false };
        let buffer = self.view.buffer();
        let line = buffer.iter_at_mark(&buffer.get_insert()).line().max(0) as usize;
        // Compared afresh: the bars may be a moment behind the text, and
        // reverting from them would put back the wrong lines.
        let text = editor.text();
        let Some(hunk) = git::hunks(&base, &text).into_iter().find(|h| h.contains(line)) else { return false };
        let (start, end, replacement) = git::minimal_edit(&text, &git::reverted(&text, &hunk));
        buffer.begin_user_action();
        let mut from = buffer.iter_at_offset(start as i32);
        let mut to = buffer.iter_at_offset(end as i32);
        buffer.delete(&mut from, &mut to);
        let mut at = buffer.iter_at_offset(start as i32);
        buffer.insert(&mut at, &replacement);
        buffer.end_user_action();
        if let Some(iter) = buffer.iter_at_line(hunk.start as i32) {
            buffer.place_cursor(&iter);
        }
        self.recompute();
        true
    }

    /// Show or hide who last changed each line.
    pub fn set_blame(self: &Rc<Self>, visible: bool) {
        self.blame.set_visible(visible);
        if visible {
            self.update_blame();
        } else {
            self.blame_generation.set(self.blame_generation.get() + 1);
            self.blame.set_lines(Vec::new());
        }
    }

    pub fn blame_visible(&self) -> bool {
        self.blame.is_visible()
    }

    fn schedule_blame(self: &Rc<Self>) {
        if let Some(timer) = self.blame_timer.take() {
            timer.remove();
        }
        let weak = Rc::downgrade(self);
        let timer = glib::timeout_add_local_once(BLAME_DELAY, move || {
            if let Some(git) = weak.upgrade() {
                git.blame_timer.replace(None);
                git.update_blame();
            }
        });
        self.blame_timer.replace(Some(timer));
    }

    fn update_blame(self: &Rc<Self>) {
        let (Some(path), Some(editor)) = (self.path(), self.editor.upgrade()) else { return };
        let generation = self.blame_generation.get() + 1;
        self.blame_generation.set(generation);
        // Blame the text as it is, so lines match even before saving.
        let text = editor.text();
        let weak = Rc::downgrade(self);
        glib::MainContext::default().spawn_local(async move {
            let lines = gio::spawn_blocking(move || git::blame(&path, &text)).await.ok().flatten();
            let Some(git) = weak.upgrade() else { return };
            if git.blame_generation.get() == generation && git.blame.is_visible() {
                git.blame.set_lines(lines.unwrap_or_default());
            }
        });
    }

    /// The blame column's lines, for tests.
    pub fn blame_lines(&self) -> Vec<BlameLine> {
        self.blame.imp().lines.borrow().clone()
    }

    /// Call `f` with the checkout folder and commit when a line of the blame
    /// column is clicked.
    pub fn connect_show_commit(&self, f: impl Fn(PathBuf, String) + 'static) {
        self.on_show_commit.replace(Some(Box::new(f)));
    }

    /// The change bars' line states, for tests: per line, ' ' unchanged,
    /// '+' added, '~' changed, and '-' after it lines were removed.
    pub fn bar_marks(&self) -> String {
        let kinds = self.changes.imp().kinds.borrow();
        let deleted = self.changes.imp().deleted.borrow();
        (0..kinds.len())
            .map(|i| match (kinds[i], deleted.contains(&i)) {
                (_, true) => '-',
                (1, _) => '+',
                (2, _) => '~',
                _ => ' ',
            })
            .collect()
    }

    pub fn bars_visible(&self) -> bool {
        self.changes.is_visible()
    }
}

// ------------------------------------------------------- the change bars --

glib::wrapper! {
    pub struct ChangesRenderer(ObjectSubclass<changes_imp::ChangesRenderer>)
        @extends sourceview5::GutterRenderer, gtk4::Widget;
}

impl ChangesRenderer {
    fn new() -> Self {
        let renderer: Self = glib::Object::new();
        renderer.set_size_request(4, -1);
        renderer
    }

    fn set_hunks(&self, hunks: &[Hunk], lines: usize) {
        let mut kinds = vec![0u8; lines];
        let mut deleted = std::collections::HashSet::new();
        for hunk in hunks {
            match hunk.kind() {
                ChangeKind::Deleted => {
                    deleted.insert(hunk.start.min(lines.saturating_sub(1)));
                }
                kind => {
                    for line in hunk.start..(hunk.start + hunk.count).min(lines) {
                        kinds[line] = if kind == ChangeKind::Added { 1 } else { 2 };
                    }
                }
            }
        }
        self.imp().kinds.replace(kinds);
        self.imp().deleted.replace(deleted);
        self.queue_draw();
    }
}

mod changes_imp {
    use super::*;

    #[derive(Default)]
    pub struct ChangesRenderer {
        /// Per line: 0 unchanged, 1 added, 2 changed.
        pub kinds: RefCell<Vec<u8>>,
        /// Lines before which lines were removed.
        pub deleted: RefCell<std::collections::HashSet<usize>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for ChangesRenderer {
        const NAME: &'static str = "IndiEditGitChangesRenderer";
        type Type = super::ChangesRenderer;
        type ParentType = sourceview5::GutterRenderer;
    }

    impl ObjectImpl for ChangesRenderer {}
    impl WidgetImpl for ChangesRenderer {}

    impl GutterRendererImpl for ChangesRenderer {
        fn snapshot_line(&self, snapshot: &gtk4::Snapshot, lines: &sourceview5::GutterLines, line: u32) {
            let (y, height) = lines.line_yrange(line, sourceview5::GutterRendererAlignmentMode::Cell);
            let width = self.obj().width() as f32;
            let color = |r: f32, g: f32, b: f32| gtk4::gdk::RGBA::new(r, g, b, 1.0);
            let kind = self.kinds.borrow().get(line as usize).copied().unwrap_or(0);
            let bar = match kind {
                1 => Some(color(0.18, 0.76, 0.49)),
                2 => Some(color(0.21, 0.52, 0.89)),
                _ => None,
            };
            if let Some(bar) = bar {
                snapshot.append_color(&bar, &gtk4::graphene::Rect::new(0.0, y as f32, width, height as f32));
            }
            if self.deleted.borrow().contains(&(line as usize)) {
                // A red notch where the lines were.
                let red = color(0.88, 0.11, 0.14);
                snapshot.append_color(&red, &gtk4::graphene::Rect::new(0.0, y as f32 - 2.0, width, 4.0));
            }
        }
    }
}

// ------------------------------------------------------ the blame column --

type ActivateHandler = Box<dyn Fn(String)>;

glib::wrapper! {
    pub struct BlameRenderer(ObjectSubclass<blame_imp::BlameRenderer>)
        @extends sourceview5::GutterRenderer, gtk4::Widget;
}

impl BlameRenderer {
    fn new() -> Self {
        let renderer: Self = glib::Object::new();
        renderer.set_xpad(6);
        renderer.set_has_tooltip(true);
        renderer.connect_query_tooltip(|renderer, _x, y, _, tooltip| {
            let lines = renderer.imp().lines.borrow();
            let Some(line) = renderer.line_at(y as f64).and_then(|l| lines.get(l)) else { return false };
            let text = match line.committed() {
                true => format!("{}\n{}\n{}  (click to see the commit)", line.summary, line.label(), line.commit),
                false => "Not committed yet".to_string(),
            };
            tooltip.set_text(Some(&text));
            true
        });
        // Clicking a line shows its commit.
        let click = gtk4::GestureClick::new();
        click.set_button(1);
        let target = renderer.downgrade();
        click.connect_pressed(move |gesture, _, _, y| {
            let Some(renderer) = target.upgrade() else { return };
            let commit = renderer
                .line_at(y)
                .and_then(|l| renderer.imp().lines.borrow().get(l).filter(|b| b.committed()).map(|b| b.commit.clone()));
            let Some(commit) = commit else { return };
            gesture.set_state(gtk4::EventSequenceState::Claimed);
            let handler = renderer.imp().on_activate.borrow();
            if let Some(handler) = handler.as_ref() {
                handler(commit);
            }
        });
        renderer.add_controller(click);
        renderer.set_cursor_from_name(Some("pointer"));
        renderer
    }

    /// The document line at `y` in the column.
    fn line_at(&self, y: f64) -> Option<usize> {
        let view = self.view();
        let point = self.compute_point(&view, &gtk4::graphene::Point::new(0.0, y as f32))?;
        let (_, by) = view.window_to_buffer_coords(gtk4::TextWindowType::Widget, 0, point.y() as i32);
        let (iter, _) = view.line_at_y(by);
        Some(iter.line().max(0) as usize)
    }

    fn set_lines(&self, lines: Vec<BlameLine>) {
        // As wide as the longest label.
        let widest = lines
            .iter()
            .map(|l| self.create_pango_layout(Some(&l.label())).pixel_size().0)
            .max()
            .unwrap_or(0);
        self.set_size_request(widest + 2 * self.xpad(), -1);
        self.imp().lines.replace(lines);
        self.queue_resize();
        self.queue_draw();
    }
}

mod blame_imp {
    use super::*;

    #[derive(Default)]
    pub struct BlameRenderer {
        pub lines: RefCell<Vec<BlameLine>>,
        pub on_activate: RefCell<Option<ActivateHandler>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for BlameRenderer {
        const NAME: &'static str = "IndiEditGitBlameRenderer";
        type Type = super::BlameRenderer;
        type ParentType = sourceview5::GutterRenderer;
    }

    impl ObjectImpl for BlameRenderer {}
    impl WidgetImpl for BlameRenderer {}

    impl GutterRendererImpl for BlameRenderer {
        fn snapshot_line(&self, snapshot: &gtk4::Snapshot, lines: &sourceview5::GutterLines, line: u32) {
            let blame = self.lines.borrow();
            let Some(this) = blame.get(line as usize) else { return };
            // Once for each run of lines from the same commit.
            if line > 0 && blame.get(line as usize - 1).is_some_and(|p| p.commit == this.commit) {
                return;
            }
            let obj = self.obj();
            let layout = obj.create_pango_layout(Some(&this.label()));
            let (y, _) = lines.line_yrange(line, sourceview5::GutterRendererAlignmentMode::First);
            let mut color = obj.color();
            color.set_alpha(if this.committed() { 0.65 } else { 0.4 });
            snapshot.save();
            snapshot.translate(&gtk4::graphene::Point::new(obj.xpad() as f32, y as f32));
            snapshot.append_layout(&layout, &color);
            snapshot.restore();
        }
    }
}
