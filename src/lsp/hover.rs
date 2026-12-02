//! What shows when the pointer rests on the text: the problems there, and
//! what the language server says about the symbol (its type, signature, and
//! documentation).

use super::manager;
use super::protocol::{self, Diagnostic, Severity};
use crate::editor::EditorView;
use gtk4::prelude::*;
use serde_json::json;
use glib::subclass::prelude::*;
use sourceview5::subclass::prelude::*;

/// Hover text longer than this is cut, so the popover stays on screen.
const MAX_HOVER_CHARS: usize = 4000;

glib::wrapper! {
    pub struct LspHoverProvider(ObjectSubclass<imp::LspHoverProvider>)
        @implements sourceview5::HoverProvider;
}

impl LspHoverProvider {
    pub fn new(editor: &EditorView) -> Self {
        let provider: Self = glib::Object::new();
        provider.imp().editor.set(Some(editor));
        provider
    }
}

/// The problems at `offset` (a character offset), and the server's hover
/// text there as Pango markup, if it has any.
pub async fn hover_at(editor: &EditorView, offset: i32) -> (Vec<Diagnostic>, Option<String>) {
    let Some(buffer) = editor.text_buffer() else { return (Vec::new(), None) };
    let iter = buffer.iter_at_offset(offset);
    let problems = editor.lsp_diagnostics_at(&iter);
    let Some(doc) = manager().document(editor) else { return (problems, None) };
    if !doc.client.capabilities().hover {
        return (problems, None);
    }
    let (sender, receiver) = futures_channel::oneshot::channel();
    doc.client.request(
        "textDocument/hover",
        json!({
            "textDocument": doc.identifier(),
            "position": editor.lsp_position(&iter, doc.encoding()).to_json(),
        }),
        move |result| {
            let _ = sender.send(result);
        },
    );
    let text = match receiver.await {
        Ok(Ok(result)) => protocol::parse_hover_markup(&result),
        _ => None,
    };
    (problems, text.map(|t| shorten(&t)))
}

/// Hover markup cut to a readable length, closing any tags it cut through.
fn shorten(markup: &str) -> String {
    if markup.chars().count() <= MAX_HOVER_CHARS {
        return markup.to_string();
    }
    // Cut the plain text instead: simpler than mending cut tags.
    match pango::parse_markup(markup, '\0') {
        Ok((_, text, _)) => {
            let cut: String = text.chars().take(MAX_HOVER_CHARS).collect();
            format!("{}\u{2026}", glib::markup_escape_text(&cut))
        }
        Err(_) => glib::markup_escape_text(&markup.chars().take(MAX_HOVER_CHARS).collect::<String>()).to_string(),
    }
}

fn label(text: &str, markup: bool, css: &[&str]) -> gtk4::Label {
    let label = gtk4::Label::new(None);
    if markup {
        label.set_markup(text);
    } else {
        label.set_text(text);
    }
    label.set_xalign(0.0);
    label.set_wrap(true);
    label.set_wrap_mode(pango::WrapMode::WordChar);
    label.set_max_width_chars(80);
    label.set_selectable(true);
    label.set_focusable(false);
    for class in css {
        label.add_css_class(class);
    }
    label
}

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct LspHoverProvider {
        pub editor: glib::WeakRef<EditorView>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for LspHoverProvider {
        const NAME: &'static str = "IndiEditLspHoverProvider";
        type Type = super::LspHoverProvider;
        type Interfaces = (sourceview5::HoverProvider,);
    }

    impl ObjectImpl for LspHoverProvider {}

    impl HoverProviderImpl for LspHoverProvider {
        fn populate_future(
            &self,
            context: &sourceview5::HoverContext,
            display: &sourceview5::HoverDisplay,
        ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<(), glib::Error>> + 'static>> {
            let editor = self.editor.upgrade();
            let display = display.clone();
            let mut iter = context.buffer().start_iter();
            let offset = context.is_iter(&mut iter).then(|| iter.offset());
            Box::pin(async move {
                let nothing = || glib::Error::new(gio::IOErrorEnum::NotFound, "nothing to show");
                let (Some(editor), Some(offset)) = (editor, offset) else { return Err(nothing()) };
                let (problems, text) = hover_at(&editor, offset).await;
                if problems.is_empty() && text.is_none() {
                    return Err(nothing());
                }
                let content = gtk4::Box::new(gtk4::Orientation::Vertical, 6);
                content.set_margin_start(8);
                content.set_margin_end(8);
                content.set_margin_top(6);
                content.set_margin_bottom(6);
                for problem in &problems {
                    let kind = match problem.severity {
                        Severity::Error => "error",
                        Severity::Warning => "warning",
                        Severity::Information | Severity::Hint => "info",
                    };
                    let css: &[&str] = match problem.severity {
                        Severity::Error => &["error"],
                        Severity::Warning => &["warning"],
                        _ => &[],
                    };
                    content.append(&label(&format!("{}: {}", kind, problem.describe()), false, css));
                }
                // An offer to fix the problems, when the server makes fixes.
                let fixes = super::manager().capabilities(&editor).is_some_and(|c| c.code_action);
                if !problems.is_empty() && fixes {
                    let button = gtk4::Button::with_label(&crate::app::with_shortcut("Quick Fix\u{2026}", "win.quick-fix"));
                    button.add_css_class("flat");
                    button.set_halign(gtk4::Align::Start);
                    let target = editor.downgrade();
                    button.connect_clicked(move |_| {
                        if let Some(editor) = target.upgrade() {
                            if let Some(buffer) = editor.text_buffer() {
                                buffer.place_cursor(&buffer.iter_at_offset(offset));
                            }
                            editor.focus_text();
                            let _ = editor.activate_action("win.quick-fix", None);
                        }
                    });
                    content.append(&button);
                }
                if let Some(text) = text {
                    if !problems.is_empty() {
                        content.append(&gtk4::Separator::new(gtk4::Orientation::Horizontal));
                    }
                    content.append(&label(&text, true, &[]));
                }
                display.append(&content);
                Ok(())
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_hover_text_is_cut() {
        assert_eq!(shorten("<b>short</b>"), "<b>short</b>");
        let long = format!("<b>{}</b>", "\u{e9}".repeat(MAX_HOVER_CHARS + 10));
        let cut = shorten(&long);
        assert_eq!(cut.chars().count(), MAX_HOVER_CHARS + 1);
        assert!(cut.ends_with('\u{2026}'));
        assert!(pango::parse_markup(&cut, '\0').is_ok());
    }
}
