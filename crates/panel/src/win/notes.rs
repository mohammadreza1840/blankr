//! Quick Notes: a row of notes and one plain text area. Everything is saved as you type.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use blankr_core::editing;
use blankr_core::theme::{
    ACCENT, CHROME, EDITOR_BG, IDLE_TAB, Rgba, SECONDARY_TEXT, SELECTED_TAB, SEPARATOR, TERTIARY_TEXT, TEXT,
};
use blankr_store::{Note, Notes};
use blankr_ui::win::richedit::RichEdit;
use blankr_ui::win::windows::Win32::Foundation::{HWND, LRESULT, POINT, WPARAM};
use blankr_ui::win::windows::Win32::Graphics::Gdi::ClientToScreen;
use blankr_ui::win::windows::Win32::UI::HiDpi::GetDpiForSystem;
use blankr_ui::win::windows::Win32::UI::Input::KeyboardAndMouse::{VK_ESCAPE, VK_RETURN};
use blankr_ui::win::windows::Win32::UI::WindowsAndMessaging::*;
use blankr_ui::win::windows::core::w;
use blankr_ui::win::{
    Align, Button, Debounce, Font, MenuItem, NOTE_FACE, Surface, after, blend, client_size, create_control,
    cursor_position, destroy, focus, forget, invalidate, move_window, popup_menu, send, set_colors, set_window_text,
    show, subclass, text_width, themed, tooltip, window_text,
};

use super::page::{Label, Style, paint_label, set_font, set_text, symbol_button, text};

const CHIPS: f64 = 40.0;
const FOOTER: f64 = 32.0;
/// The note text, in points: 13 pixels at normal scaling.
const POINTS: f64 = 9.75;
/// Typing pauses this long before a note is written to disk.
const SAVE_AFTER: f64 = 0.25;
const UNDO_FOR: f64 = 8.0;

#[derive(Default)]
struct Look {
    label: RefCell<String>,
    selected: Cell<bool>,
}

#[derive(Clone)]
struct Chip {
    id: i64,
    look: Rc<Look>,
    button: Button,
}

#[derive(Default)]
struct Strip {
    chips: RefCell<Vec<Chip>>,
    scroll: Cell<i32>,
    scale: Cell<f64>,
}

fn chrome() -> Rgba {
    themed(CHROME)
}

fn chip_width(chip: &Chip, scale: f64) -> i32 {
    let font = if chip.look.selected.get() { Font::semibold(12.0 * scale) } else { Font::ui(12.0 * scale) };
    let text = text_width(&chip.look.label.borrow(), &font).clamp(36.0 * scale, 140.0 * scale);
    (text + 20.0 * scale).round() as i32
}

/// Positions the chips at the current scroll offset.
fn place(strip: &Strip, view: HWND) {
    let scale = strip.scale.get();
    let (width, height) = client_size(view);
    let chips = strip.chips.borrow().clone();
    let gap = (4.0 * scale).round() as i32;
    let total = chips.iter().map(|c| chip_width(c, scale) + gap).sum::<i32>() - gap;
    strip.scroll.set(strip.scroll.get().clamp(0, (total - width).max(0)));
    let mut x = -strip.scroll.get();
    for chip in chips {
        let w = chip_width(&chip, scale);
        chip.button.place(x, 0, w, height.min((28.0 * scale).round() as i32));
        invalidate(chip.button.hwnd);
        x += w + gap;
    }
    invalidate(view);
}

pub struct NotesView {
    pub view: Surface,
    strip_view: Surface,
    strip: Rc<Strip>,
    add: Button,
    text: RichEdit,
    empty: Surface,
    placeholder: HWND,
    footer: Surface,
    status: HWND,
    undo: Button,
    checklist: Button,
    delete: Button,
    scale: Rc<Cell<f64>>,
    field: Cell<Option<(i64, HWND)>>,
    current: Cell<Option<i64>>,
    deleted: Cell<Option<i64>>,
    dirty: Cell<bool>,
    loading: Cell<bool>,
    save: Debounce,
    expiry: Debounce,
}

impl NotesView {
    pub fn new(parent: HWND) -> NotesView {
        let scale = Rc::new(Cell::new(1.0));
        let view = Surface::new(
            parent,
            |canvas| canvas.fill(canvas.bounds(), chrome()),
            |_, message, wparam: WPARAM, _| {
                if message == WM_COMMAND && (wparam.0 >> 16) as u32 == EN_CHANGE {
                    super::with(|app| app.with_notes_view(|view, _| view.text_changed()));
                    return Some(LRESULT(0));
                }
                None
            },
        );
        let strip = Rc::new(Strip::default());
        let wheel = strip.clone();
        let strip_view = Surface::new(
            view.hwnd,
            |canvas| canvas.fill(canvas.bounds(), chrome()),
            move |hwnd, message, wparam: WPARAM, _| {
                if message != WM_MOUSEWHEEL && message != WM_MOUSEHWHEEL {
                    return None;
                }
                // Sideways wheels report the opposite sign.
                let sign = if message == WM_MOUSEWHEEL { -1 } else { 1 };
                wheel.scroll.set(wheel.scroll.get() + sign * i32::from((wparam.0 >> 16) as i16) / 2);
                place(&wheel, hwnd);
                Some(LRESULT(0))
            },
        );
        let add = symbol_button(view.hwnd, "New note", "\u{E710}", 13.0, scale.clone(), chrome).on_click(|| {
            after(0.0, || {
                super::with(|app| app.new_note());
            });
        });
        tooltip(add.hwnd, "New note (Ctrl+N)");

        let text_area = RichEdit::new(view.hwnd);
        text_area.use_plain_text();
        text_area.set_wrapping(true);
        text_area.set_spellcheck(true);
        subclass(
            text_area.hwnd,
            Box::new(move |_, message, _, lparam| match message {
                WM_LBUTTONDOWN => {
                    let point = POINT { x: i32::from(lparam.0 as i16), y: i32::from((lparam.0 >> 16) as i16) };
                    text_area.toggle_checkbox_at(point).then(|| {
                        focus(text_area.hwnd);
                        LRESULT(0)
                    })
                }
                WM_CONTEXTMENU => {
                    context_menu(text_area, lparam.0);
                    Some(LRESULT(0))
                }
                _ => None,
            }),
        );

        let empty =
            Surface::new(view.hwnd, |canvas| canvas.fill(canvas.bounds(), themed(EDITOR_BG)), |_, _, _, _| None);
        let placeholder = text_label(empty.hwnd, "No notes yet. Press + to start one.");

        let footer = Surface::new(
            view.hwnd,
            |canvas| {
                canvas.fill(canvas.bounds(), chrome());
                let mut line = canvas.bounds();
                line.bottom = 1;
                canvas.fill(line, blend(themed(SEPARATOR), chrome()));
            },
            |_, _, _, _| None,
        );
        let status = text(footer.hwnd, "", Style::new(11.0, themed(TERTIARY_TEXT), chrome()));
        let sized = scale.clone();
        let undo = Button::new(footer.hwnd, "Undo delete", move |canvas, state| {
            let scale = sized.get();
            let font = Font::semibold(11.0 * scale);
            let label = Label { text: "Undo delete", font, color: themed(ACCENT), prominent: false, scale };
            paint_label(canvas, state, chrome(), label);
        })
        .on_click(|| {
            super::with(|app| app.with_notes_view(|view, notes| view.undo_delete(notes)));
        });
        tooltip(undo.hwnd, "Bring the deleted note back");
        show(undo.hwnd, false);
        let checklist =
            symbol_button(footer.hwnd, "Checklist", "\u{E9D5}", 13.0, scale.clone(), chrome).on_click(|| {
                super::with(|app| app.with_notes_view(|view, _| view.insert_checklist()));
            });
        tooltip(checklist.hwnd, "Checklist");
        let delete =
            symbol_button(footer.hwnd, "Delete note", "\u{E74D}", 13.0, scale.clone(), chrome).on_click(|| {
                after(0.0, || {
                    super::with(|app| {
                        app.with_notes_view(|view, notes| {
                            if let Some(id) = view.current.get() {
                                view.delete(notes, id);
                            }
                        })
                    });
                });
            });
        tooltip(delete.hwnd, "Delete note");

        NotesView {
            view,
            strip_view,
            strip,
            add,
            text: text_area,
            empty,
            placeholder,
            footer,
            status,
            undo,
            checklist,
            delete,
            scale,
            field: Cell::new(None),
            current: Cell::new(None),
            deleted: Cell::new(None),
            dirty: Cell::new(false),
            loading: Cell::new(false),
            save: Debounce::default(),
            expiry: Debounce::default(),
        }
    }

    pub fn layout(&self, scale: f64) {
        self.scale.set(scale);
        self.strip.scale.set(scale);
        let px = |v: f64| (v * scale).round() as i32;
        let (width, height) = client_size(self.view.hwnd);
        move_window(self.strip_view.hwnd, px(8.0), px(6.0), width - px(52.0), px(28.0));
        place(&self.strip, self.strip_view.hwnd);
        self.add.place(width - px(36.0), px(7.0), px(26.0), px(26.0));
        let (top, bottom) = (px(CHIPS), px(FOOTER));
        let area = (height - top - bottom).max(0);
        move_window(self.text.hwnd, 0, top, width, area);
        // SAFETY: a query.
        let system = f64::from(unsafe { GetDpiForSystem() }.max(96)) / 96.0;
        self.text.set_zoom(scale / system);
        self.text.set_padding(px(10.0), px(12.0), px(8.0), 0);
        move_window(self.empty.hwnd, 0, top, width, area);
        set_font(self.placeholder, 13.0 * scale, 400);
        move_window(self.placeholder, 0, area / 2 - px(30.0), width, px(20.0));
        move_window(self.footer.hwnd, 0, height - bottom, width, bottom);
        set_font(self.status, 11.0 * scale, 400);
        move_window(self.status, px(10.0), px(9.0), px(200.0), px(16.0));
        self.undo.place(width - px(164.0), px(4.0), px(90.0), px(24.0));
        self.checklist.place(width - px(66.0), px(4.0), px(26.0), px(24.0));
        self.delete.place(width - px(36.0), px(4.0), px(26.0), px(24.0));
        self.apply_colors();
    }

    pub fn apply_colors(&self) {
        self.loading.set(true);
        self.text.set_background(themed(EDITOR_BG));
        self.text.set_base_style(NOTE_FACE, POINTS, themed(TEXT));
        self.loading.set(false);
        set_colors(self.placeholder, blend(themed(SECONDARY_TEXT), themed(EDITOR_BG)), themed(EDITOR_BG));
        set_colors(self.status, blend(themed(TERTIARY_TEXT), chrome()), chrome());
    }

    fn say(&self, message: &str) {
        set_text(self.status, message);
    }

    fn failed(&self, what: &str, error: &blankr_store::Error) {
        self.say(&format!("{what}: {error}"));
        eprintln!("Blankr: {what}: {error}");
    }

    /// Shows the selected note and the row of notes.
    pub fn reload(&self, notes: &Notes) {
        let list = match notes.list() {
            Ok(list) => list,
            Err(e) => return self.failed("Couldn't read notes", &e),
        };
        let selected = notes.selected().ok().flatten();
        let note = list.iter().find(|n| Some(n.id) == selected).or_else(|| list.last());
        let changed = note.map(|n| n.id) != self.current.get();
        self.current.set(note.map(|n| n.id));
        if let Some(note) = note {
            if changed || self.text.text() != note.body {
                self.loading.set(true);
                self.text.set_text(&note.body);
                self.text.set_base_style(NOTE_FACE, POINTS, themed(TEXT));
                // Undo must not reach back into another note.
                self.text.empty_undo();
                self.loading.set(false);
                let caret = usize::try_from(note.caret).unwrap_or(0).min(self.text.len());
                self.text.set_selection(caret, 0);
                self.text.scroll_to_caret();
                self.say("Saved");
            }
        } else {
            self.say("");
        }
        let empty = note.is_none();
        show(self.text.hwnd, !empty);
        show(self.empty.hwnd, empty);
        self.checklist.set_enabled(!empty);
        self.delete.set_enabled(!empty);
        self.show_chips(&list);
        if !empty {
            focus(self.text.hwnd);
        }
    }

    fn chip(&self, id: i64) -> Chip {
        let look = Rc::new(Look::default());
        let (painted, scale) = (look.clone(), self.scale.clone());
        let button = Button::new(self.strip_view.hwnd, "Note", move |canvas, state| {
            let scale = scale.get();
            let chrome = chrome();
            canvas.fill(canvas.bounds(), chrome);
            let selected = painted.selected.get();
            let mut under = blend(themed(if selected { SELECTED_TAB } else { IDLE_TAB }), chrome);
            if selected {
                under = blend(Rgba { a: 0.12, ..themed(ACCENT) }, under);
            }
            canvas.round(canvas.bounds(), 5.0 * scale, under);
            if selected {
                canvas.outline(canvas.bounds(), 5.0 * scale, blend(themed(SEPARATOR), chrome), 1.0);
            }
            if state.focused {
                canvas.outline(canvas.bounds(), 5.0 * scale, themed(ACCENT), scale.max(1.0));
            }
            let mut area = canvas.bounds();
            area.left += (8.0 * scale) as i32;
            area.right -= (6.0 * scale) as i32;
            let font = if selected { Font::semibold(12.0 * scale) } else { Font::ui(12.0 * scale) };
            let color = blend(themed(if selected { TEXT } else { SECONDARY_TEXT }), under);
            canvas.text(&painted.label.borrow(), area, &font, color, Align::Left);
        });
        // Each rebuilds or edits the row, so it happens after the click is over.
        let on = move |action: fn(&NotesView, &Notes, i64)| {
            move || {
                after(0.0, move || {
                    super::with(|app| app.with_notes_view(|view, notes| action(view, notes, id)));
                });
            }
        };
        let rename = on(NotesView::start_rename);
        let button =
            button.on_click(on(NotesView::select)).on_double_click(on(NotesView::start_rename)).on_menu(move |at| {
                let items = [MenuItem::new(1, "Rename"), MenuItem::new(2, "Delete")];
                let mut owner = None;
                super::with(|app| owner = app.panel());
                let Some(owner) = owner else { return };
                match popup_menu(owner, at, &items) {
                    Some(1) => rename(),
                    Some(2) => on(NotesView::delete)(),
                    _ => {}
                }
            });
        Chip { id, look, button }
    }

    fn show_chips(&self, list: &[Note]) {
        self.end_rename();
        let same = {
            let chips = self.strip.chips.borrow();
            chips.len() == list.len() && chips.iter().zip(list).all(|(c, n)| c.id == n.id)
        };
        if !same {
            let old = self.strip.chips.take();
            old.iter().for_each(|c| destroy(c.button.hwnd));
            let new = list.iter().map(|n| self.chip(n.id)).collect();
            *self.strip.chips.borrow_mut() = new;
        }
        // Restyled in place, so a double click lands on the same button.
        let chips = self.strip.chips.borrow().clone();
        for (chip, note) in chips.iter().zip(list) {
            *chip.look.label.borrow_mut() = note.label();
            chip.look.selected.set(Some(note.id) == self.current.get());
            set_window_text(chip.button.hwnd, &format!("Note {}", note.label()));
        }
        place(&self.strip, self.strip_view.hwnd);
        self.reveal_selected();
    }

    fn reveal_selected(&self) {
        let scale = self.strip.scale.get();
        let width = client_size(self.strip_view.hwnd).0;
        if width == 0 {
            return;
        }
        let gap = (4.0 * scale).round() as i32;
        let mut x = 0;
        for chip in self.strip.chips.borrow().iter() {
            let w = chip_width(chip, scale);
            if chip.look.selected.get() {
                let scroll = self.strip.scroll.get();
                if x < scroll {
                    self.strip.scroll.set(x);
                } else if x + w > scroll + width {
                    self.strip.scroll.set(x + w - width);
                }
            }
            x += w + gap;
        }
        place(&self.strip, self.strip_view.hwnd);
    }

    pub fn text_changed(&self) {
        if self.loading.get() {
            return;
        }
        self.dirty.set(true);
        self.say("Saving\u{2026}");
        self.save.schedule(SAVE_AFTER, || {
            super::with(|app| {
                app.with_notes_view(|view, notes| {
                    view.flush(notes);
                    // The note's label may follow its first line.
                    view.refresh_chips(notes);
                })
            });
        });
    }

    fn refresh_chips(&self, notes: &Notes) {
        if self.field.get().is_none()
            && let Ok(list) = notes.list()
        {
            self.show_chips(&list);
        }
    }

    /// Writes the current note and cursor position now.
    pub fn flush(&self, notes: &Notes) {
        self.save.cancel();
        let Some(id) = self.current.get() else { return };
        let body = self.text.text();
        let caret = self.text.selection().0;
        match notes.save(id, &body, i64::try_from(caret).unwrap_or(0)) {
            Ok(()) => {
                if self.dirty.replace(false) {
                    self.say("Saved");
                }
            }
            // The text stays on screen and is tried again on the next change.
            Err(e) => self.failed("Not saved yet", &e),
        }
    }

    pub fn create(&self, notes: &Notes) {
        self.flush(notes);
        if let Err(e) = notes.create() {
            return self.failed("Couldn't add a note", &e);
        }
        self.reload(notes);
    }

    pub fn select(&self, notes: &Notes, id: i64) {
        if self.current.get() == Some(id) {
            focus(self.text.hwnd);
            return;
        }
        self.flush(notes);
        let _ = notes.select(id);
        self.reload(notes);
    }

    pub fn select_nth(&self, notes: &Notes, n: usize) {
        if let Some(note) = notes.list().ok().and_then(|list| list.into_iter().nth(n)) {
            self.select(notes, note.id);
        }
    }

    pub fn delete(&self, notes: &Notes, id: i64) {
        self.flush(notes);
        let list = notes.list().unwrap_or_default();
        let at = list.iter().position(|n| n.id == id);
        if let Err(e) = notes.delete(id) {
            return self.failed("Couldn't delete", &e);
        }
        if self.current.get() == Some(id) {
            // Move to the neighbour that takes its place.
            let neighbour = at.and_then(|i| list.get(i + 1).or_else(|| i.checked_sub(1).and_then(|j| list.get(j))));
            if let Some(neighbour) = neighbour {
                let _ = notes.select(neighbour.id);
            }
            self.current.set(None);
        }
        self.reload(notes);
        self.deleted.set(Some(id));
        self.say("Note deleted");
        show(self.undo.hwnd, true);
        self.expiry.schedule(UNDO_FOR, || {
            super::with(|app| app.with_notes_view(|view, _| view.forget_deleted()));
        });
    }

    fn forget_deleted(&self) {
        self.deleted.set(None);
        show(self.undo.hwnd, false);
        self.say("");
    }

    pub fn undo_delete(&self, notes: &Notes) {
        let Some(id) = self.deleted.take() else { return };
        self.flush(notes);
        if let Err(e) = notes.restore(id) {
            return self.failed("Couldn't restore", &e);
        }
        self.expiry.cancel();
        show(self.undo.hwnd, false);
        self.reload(notes);
    }

    pub fn insert_checklist(&self) {
        if self.current.get().is_none() {
            return;
        }
        let (start, length) = self.text.selection();
        let previous = (start > 0).then(|| self.text.text_range(start - 1, 1).chars().next()).flatten();
        self.text.apply(&editing::insert_checklist(previous, start, length));
        focus(self.text.hwnd);
    }

    pub fn is_text(&self, window: HWND) -> bool {
        window == self.text.hwnd
    }

    /// Return continues a checklist or numbered list. True when handled here.
    pub fn insert_newline(&self) -> bool {
        if self.text.is_empty() {
            return false;
        }
        let (start, length) = self.text.selection();
        let (line_start, line) = self.text.line_at(start);
        let Some(edit) = editing::note_newline(&line, line_start, start, length) else { return false };
        self.text.apply(&edit);
        self.text.scroll_to_caret();
        true
    }

    pub fn renaming(&self) -> bool {
        self.field.get().is_some()
    }

    pub fn start_rename(&self, notes: &Notes, id: i64) {
        self.select(notes, id);
        let Ok(list) = notes.list() else { return };
        let Some(note) = list.iter().find(|n| n.id == id) else { return };
        self.end_rename();
        let chip = self.strip.chips.borrow().iter().find(|c| c.id == id).cloned();
        let Some(chip) = chip else { return };
        let scale = self.strip.scale.get();
        let px = |v: f64| (v * scale).round() as i32;
        let style = ES_AUTOHSCROLL as u32 | WS_VISIBLE.0;
        let name = note.title.as_deref().unwrap_or("");
        let field = create_control(w!("EDIT"), name, style, WINDOW_EX_STYLE::default(), self.strip_view.hwnd);
        set_font(field, 12.0 * scale, 500);
        set_colors(field, themed(TEXT), themed(EDITOR_BG));
        let hint = blankr_ui::win::wide(&note.label());
        // EM_SETCUEBANNER
        send(field, 0x1501, 1, hint.as_ptr() as isize);
        subclass(
            field,
            Box::new(|_, message, wparam: WPARAM, _| {
                let key = wparam.0 as u32;
                let keep = match message {
                    WM_KEYDOWN if key == u32::from(VK_RETURN.0) => true,
                    WM_KEYDOWN if key == u32::from(VK_ESCAPE.0) => false,
                    WM_KILLFOCUS => true,
                    // The Enter and Escape characters would only beep.
                    WM_CHAR if key == 13 || key == 27 => return Some(LRESULT(0)),
                    _ => return None,
                };
                after(0.0, move || {
                    super::with(|app| app.with_notes_view(|view, notes| view.finish_rename(notes, keep)));
                });
                None
            }),
        );
        let place = blankr_ui::win::window_rect(chip.button.hwnd);
        let strip = blankr_ui::win::window_rect(self.strip_view.hwnd);
        let width = (place.right - place.left).max(px(110.0));
        let left = (place.left - strip.left).min(client_size(self.strip_view.hwnd).0 - width).max(0);
        move_window(field, left, px(5.0), width, px(18.0));
        show(chip.button.hwnd, false);
        // SAFETY: the field sits above the other chips.
        unsafe {
            let _ = SetWindowPos(field, Some(HWND_TOP), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE);
        }
        self.field.set(Some((id, field)));
        focus(field);
        send(field, 0x00B1, 0, -1); // EM_SETSEL: everything.
    }

    /// Removes the rename field without saving it.
    fn end_rename(&self) {
        let Some((id, field)) = self.field.take() else { return };
        forget(field);
        destroy(field);
        if let Some(chip) = self.strip.chips.borrow().iter().find(|c| c.id == id) {
            show(chip.button.hwnd, true);
        }
    }

    pub fn finish_rename(&self, notes: &Notes, keep: bool) {
        // Taken first: removing the field moves the keyboard, which arrives here again.
        let Some((id, field)) = self.field.get() else { return };
        let name = window_text(field);
        self.end_rename();
        if keep && let Err(e) = notes.rename(id, &name) {
            self.failed("Couldn't rename", &e);
        }
        self.reload(notes);
    }
}

fn text_label(parent: HWND, content: &str) -> HWND {
    let control = text(parent, content, Style::new(13.0, themed(SECONDARY_TEXT), themed(EDITOR_BG)));
    // SAFETY: SS_CENTER on a control of this thread.
    unsafe {
        let style = GetWindowLongPtrW(control, GWL_STYLE);
        SetWindowLongPtrW(control, GWL_STYLE, style | 1);
    }
    control
}

/// The usual editing commands.
fn context_menu(edit: RichEdit, lparam: isize) {
    let at = if lparam == -1 {
        let mut point = edit.position(edit.selection().0);
        // SAFETY: converting a point of this control to the screen.
        unsafe {
            let _ = ClientToScreen(edit.hwnd, &mut point);
        }
        point
    } else {
        cursor_position()
    };
    focus(edit.hwnd);
    let selected = edit.selection().1 > 0;
    let item = |id, title, enabled| MenuItem::Command { id, title, checked: false, enabled };
    let items = [
        item(1, "Undo\tCtrl+Z", edit.can_undo()),
        MenuItem::Separator,
        item(2, "Cut\tCtrl+X", selected),
        item(3, "Copy\tCtrl+C", selected),
        item(4, "Paste\tCtrl+V", true),
        MenuItem::Separator,
        item(5, "Select All\tCtrl+A", true),
    ];
    match popup_menu(edit.hwnd, at, &items) {
        Some(1) => edit.undo(),
        Some(2) => edit.cut(),
        Some(3) => edit.copy(),
        Some(4) => edit.paste_plain(),
        Some(5) => edit.select_all(),
        _ => {}
    }
}
