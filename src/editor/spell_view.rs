//! Spell checking as you type: misspelled words underlined, and
//! right-clicking one offers spellings, Add to Dictionary, and Ignore.
//!
//! In prose (plain text, Markdown, LaTeX...) every word is checked; in code,
//! only comments and strings, as GtkSourceView's highlighting marks them.
//! Only the part of the document on screen (and some way around it) is
//! checked, so large files cost no more than small ones.

use super::spelling::{self, Installed, Speller};
use gtk4::prelude::*;
use sourceview5::prelude::*;
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::rc::{Rc, Weak};
use std::sync::Arc;
use std::time::Duration;

/// Languages that are prose, checked throughout.
const PROSE: &[&str] = &["markdown", "latex", "rst", "asciidoc", "mallard", "texinfo", "gtk-doc", "dtd"];
/// Lines checked beyond those on screen.
const MARGIN_LINES: i32 = 150;
/// Most suggestions offered.
const SUGGESTIONS: usize = 6;

thread_local! {
    /// Dictionaries read so far, by language, shared by every document.
    static DICTIONARIES: RefCell<HashMap<String, Arc<spelling::Dictionary>>> = RefCell::new(HashMap::new());
    /// Languages being read, and the documents waiting for them.
    static LOADING: RefCell<HashMap<String, Vec<Weak<SpellView>>>> = RefCell::new(HashMap::new());
    /// The user's own words, and words ignored until indiEdit quits.
    static PERSONAL: RefCell<Option<HashSet<String>>> = const { RefCell::new(None) };
    /// Every document, to check again when the user's words change.
    static ALL: RefCell<Vec<Weak<SpellView>>> = const { RefCell::new(Vec::new()) };
    static INSTALLED: RefCell<Option<Vec<Installed>>> = const { RefCell::new(None) };
}

/// The dictionaries installed (looked for once).
pub fn installed() -> Vec<Installed> {
    INSTALLED.with(|i| i.borrow_mut().get_or_insert_with(spelling::installed).clone())
}

thread_local! {
    /// Where the user's words are kept (tests keep theirs elsewhere).
    static PERSONAL_PATH: RefCell<std::path::PathBuf> = RefCell::new(spelling::personal_path());
}

/// Keep the user's words in `path` instead (for tests).
#[cfg(test)]
pub fn use_personal_path(path: std::path::PathBuf) {
    PERSONAL_PATH.with(|p| p.replace(path));
    PERSONAL.with(|p| p.replace(None));
}

fn personal_path() -> std::path::PathBuf {
    PERSONAL_PATH.with(|p| p.borrow().clone())
}

fn personal() -> HashSet<String> {
    PERSONAL.with(|p| p.borrow_mut().get_or_insert_with(|| spelling::load_personal(&personal_path())).clone())
}

/// Add `word` to the user's words, or (if `!keep`) ignore it until indiEdit
/// quits, and check every document again.
fn accept_word(word: &str, keep: bool) {
    let mut words = personal();
    words.insert(word.to_string());
    PERSONAL.with(|p| p.replace(Some(words)));
    if keep {
        if let Err(e) = spelling::add_personal(&personal_path(), word) {
            log::warn!("Could not add {:?} to the dictionary: {}", word, e);
        }
    }
    let all: Vec<Rc<SpellView>> = ALL.with(|a| a.borrow().iter().filter_map(Weak::upgrade).collect());
    for view in all {
        if let Some(speller) = view.speller.borrow_mut().as_mut() {
            *speller = speller.with_personal(personal());
        }
        view.recheck();
    }
}

/// The tag on misspelled words.
pub const MISSPELLED: &str = "misspelled";

/// Underline the misspelled words `view` shows with a wavy red line, bolder
/// than Pango's (whose thickness comes from the font: a hairline). Drawn
/// with the text, in buffer coordinates.
pub fn draw_underlines(view: &gtk4::TextView, snapshot: &gtk4::Snapshot) {
    let buffer = view.buffer();
    let Some(tag) = buffer.tag_table().lookup(MISSPELLED) else { return };
    let visible = view.visible_rect();
    let (mut at, _) = view.line_at_y(visible.y());
    let (mut last, _) = view.line_at_y(visible.y() + visible.height());
    last.forward_to_line_end();
    if !at.has_tag(&tag) && !at.forward_to_tag_toggle(Some(&tag)) {
        return;
    }
    let path = gtk4::gsk::PathBuilder::new();
    let mut thickness: f32 = 0.0;
    while at < last {
        let start = at;
        if !at.forward_to_tag_toggle(Some(&tag)) {
            at = buffer.end_iter();
        }
        // A run per display line the word is on (one, but for wrapping).
        let mut run: Option<(f32, f32, f32)> = None;
        let mut iter = start;
        while iter < at {
            let rect = view.iter_location(&iter);
            let bottom = (rect.y() + rect.height()) as f32;
            let (x, right) = (rect.x() as f32, (rect.x() + rect.width()) as f32);
            thickness = thickness.max((rect.height() as f32 / 9.0).clamp(1.5, 3.5));
            run = match run {
                Some((from, _, y)) if y == bottom => Some((from, right, y)),
                Some(done) => {
                    wave(&path, done, thickness);
                    Some((x, right, bottom))
                }
                None => Some((x, right, bottom)),
            };
            iter.forward_char();
        }
        if let Some(done) = run {
            wave(&path, done, thickness);
        }
        if !at.forward_to_tag_toggle(Some(&tag)) {
            break;
        }
    }
    if thickness > 0.0 {
        let stroke = gtk4::gsk::Stroke::new(thickness);
        stroke.set_line_cap(gtk4::gsk::LineCap::Round);
        stroke.set_line_join(gtk4::gsk::LineJoin::Round);
        snapshot.append_stroke(&path.to_path(), &stroke, &gtk4::gdk::RGBA::new(0.88, 0.11, 0.14, 1.0));
    }
}

/// A wavy line from `x` to `right`, its lowest point at `bottom`.
fn wave(path: &gtk4::gsk::PathBuilder, (x, right, bottom): (f32, f32, f32), thickness: f32) {
    let half = thickness * 1.6 + 1.5;
    let swing = thickness * 1.5;
    let y = bottom - swing / 2.0 - thickness / 2.0;
    path.move_to(x, y);
    let (mut at, mut up) = (x, true);
    while at < right - 0.5 {
        let next = (at + half).min(right);
        let peak = if up { y - swing } else { y + swing };
        path.quad_to((at + next) / 2.0, peak, next, y);
        (at, up) = (next, !up);
    }
}

pub struct SpellView {
    view: sourceview5::View,
    tag: gtk4::TextTag,
    enabled: Cell<bool>,
    /// The language chosen ("" for the user's own).
    language: RefCell<String>,
    speller: RefCell<Option<Speller>>,
    timer: RefCell<Option<glib::SourceId>>,
    /// The right-clicked misspelling: its character range and text (for
    /// tests; the menu's choices carry their own).
    clicked: RefCell<Option<(i32, i32, String)>>,
    /// Where the last edit left the cursor, while it stays there: the word
    /// there is being typed, and is not checked until the cursor moves on.
    last_edit: Cell<Option<i32>>,
    /// The menu a misspelled word's right-click opens (made when first
    /// needed), in place of the text's own.
    popover: RefCell<Option<gtk4::PopoverMenu>>,
}

impl SpellView {
    pub fn new(view: &sourceview5::View, enabled: bool, language: &str) -> Rc<Self> {
        let buffer = view.buffer();
        // Drawn by the view (see `draw_underlines`): Pango's own wavy line
        // is a hairline, easily missed.
        let tag = gtk4::TextTag::builder().name(MISSPELLED).build();
        buffer.tag_table().add(&tag);
        let spell = Rc::new(SpellView {
            view: view.clone(),
            tag,
            enabled: Cell::new(enabled),
            language: RefCell::new(language.to_string()),
            speller: RefCell::new(None),
            timer: RefCell::new(None),
            clicked: RefCell::new(None),
            last_edit: Cell::new(None),
            popover: RefCell::new(None),
        });
        ALL.with(|a| {
            let mut all = a.borrow_mut();
            all.retain(|w| w.strong_count() > 0);
            all.push(Rc::downgrade(&spell));
        });

        // Check again after typing, scrolling, or moving off a word.
        let weak = Rc::downgrade(&spell);
        buffer.connect_changed(move |buffer| {
            if let Some(spell) = weak.upgrade() {
                // The words by the cursor at once, so a word is underlined
                // as it is finished, not when typing pauses; the rest (a
                // paste's, say) once it does.
                spell.check_near(buffer.cursor_position());
                spell.schedule(Duration::from_millis(400));
            }
        });
        // Typing (or deleting) leaves the cursor where the edit was; a click
        // or a key that moves it elsewhere ends the typing.
        let weak = Rc::downgrade(&spell);
        buffer.connect_insert_text(move |_, at, text| {
            if let Some(spell) = weak.upgrade() {
                spell.last_edit.set(Some(at.offset() + text.chars().count() as i32));
            }
        });
        let weak = Rc::downgrade(&spell);
        buffer.connect_delete_range(move |_, start, _| {
            if let Some(spell) = weak.upgrade() {
                spell.last_edit.set(Some(start.offset()));
            }
        });
        let weak = Rc::downgrade(&spell);
        buffer.connect_notify_local(Some("cursor-position"), move |buffer, _| {
            if let Some(spell) = weak.upgrade() {
                if let Some(typed) = spell.last_edit.get().filter(|&at| at != buffer.cursor_position()) {
                    // Moved off the word being typed: it is checked now.
                    spell.last_edit.set(None);
                    spell.check_near(typed);
                }
                spell.schedule(Duration::from_millis(500));
            }
        });
        if let Some(adjustment) = view.vadjustment() {
            let weak = Rc::downgrade(&spell);
            adjustment.connect_value_changed(move |_| {
                if let Some(spell) = weak.upgrade() {
                    spell.schedule(Duration::from_millis(150));
                }
            });
        }
        spell.setup_menu();
        spell.load_dictionary();
        spell
    }

    /// Turn checking on or off for this document.
    pub fn set_enabled(self: &Rc<Self>, enabled: bool) {
        self.enabled.set(enabled);
        if enabled {
            self.load_dictionary();
        }
        self.recheck();
    }

    pub fn enabled(&self) -> bool {
        self.enabled.get()
    }

    /// Check in `language` ("" for the user's own).
    pub fn set_language(self: &Rc<Self>, language: &str) {
        if *self.language.borrow() != language {
            self.language.replace(language.to_string());
            self.speller.replace(None);
            self.load_dictionary();
        }
    }

    /// The language checked in, once its dictionary is read.
    pub fn language(&self) -> Option<String> {
        self.speller.borrow().as_ref().map(|s| s.language.clone())
    }

    fn load_dictionary(self: &Rc<Self>) {
        if !self.enabled.get() || self.speller.borrow().is_some() {
            return;
        }
        let installed = installed();
        let locale = std::env::var("LANG").unwrap_or_default();
        let Some(language) = spelling::pick_language(&installed, &self.language.borrow(), &locale) else { return };
        if let Some(dictionary) = DICTIONARIES.with(|d| d.borrow().get(&language).cloned()) {
            self.speller.replace(Some(Speller::new(language, dictionary, personal())));
            self.recheck();
            return;
        }
        // Read it in the background; documents asking meanwhile wait for it.
        let first = LOADING.with(|l| {
            let mut loading = l.borrow_mut();
            let waiting = loading.entry(language.clone()).or_default();
            waiting.push(Rc::downgrade(self));
            waiting.len() == 1
        });
        if !first {
            return;
        }
        let Some(dictionary) = installed.into_iter().find(|d| d.language == language) else { return };
        glib::MainContext::default().spawn_local(async move {
            let read = gio::spawn_blocking(move || spelling::load(&dictionary)).await;
            let waiting = LOADING.with(|l| l.borrow_mut().remove(&language)).unwrap_or_default();
            let dictionary = match read {
                Ok(Ok(dictionary)) => Arc::new(dictionary),
                Ok(Err(e)) => {
                    log::warn!("Could not read the {} dictionary: {}", language, e);
                    return;
                }
                Err(_) => return,
            };
            DICTIONARIES.with(|d| d.borrow_mut().insert(language.clone(), dictionary.clone()));
            for spell in waiting.iter().filter_map(Weak::upgrade) {
                spell.speller.replace(Some(Speller::new(language.clone(), dictionary.clone(), personal())));
                spell.recheck();
            }
        });
    }

    fn schedule(self: &Rc<Self>, delay: Duration) {
        if !self.enabled.get() {
            return;
        }
        if let Some(timer) = self.timer.take() {
            timer.remove();
        }
        let weak = Rc::downgrade(self);
        let timer = glib::timeout_add_local_once(delay, move || {
            if let Some(spell) = weak.upgrade() {
                spell.timer.replace(None);
                spell.recheck();
            }
        });
        self.timer.replace(Some(timer));
    }

    /// Underline the misspelled words on screen and around it.
    pub fn recheck(&self) {
        let buffer = self.view.buffer();
        let Some(source_buffer) = buffer.downcast_ref::<sourceview5::Buffer>() else { return };
        let speller = self.speller.borrow().clone();
        let (Some(speller), true) = (speller, self.enabled.get()) else {
            buffer.remove_tag(&self.tag, &buffer.start_iter(), &buffer.end_iter());
            return;
        };
        // The lines to check.
        let visible = self.view.visible_rect();
        let (top, _) = self.view.line_at_y(visible.y());
        let (bottom, _) = self.view.line_at_y(visible.y() + visible.height());
        let first = (top.line() - MARGIN_LINES).max(0);
        let last = (bottom.line() + MARGIN_LINES).min(buffer.line_count() - 1);
        let start = buffer.iter_at_line(first).unwrap_or_else(|| buffer.start_iter());
        let mut end = buffer.iter_at_line(last).unwrap_or_else(|| buffer.end_iter());
        end.forward_to_line_end();
        // Comments and strings are known once highlighted.
        source_buffer.ensure_highlight(&start, &end);
        buffer.remove_tag(&self.tag, &start, &end);

        for line in first..=last {
            let Some(line_start) = buffer.iter_at_line(line) else { continue };
            let mut line_end = line_start;
            if !line_end.ends_line() {
                line_end.forward_to_line_end();
            }
            let text = buffer.text(&line_start, &line_end, false);
            self.mark_words(source_buffer, &speller, line_start.offset(), spelling::words(&text));
        }
    }

    /// Check the words within a few characters of character `at`, on its
    /// line, now: those just typed, or just left. A word takes some
    /// microseconds to look up, so this keeps up with typing.
    fn check_near(&self, at: i32) {
        const NEAR: usize = 32;
        let speller = self.speller.borrow().clone();
        let (Some(speller), true) = (speller, self.enabled.get()) else { return };
        let buffer = self.view.buffer();
        let Some(source_buffer) = buffer.downcast_ref::<sourceview5::Buffer>() else { return };
        // Only the text about `at`, not all its line (a paragraph of prose
        // is one line), from a space to a space so no word or web address
        // is read in part.
        let spot = buffer.iter_at_offset(at);
        let mut start = spot;
        start.backward_chars(NEAR as i32 * 2);
        if start.line() != spot.line() {
            start = spot;
            start.set_line_offset(0);
        }
        while !start.starts_line() && {
            let mut before = start;
            before.backward_char();
            !before.char().is_whitespace()
        } {
            start.backward_char();
        }
        let mut end = spot;
        end.forward_chars(NEAR as i32 * 2);
        if end.line() != spot.line() {
            end = spot;
            if !end.ends_line() {
                end.forward_to_line_end();
            }
        }
        while !end.ends_line() && !end.char().is_whitespace() {
            end.forward_char();
        }
        let column = (spot.offset() - start.offset()) as usize;
        let text = buffer.text(&start, &end, false);
        let near: Vec<spelling::Word> = spelling::words(&text)
            .into_iter()
            .filter(|w| w.end + NEAR >= column && w.start <= column + NEAR)
            .collect();
        let (Some(first), Some(last)) = (near.first(), near.last()) else { return };
        let from = buffer.iter_at_offset(start.offset() + first.start as i32);
        let to = buffer.iter_at_offset(start.offset() + last.end as i32);
        source_buffer.ensure_highlight(&from, &to);
        buffer.remove_tag(&self.tag, &from, &to);
        self.mark_words(source_buffer, &speller, start.offset(), near);
    }

    /// Underline the misspelled ones of `words`, found in text starting at
    /// character `line_start` (their underlines there already taken away).
    fn mark_words(
        &self,
        source_buffer: &sourceview5::Buffer,
        speller: &Speller,
        line_start: i32,
        words: impl IntoIterator<Item = spelling::Word>,
    ) {
        let buffer = self.view.buffer();
        let prose = source_buffer.language().map_or(true, |l| PROSE.contains(&l.id().as_str()));
        let cursor = buffer.iter_at_mark(&buffer.get_insert()).offset();
        let typing = self.last_edit.get();
        for word in words {
            let from = buffer.iter_at_offset(line_start + word.start as i32);
            let to = buffer.iter_at_offset(line_start + word.end as i32);
            // Not the word being typed (a word the cursor is only put
            // in, as by a click, is checked).
            let around = |offset: i32| from.offset() <= offset && offset <= to.offset();
            if around(cursor) && typing.is_some_and(around) {
                continue;
            }
            let checked = !source_buffer.iter_has_context_class(&from, "no-spell-check")
                && (prose
                    || source_buffer.iter_has_context_class(&from, "comment")
                    || source_buffer.iter_has_context_class(&from, "string"));
            if checked && !speller.check(&word.text) {
                buffer.apply_tag(&self.tag, &from, &to);
            }
        }
    }

    /// The words underlined now, for tests.
    pub fn misspelled(&self) -> Vec<String> {
        let buffer = self.view.buffer();
        let mut found = Vec::new();
        let mut iter = buffer.start_iter();
        loop {
            if iter.starts_tag(Some(&self.tag)) {
                let mut end = iter;
                end.forward_to_tag_toggle(Some(&self.tag));
                found.push(buffer.text(&iter, &end, false).to_string());
            }
            if !iter.forward_to_tag_toggle(Some(&self.tag)) {
                break;
            }
        }
        found
    }

    /// Spellings in the right-click menu of a misspelled word.
    fn setup_menu(self: &Rc<Self>) {
        let group = gio::SimpleActionGroup::new();
        let weak = Rc::downgrade(self);
        // Each choice carries the word it is for (and where it is), so it
        // acts on that word whatever has happened since the menu opened.
        // (the misspelling's range and text, and the spelling)
        let target = <(i32, i32, String, String) as glib::variant::StaticVariantType>::static_variant_type();
        let replace = gio::SimpleAction::new("replace", Some(&target));
        replace.connect_activate(move |_, value| {
            let Some(spell) = weak.upgrade() else { return };
            if let Some((start, end, word, with)) = value.and_then(|v| v.get::<(i32, i32, String, String)>()) {
                spell.replace(start, end, &word, &with);
            }
        });
        group.add_action(&replace);
        for (name, keep) in [("add", true), ("ignore", false)] {
            let action = gio::SimpleAction::new(name, Some(glib::VariantTy::STRING));
            action.connect_activate(move |_, value| {
                if let Some(word) = value.and_then(|v| v.get::<String>()) {
                    accept_word(&word, keep);
                }
            });
            group.add_action(&action);
        }
        self.view.insert_action_group("spell", Some(&group));

        // A right-click on a misspelled word opens the spelling menu, in
        // place of the text's own (taking the click from it); elsewhere the
        // text's own menu opens as usual.
        let gesture = gtk4::GestureClick::new();
        gesture.set_button(3);
        gesture.set_propagation_phase(gtk4::PropagationPhase::Capture);
        let weak = Rc::downgrade(self);
        gesture.connect_pressed(move |gesture, _, x, y| {
            if weak.upgrade().is_some_and(|spell| spell.open_menu(x, y)) {
                gesture.set_state(gtk4::EventSequenceState::Claimed);
            }
        });
        self.view.add_controller(gesture);
    }

    /// Open the spelling menu at (`x`, `y`) in the view, if a misspelled word
    /// is there: its spellings first, then adding or ignoring it, then the
    /// usual editing commands. Whether it opened.
    fn open_menu(&self, x: f64, y: f64) -> bool {
        let (bx, by) = self.view.window_to_buffer_coords(gtk4::TextWindowType::Widget, x as i32, y as i32);
        let word = self.view.iter_at_location(bx, by).and_then(|iter| self.misspelling_at(&iter));
        self.clicked.replace(word.clone());
        let Some((start, end, word)) = word else { return false };
        let menu = self.menu_for(start, end, &word);
        let popover = self.popover.borrow_mut().get_or_insert_with(|| {
            let popover = gtk4::PopoverMenu::from_model(None::<&gio::MenuModel>);
            popover.set_has_arrow(false);
            popover.set_position(gtk4::PositionType::Bottom);
            popover.set_halign(gtk4::Align::Start);
            popover.set_parent(&self.view);
            popover
        }).clone();
        popover.set_menu_model(Some(&menu));
        popover.set_pointing_to(Some(&gtk4::gdk::Rectangle::new(x as i32, y as i32, 1, 1)));
        popover.popup();
        true
    }

    /// Remove the spelling menu from the view, which is going away.
    pub fn detach(&self) {
        if let Some(popover) = self.popover.take() {
            popover.unparent();
        }
    }

    /// The spelling menu for `word`, from character `start` to `end`.
    fn menu_for(&self, start: i32, end: i32, word: &str) -> gio::Menu {
        let word = word.to_string();
        let speller = self.speller.borrow().clone();
        let suggestions = speller.map(|s| s.suggest(&word, SUGGESTIONS)).unwrap_or_default();
        let spellings = gio::Menu::new();
        if suggestions.is_empty() {
            spellings.append(Some("(No suggestions)"), Some("spell.none"));
        }
        for suggestion in &suggestions {
            let item = gio::MenuItem::new(Some(suggestion), None);
            let target = (start, end, word.clone(), suggestion.clone()).to_variant();
            item.set_action_and_target_value(Some("spell.replace"), Some(&target));
            spellings.append_item(&item);
        }
        let choices = gio::Menu::new();
        let add = gio::MenuItem::new(Some(&format!("Add \u{201c}{}\u{201d} to Dictionary", word)), None);
        add.set_action_and_target_value(Some("spell.add"), Some(&word.to_variant()));
        choices.append_item(&add);
        let ignore = gio::MenuItem::new(Some("Ignore"), None);
        ignore.set_action_and_target_value(Some("spell.ignore"), Some(&word.to_variant()));
        choices.append_item(&ignore);
        // The text view's own commands, as its menu has them.
        let editing = gio::Menu::new();
        editing.append(Some("Cut"), Some("clipboard.cut"));
        editing.append(Some("Copy"), Some("clipboard.copy"));
        editing.append(Some("Paste"), Some("clipboard.paste"));
        editing.append(Some("Select All"), Some("selection.select-all"));
        let menu = gio::Menu::new();
        menu.append_section(None, &spellings);
        menu.append_section(None, &choices);
        menu.append_section(None, &editing);
        menu
    }

    /// The misspelled word at `iter`, if any.
    fn misspelling_at(&self, iter: &gtk4::TextIter) -> Option<(i32, i32, String)> {
        if !iter.has_tag(&self.tag) && !(iter.ends_tag(Some(&self.tag))) {
            return None;
        }
        let mut start = *iter;
        if !start.starts_tag(Some(&self.tag)) {
            start.backward_to_tag_toggle(Some(&self.tag));
        }
        let mut end = start;
        end.forward_to_tag_toggle(Some(&self.tag));
        let word = self.view.buffer().text(&start, &end, false).to_string();
        (!word.is_empty()).then_some((start.offset(), end.offset(), word))
    }

    /// Put `with` in place of `word`, from character `start` to `end`.
    fn replace(&self, start: i32, end: i32, word: &str, with: &str) {
        let buffer = self.view.buffer();
        let mut from = buffer.iter_at_offset(start);
        let mut to = buffer.iter_at_offset(end);
        // Only if the word is still there.
        if buffer.text(&from, &to, false) != word {
            return;
        }
        buffer.begin_user_action();
        buffer.delete(&mut from, &mut to);
        buffer.insert(&mut buffer.iter_at_offset(start), with);
        buffer.end_user_action();
    }

    /// Act as the right-click menu would, for tests: right-click at character
    /// `offset`, then choose a spelling (or None to read the menu's choices).
    #[cfg(test)]
    pub fn right_click(&self, offset: i32) -> Option<String> {
        let iter = self.view.buffer().iter_at_offset(offset);
        let word = self.misspelling_at(&iter);
        self.clicked.replace(word.clone());
        word.map(|(_, _, w)| w)
    }

    /// Right-click character `offset` as the user does, and read the
    /// spellings the menu offers: each one's label and what it carries.
    #[cfg(test)]
    pub fn menu_at(&self, offset: i32) -> Vec<(String, glib::Variant)> {
        let rect = self.view.iter_location(&self.view.buffer().iter_at_offset(offset));
        let (x, y) = self.view.buffer_to_window_coords(gtk4::TextWindowType::Widget, rect.x() + 1, rect.y() + 1);
        if !self.open_menu(x as f64, y as f64) {
            return Vec::new();
        }
        let popover = self.popover.borrow().clone().unwrap();
        popover.popdown();
        let Some(spellings) = popover.menu_model().and_then(|m| m.item_link(0, "section")) else { return Vec::new() };
        (0..spellings.n_items())
            .filter(|&i| {
                spellings.item_attribute_value(i, "action", None).and_then(|a| a.get::<String>()).as_deref()
                    == Some("spell.replace")
            })
            .filter_map(|i| {
                let label = spellings.item_attribute_value(i, "label", None)?.get::<String>()?;
                Some((label, spellings.item_attribute_value(i, "target", None)?))
            })
            .collect()
    }

    #[cfg(test)]
    pub fn suggestions(&self, word: &str) -> Vec<String> {
        self.speller.borrow().as_ref().map(|s| s.suggest(word, SUGGESTIONS)).unwrap_or_default()
    }

    #[cfg(test)]
    pub fn choose(&self, action: &str, value: Option<&str>) {
        match (action, value) {
            ("replace", Some(with)) => {
                if let Some((start, end, word)) = self.clicked.take() {
                    self.replace(start, end, &word, with);
                }
            }
            ("add", _) | ("ignore", _) => {
                let word = self.clicked.borrow().as_ref().map(|(_, _, w)| w.clone());
                if let Some(word) = word {
                    accept_word(&word, action == "add");
                }
            }
            _ => {}
        }
    }
}

