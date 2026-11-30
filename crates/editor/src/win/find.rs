//! Windows' own Find and Replace boxes.

use std::cell::{Cell, RefCell};

use blankr_ui::win::richedit::RichEdit;
use blankr_ui::win::windows::Win32::Foundation::{HWND, LPARAM};
use blankr_ui::win::windows::Win32::UI::Controls::Dialogs::{
    FINDREPLACE_FLAGS, FINDREPLACEW, FR_DIALOGTERM, FR_DOWN, FR_FINDNEXT, FR_MATCHCASE, FR_REPLACE, FR_REPLACEALL,
    FR_WHOLEWORD, FindTextW, ReplaceTextW,
};
use blankr_ui::win::windows::Win32::UI::WindowsAndMessaging::RegisterWindowMessageW;
use blankr_ui::win::windows::core::{PWSTR, w};
use blankr_ui::win::{beep, destroy, focus, from_wide, watch_dialog};

const LENGTH: usize = 512;

/// What the dialog reads and writes while it is open.
struct Dialog {
    request: FINDREPLACEW,
    find: [u16; LENGTH],
    replace: [u16; LENGTH],
}

#[derive(Default)]
pub struct Find {
    dialog: RefCell<Option<Box<Dialog>>>,
    window: Cell<Option<HWND>>,
    /// The last search, for "find next".
    last: RefCell<(String, bool, bool)>,
}

/// The message the dialog sends its owner.
pub fn message() -> u32 {
    // SAFETY: registering returns the same number each time.
    unsafe { RegisterWindowMessageW(w!("commdlg_FindReplace")) }
}

impl Find {
    pub fn open(&self, owner: HWND, edit: RichEdit, replace: bool) {
        self.close();
        let mut dialog = Box::new(Dialog { request: FINDREPLACEW::default(), find: [0; LENGTH], replace: [0; LENGTH] });
        // Starting from the selected words, if any.
        let (start, length) = edit.selection();
        let selected = edit.text_range(start, length.min(LENGTH - 1));
        let seed = if selected.is_empty() || selected.contains('\n') { self.last.borrow().0.clone() } else { selected };
        for (slot, unit) in dialog.find.iter_mut().zip(seed.encode_utf16().take(LENGTH - 1)) {
            *slot = unit;
        }
        dialog.request.lStructSize = size_of::<FINDREPLACEW>() as u32;
        dialog.request.hwndOwner = owner;
        dialog.request.Flags = FR_DOWN;
        dialog.request.lpstrFindWhat = PWSTR(dialog.find.as_mut_ptr());
        dialog.request.wFindWhatLen = LENGTH as u16;
        dialog.request.lpstrReplaceWith = PWSTR(dialog.replace.as_mut_ptr());
        dialog.request.wReplaceWithLen = LENGTH as u16;
        // SAFETY: the structure and buffers live in the box until the dialog closes.
        let window = unsafe {
            if replace && !edit.read_only() {
                ReplaceTextW(&mut dialog.request)
            } else {
                FindTextW(&mut dialog.request)
            }
        };
        if window.is_invalid() {
            return;
        }
        watch_dialog(window);
        self.window.set(Some(window));
        *self.dialog.borrow_mut() = Some(dialog);
    }

    pub fn close(&self) {
        if let Some(window) = self.window.take() {
            destroy(window);
        }
        self.dialog.borrow_mut().take();
    }

    /// Handles the dialog's message.
    pub fn handle(&self, lparam: LPARAM, edit: RichEdit) {
        let request = {
            let dialog = self.dialog.borrow();
            let Some(dialog) = dialog.as_ref() else { return };
            if lparam.0 != std::ptr::from_ref(&dialog.request) as isize {
                return;
            }
            // Read through the pointer, since Windows writes to it.
            // SAFETY: the structure the dialog was given.
            let flags = unsafe { std::ptr::read_volatile(&dialog.request) }.Flags;
            (flags, from_wide(&dialog.find), from_wide(&dialog.replace))
        };
        let (flags, find, replace) = request;
        let has = |flag: FINDREPLACE_FLAGS| flags.0 & flag.0 != 0;
        if has(FR_DIALOGTERM) {
            self.window.set(None);
            self.dialog.borrow_mut().take();
            focus(edit.hwnd);
            return;
        }
        let (case, whole) = (has(FR_MATCHCASE), has(FR_WHOLEWORD));
        *self.last.borrow_mut() = (find.clone(), case, whole);
        // The box stays open while tabs change, and the one now shown may be locked or only
        // being read: nothing may be replaced in it.
        let locked = edit.read_only();
        let matches = |selected: &str| {
            if case { selected == find } else { selected.to_lowercase() == find.to_lowercase() }
        };
        if has(FR_REPLACEALL) {
            if locked {
                beep();
                return;
            }
            let mut from = 0;
            let mut count = 0;
            while let Some((start, length)) = edit.find(&find, from, true, case, whole) {
                edit.set_selection(start, length);
                edit.insert(&replace);
                from = start + replace.encode_utf16().count();
                count += 1;
            }
            if count == 0 {
                beep();
            }
        } else if has(FR_REPLACE) {
            let (start, length) = edit.selection();
            if !locked && matches(&edit.text_range(start, length)) {
                edit.insert(&replace);
            }
            self.search(edit, true, &find, case, whole);
        } else if has(FR_FINDNEXT) {
            self.search(edit, has(FR_DOWN), &find, case, whole);
        }
    }

    /// Selects the next or previous match, wrapping round at the ends.
    fn search(&self, edit: RichEdit, down: bool, find: &str, case: bool, whole: bool) {
        let (start, length) = edit.selection();
        let from = if down { start + length } else { start };
        let wrap = if down { 0 } else { edit.len() };
        let found = edit.find(find, from, down, case, whole).or_else(|| edit.find(find, wrap, down, case, whole));
        match found {
            Some((start, length)) => {
                edit.set_selection(start, length);
                edit.scroll_to_caret();
            }
            None => beep(),
        }
    }

    pub fn again(&self, owner: HWND, edit: RichEdit, down: bool) {
        let (find, case, whole) = self.last.borrow().clone();
        if find.is_empty() {
            self.open(owner, edit, false);
        } else {
            self.search(edit, down, &find, case, whole);
        }
    }

    /// ⌘E on the Mac: search for the selection.
    pub fn use_selection(&self, edit: RichEdit) {
        let (start, length) = edit.selection();
        if length > 0 {
            self.last.borrow_mut().0 = edit.text_range(start, length.min(LENGTH - 1));
        }
    }
}
