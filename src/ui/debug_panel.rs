//! The Debug tab of the bottom panel: buttons to continue and step, what
//! the program is doing, its call stack, the variables of the chosen call
//! (opened out on demand), and what it printed, with a line to evaluate
//! expressions in the debugger.

use crate::debug::session::{Frame, Session, Variable};
use gtk4::prelude::*;
use std::cell::RefCell;
use std::rc::Rc;

/// A row of the variables tree: a scope or a variable.
#[derive(Clone, Debug)]
struct Node {
    name: String,
    value: String,
    type_name: Option<String>,
    /// The reference to ask for its parts with (0: none).
    children: i64,
}

impl From<Variable> for Node {
    fn from(v: Variable) -> Node {
        Node { name: v.name, value: v.value, type_name: v.type_name, children: v.children }
    }
}

type FrameHandler = Box<dyn Fn(&Frame)>;

pub struct DebugPanel {
    pub widget: gtk4::Box,
    status: gtk4::Label,
    frames: gtk4::ListBox,
    shown_frames: RefCell<Vec<Frame>>,
    variables: gio::ListStore,
    tree: gtk4::TreeListModel,
    output: gtk4::TextView,
    entry: gtk4::Entry,
    session: Rc<RefCell<Option<Rc<Session>>>>,
    /// The call whose variables are shown.
    frame: RefCell<Option<i64>>,
    on_frame: RefCell<Option<FrameHandler>>,
}

fn node_of(item: &glib::Object) -> Option<Node> {
    item.downcast_ref::<glib::BoxedAnyObject>().map(|b| b.borrow::<Node>().clone())
}

fn scrolled(child: &impl IsA<gtk4::Widget>) -> gtk4::ScrolledWindow {
    let scrolled = gtk4::ScrolledWindow::new();
    scrolled.set_child(Some(child));
    scrolled.set_vexpand(true);
    scrolled.set_hexpand(true);
    scrolled
}

fn heading(text: &str) -> gtk4::Label {
    let label = gtk4::Label::new(Some(text));
    label.set_xalign(0.0);
    label.add_css_class("heading");
    label.set_margin_start(6);
    label.set_margin_top(4);
    label
}

impl DebugPanel {
    pub fn new() -> Rc<Self> {
        let widget = gtk4::Box::new(gtk4::Orientation::Vertical, 4);
        let bar = gtk4::Box::new(gtk4::Orientation::Horizontal, 4);
        bar.set_margin_start(6);
        bar.set_margin_end(6);
        bar.set_margin_top(4);
        for (label, action, tip) in [
            ("Continue", "win.debug-start", "Start or continue"),
            ("Pause", "win.debug-pause", "Pause the program"),
            ("Step Over", "win.debug-step-over", "Run the line"),
            ("Step Into", "win.debug-step-in", "Go into the call on the line"),
            ("Step Out", "win.debug-step-out", "Run to the end of this call"),
            ("Stop", "win.debug-stop", "End the program and debugging"),
        ] {
            let button = gtk4::Button::with_label(label);
            button.set_action_name(Some(action));
            crate::app::shortcut_tooltip(&button, tip, action);
            button.add_css_class("flat");
            bar.append(&button);
        }
        let status = gtk4::Label::new(Some(&format!(
            "Not debugging. {} starts.",
            crate::app::with_shortcut("Debug \u{25b8} Start Debugging", "win.debug-start")
        )));
        status.set_xalign(0.0);
        status.set_hexpand(true);
        status.set_margin_start(8);
        status.set_ellipsize(pango::EllipsizeMode::End);
        bar.append(&status);
        widget.append(&bar);

        // Call stack | variables | output.
        let panes = gtk4::Paned::new(gtk4::Orientation::Horizontal);
        panes.set_vexpand(true);
        let frames = gtk4::ListBox::new();
        frames.set_selection_mode(gtk4::SelectionMode::Single);
        let stack = gtk4::Box::new(gtk4::Orientation::Vertical, 2);
        stack.append(&heading("Call Stack"));
        stack.append(&scrolled(&frames));
        stack.set_size_request(220, -1);

        let variables = gio::ListStore::new::<glib::BoxedAnyObject>();
        let session: Rc<RefCell<Option<Rc<Session>>>> = Rc::default();
        let for_children = session.clone();
        let tree = gtk4::TreeListModel::new(variables.clone(), false, false, move |item| {
            let node = node_of(item)?;
            if node.children == 0 {
                return None;
            }
            // Filled in when the debugger answers.
            let parts = gio::ListStore::new::<glib::BoxedAnyObject>();
            let session = for_children.borrow().clone()?;
            let store = parts.clone();
            glib::MainContext::default().spawn_local(async move {
                if let Ok(found) = session.variables(node.children).await {
                    for variable in found {
                        store.append(&glib::BoxedAnyObject::new(Node::from(variable)));
                    }
                }
            });
            Some(parts.upcast())
        });
        let factory = gtk4::SignalListItemFactory::new();
        factory.connect_setup(|_, item| {
            let item = item.downcast_ref::<gtk4::ListItem>().expect("a list item");
            let row = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
            let expander = gtk4::TreeExpander::new();
            let name = gtk4::Label::new(None);
            name.set_xalign(0.0);
            expander.set_child(Some(&name));
            row.append(&expander);
            let value = gtk4::Label::new(None);
            value.set_xalign(0.0);
            value.set_hexpand(true);
            value.set_ellipsize(pango::EllipsizeMode::End);
            value.add_css_class("monospace");
            value.set_selectable(true);
            row.append(&value);
            let kind = gtk4::Label::new(None);
            kind.add_css_class("dim-label");
            row.append(&kind);
            item.set_child(Some(&row));
        });
        factory.connect_bind(|_, item| {
            let item = item.downcast_ref::<gtk4::ListItem>().expect("a list item");
            let Some(row) = item.item().and_downcast::<gtk4::TreeListRow>() else { return };
            let Some(node) = row.item().as_ref().and_then(node_of) else { return };
            let Some(child) = item.child() else { return };
            let expander = child.first_child().and_downcast::<gtk4::TreeExpander>().expect("expander");
            expander.set_list_row(Some(&row));
            if let Some(name) = expander.child().and_downcast::<gtk4::Label>() {
                name.set_text(&node.name);
                // Scopes (no value of their own) stand out.
                if node.value.is_empty() && node.children != 0 && row.depth() == 0 {
                    name.add_css_class("heading");
                } else {
                    name.remove_css_class("heading");
                }
            }
            if let Some(value) = expander.next_sibling().and_downcast::<gtk4::Label>() {
                value.set_text(&node.value);
                if let Some(kind) = value.next_sibling().and_downcast::<gtk4::Label>() {
                    kind.set_text(node.type_name.as_deref().unwrap_or(""));
                }
            }
        });
        let list = gtk4::ListView::new(Some(gtk4::NoSelection::new(Some(tree.clone()))), Some(factory));
        let middle = gtk4::Box::new(gtk4::Orientation::Vertical, 2);
        middle.append(&heading("Variables"));
        middle.append(&scrolled(&list));

        let output = gtk4::TextView::new();
        output.set_editable(false);
        output.set_monospace(true);
        output.set_wrap_mode(gtk4::WrapMode::WordChar);
        output.set_left_margin(6);
        let entry = gtk4::Entry::new();
        entry.set_placeholder_text(Some("Evaluate (an expression, or a debugger command)"));
        let right = gtk4::Box::new(gtk4::Orientation::Vertical, 2);
        right.append(&heading("Output"));
        right.append(&scrolled(&output));
        right.append(&entry);

        let inner = gtk4::Paned::new(gtk4::Orientation::Horizontal);
        inner.set_start_child(Some(&middle));
        inner.set_end_child(Some(&right));
        inner.set_position(380);
        panes.set_start_child(Some(&stack));
        panes.set_end_child(Some(&inner));
        panes.set_position(240);
        widget.append(&panes);

        let panel = Rc::new(DebugPanel {
            widget,
            status,
            frames,
            shown_frames: RefCell::new(Vec::new()),
            variables,
            tree,
            output,
            entry,
            session,
            frame: RefCell::new(None),
            on_frame: RefCell::new(None),
        });
        let weak = Rc::downgrade(&panel);
        panel.frames.connect_row_selected(move |_, row| {
            let (Some(panel), Some(row)) = (weak.upgrade(), row) else { return };
            let frame = panel.shown_frames.borrow().get(row.index() as usize).cloned();
            if let Some(frame) = frame {
                panel.load_variables(frame.id);
                if let Some(handler) = panel.on_frame.borrow().as_ref() {
                    handler(&frame);
                }
            }
        });
        let weak = Rc::downgrade(&panel);
        panel.entry.connect_activate(move |entry| {
            let Some(panel) = weak.upgrade() else { return };
            let expression = entry.text().trim().to_string();
            if expression.is_empty() {
                return;
            }
            entry.set_text("");
            panel.evaluate(&expression);
        });
        panel
    }

    /// Be told which call the user chose in the stack.
    pub fn connect_frame_chosen(&self, f: impl Fn(&Frame) + 'static) {
        self.on_frame.replace(Some(Box::new(f)));
    }

    pub fn set_session(&self, session: Option<Rc<Session>>) {
        self.session.replace(session);
    }

    pub fn set_status(&self, text: &str) {
        self.status.set_text(text);
    }

    /// Start afresh, for a new session.
    pub fn clear(&self) {
        self.output.buffer().set_text("");
        self.show_frames(&[]);
    }

    /// Show the paused thread's calls, the innermost chosen (and its
    /// variables shown).
    pub fn show_frames(&self, frames: &[Frame]) {
        self.frames.remove_all();
        self.variables.remove_all();
        self.frame.replace(None);
        self.shown_frames.replace(frames.to_vec());
        for frame in frames {
            let place = match &frame.path {
                Some(path) => format!(
                    "{}:{}",
                    path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default(),
                    frame.line
                ),
                None => String::new(),
            };
            let row = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
            row.set_margin_start(6);
            row.set_margin_top(2);
            row.set_margin_bottom(2);
            let name = gtk4::Label::new(Some(&frame.name));
            name.set_xalign(0.0);
            name.set_ellipsize(pango::EllipsizeMode::End);
            row.append(&name);
            let where_ = gtk4::Label::new(Some(&place));
            where_.add_css_class("dim-label");
            row.append(&where_);
            self.frames.append(&row);
        }
        if let Some(first) = frames.first() {
            // Selecting it would also move the editor; the window does that.
            let handler = self.on_frame.take();
            if let Some(row) = self.frames.row_at_index(0) {
                self.frames.select_row(Some(&row));
            }
            self.on_frame.replace(handler);
            self.load_variables(first.id);
        }
    }

    /// Show the scopes of call `frame`, opening out those cheap to show.
    pub fn load_variables(&self, frame: i64) {
        if *self.frame.borrow() == Some(frame) {
            return;
        }
        self.frame.replace(Some(frame));
        self.variables.remove_all();
        let Some(session) = self.session.borrow().clone() else { return };
        let store = self.variables.clone();
        let tree = self.tree.clone();
        glib::MainContext::default().spawn_local(async move {
            let Ok(scopes) = session.scopes(frame).await else { return };
            for (name, reference) in &scopes {
                store.append(&glib::BoxedAnyObject::new(Node {
                    name: name.clone(),
                    value: String::new(),
                    type_name: None,
                    children: *reference,
                }));
            }
            // Locals and arguments open; registers and globals stay shut.
            for index in 0..tree.n_items() {
                let Some(row) = tree.row(index) else { continue };
                let name = row.item().as_ref().and_then(node_of).map(|n| n.name.to_lowercase()).unwrap_or_default();
                if row.depth() == 0 && (name.contains("local") || name.contains("argument")) {
                    row.set_expanded(true);
                }
            }
        });
    }

    /// Add `text` to the output.
    pub fn append_output(&self, text: &str) {
        let buffer = self.output.buffer();
        buffer.insert(&mut buffer.end_iter(), text);
        let end = buffer.create_mark(None, &buffer.end_iter(), false);
        self.output.scroll_mark_onscreen(&end);
        buffer.delete_mark(&end);
    }

    fn evaluate(&self, expression: &str) {
        self.append_output(&format!("> {}\n", expression));
        let Some(session) = self.session.borrow().clone() else {
            self.append_output("(not debugging)\n");
            return;
        };
        let frame = *self.frame.borrow();
        let output = self.output.clone();
        let expression = expression.to_string();
        glib::MainContext::default().spawn_local(async move {
            let text = match session.evaluate(&expression, frame).await {
                Ok(result) if result.is_empty() => String::new(),
                Ok(result) => format!("{}\n", result),
                Err(e) => format!("{}\n", e),
            };
            let buffer = output.buffer();
            buffer.insert(&mut buffer.end_iter(), &text);
        });
    }

    /// The variables shown, as (depth, name, value), for tests.
    #[cfg(test)]
    pub fn shown_variables(&self) -> Vec<(u32, String, String)> {
        (0..self.tree.n_items())
            .filter_map(|i| self.tree.row(i))
            .filter_map(|row| row.item().as_ref().and_then(node_of).map(|n| (row.depth(), n.name, n.value)))
            .collect()
    }

    #[cfg(test)]
    pub fn output_text(&self) -> String {
        let buffer = self.output.buffer();
        buffer.text(&buffer.start_iter(), &buffer.end_iter(), false).to_string()
    }

    #[cfg(test)]
    pub fn status_text(&self) -> String {
        self.status.text().to_string()
    }

    #[cfg(test)]
    pub fn evaluate_for_test(&self, expression: &str) {
        self.evaluate(expression);
    }
}

