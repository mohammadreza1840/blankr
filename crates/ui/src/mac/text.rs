//! Editing helpers for native text views.

use blankr_core::editing::{self, Edit};
use objc2_app_kit::NSTextView;
use objc2_foundation::{NSAttributedString, NSPoint, NSRange};

use super::ns;

/// Applies an edit through the text view, so that it can be undone.
pub fn apply_edit(view: &NSTextView, edit: &Edit) {
    let range = NSRange::new(edit.start, edit.len);
    let insert = ns(&edit.insert);
    if !view.shouldChangeTextInRange_replacementString(range, Some(&insert)) {
        return;
    }
    // SAFETY: typing attributes are valid attributes for new text.
    unsafe {
        let styled = NSAttributedString::new_with_attributes(&insert, &view.typingAttributes());
        if let Some(storage) = view.textStorage() {
            storage.replaceCharactersInRange_withAttributedString(range, &styled);
        }
    }
    view.didChangeText();
    view.setSelectedRange(NSRange::new(edit.caret, 0));
}

/// Ticks or unticks the checklist box at a point in the view. False if there is none.
pub fn toggle_checkbox_at(view: &NSTextView, point: NSPoint) -> bool {
    let index = view.characterIndexForInsertionAtPoint(point);
    let text = view.string();
    for i in [Some(index), index.checked_sub(1)].into_iter().flatten() {
        if i >= text.length() {
            continue;
        }
        let found = text.substringWithRange(NSRange::new(i, 1)).to_string();
        let Some(other) = found.chars().next().and_then(editing::toggled_box) else { continue };
        let selection = view.selectedRange();
        // SAFETY: attributes of an index inside the storage.
        let Some(storage) = (unsafe { view.textStorage() }) else { return false };
        // The box keeps the style it had.
        let style = unsafe { storage.attributesAtIndex_effectiveRange(i, std::ptr::null_mut()) };
        unsafe { view.setTypingAttributes(&style) };
        apply_edit(view, &Edit { start: i, len: 1, insert: other.to_string(), caret: selection.location });
        return true;
    }
    false
}
