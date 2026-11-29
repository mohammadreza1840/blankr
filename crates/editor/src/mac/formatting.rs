//! The note tools: bold, italic, underline, size, alignment, checklists and numbering.
//! Every change goes through the text view so it can be undone and marks the tab edited.

use blankr_core::editing::{self, Edit};
use blankr_core::theme::NOTE_FONT_SIZE;
use blankr_ui::mac::{mtm, ns};
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::msg_send;
use objc2_app_kit::{
    NSFont, NSFontAttributeName, NSFontDescriptorSymbolicTraits, NSFontManager, NSFontTraitMask,
    NSMutableParagraphStyle, NSParagraphStyle, NSParagraphStyleAttributeName, NSTextAlignment, NSTextStorage,
    NSTextView, NSUnderlineStyleAttributeName,
};
use objc2_foundation::{NSAttributedString, NSMutableDictionary, NSNumber, NSRange, NSString};

use super::platform::{Attributes, note_font};

/// The line (with its newline) containing `at`.
pub fn line_at(text: &NSString, at: usize) -> (NSRange, String) {
    let range = text.lineRangeForRange(NSRange::new(at.min(text.length()), 0));
    (range, text.substringWithRange(range).to_string())
}

/// Replaces text with the typing style, as one undoable step.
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

pub fn insert_checklist(view: &NSTextView) {
    let selection = view.selectedRange();
    let text = view.string();
    let previous = (selection.location > 0)
        .then(|| text.substringWithRange(NSRange::new(selection.location - 1, 1)).to_string().chars().next())
        .flatten();
    apply_edit(view, &editing::insert_checklist(previous, selection.location, selection.length));
}

pub fn toggle_numbered(view: &NSTextView) {
    let selection = view.selectedRange();
    let text = view.string();
    let (range, line) = line_at(&text, selection.location);
    let previous = (range.location > 0).then(|| line_at(&text, range.location - 1).1);
    apply_edit(view, &editing::toggle_numbered(&line, range.location, previous.as_deref(), selection.location));
}

/// Wraps an attribute-only change so the text view records it for undo and reports it as
/// an edit (which is what marks the tab as needing a save).
fn edit_attributes(view: &NSTextView, range: NSRange, change: impl FnOnce(&NSTextStorage)) {
    let Some(storage) = (unsafe { view.textStorage() }) else { return };
    if !view.shouldChangeTextInRange_replacementString(range, None) {
        return;
    }
    storage.beginEditing();
    change(&storage);
    storage.endEditing();
    view.didChangeText();
}

/// Each run of one attribute's value within `range`.
fn runs(storage: &NSTextStorage, key: &NSString, range: NSRange) -> Vec<(Option<Retained<AnyObject>>, NSRange)> {
    let mut out = Vec::new();
    let end = range.location + range.length;
    let mut at = range.location;
    while at < end {
        let mut run = NSRange::new(at, 0);
        // SAFETY: `at` is inside the string and `run` is a valid out parameter.
        let value = unsafe {
            storage.attribute_atIndex_longestEffectiveRange_inRange(key, at, &mut run, NSRange::new(at, end - at))
        };
        out.push((value, run));
        at = run.location + run.length.max(1);
    }
    out
}

fn typing_value(view: &NSTextView, key: &NSString) -> Option<Retained<AnyObject>> {
    view.typingAttributes().objectForKey(key)
}

fn set_typing(view: &NSTextView, key: &NSString, value: &AnyObject) {
    let attributes: Retained<Attributes> = view.typingAttributes();
    let changed = NSMutableDictionary::<NSString, AnyObject>::new();
    // SAFETY: copying every entry of a dictionary with the same key and value types.
    changed.addEntriesFromDictionary(&attributes);
    changed.insert(key, value);
    // SAFETY: attribute values of the expected types.
    unsafe { view.setTypingAttributes(&changed) };
}

fn font_of(value: Option<Retained<AnyObject>>) -> Option<Retained<NSFont>> {
    value?.downcast::<NSFont>().ok()
}

fn change_font(view: &NSTextView, change: impl Fn(&NSFontManager, &NSFont) -> Retained<NSFont>) {
    let manager = NSFontManager::sharedFontManager(mtm());
    // SAFETY: AppKit's attribute name constant.
    let key = unsafe { NSFontAttributeName };
    let selection = view.selectedRange();
    if selection.length == 0 {
        let font = font_of(typing_value(view, key)).unwrap_or_else(note_font);
        set_typing(view, key, &change(&manager, &font));
        return;
    }
    edit_attributes(view, selection, |storage| {
        for (value, range) in runs(storage, key, selection) {
            if let Some(font) = font_of(value) {
                // SAFETY: a font value over a range inside the storage.
                unsafe { storage.addAttribute_value_range(key, &change(&manager, &font), range) };
            }
        }
    });
}

fn toggle_trait(view: &NSTextView, has: NSFontDescriptorSymbolicTraits, mask: NSFontTraitMask) {
    change_font(view, |manager, font| {
        if font.fontDescriptor().symbolicTraits().contains(has) {
            manager.convertFont_toNotHaveTrait(font, mask)
        } else {
            manager.convertFont_toHaveTrait(font, mask)
        }
    });
}

pub fn toggle_bold(view: &NSTextView) {
    toggle_trait(view, NSFontDescriptorSymbolicTraits::TraitBold, NSFontTraitMask::BoldFontMask);
}

pub fn toggle_italic(view: &NSTextView) {
    toggle_trait(view, NSFontDescriptorSymbolicTraits::TraitItalic, NSFontTraitMask::ItalicFontMask);
}

pub fn adjust_font_size(view: &NSTextView, delta: f64) {
    change_font(view, |manager, font| manager.convertFont_toSize(font, (font.pointSize() + delta).clamp(8.0, 96.0)));
}

fn number_of(value: Option<Retained<AnyObject>>) -> isize {
    value.and_then(|v| v.downcast::<NSNumber>().ok()).map_or(0, |n| n.integerValue())
}

pub fn toggle_underline(view: &NSTextView) {
    // SAFETY: AppKit's attribute name constant.
    let key = unsafe { NSUnderlineStyleAttributeName };
    let selection = view.selectedRange();
    if selection.length == 0 {
        let on = number_of(typing_value(view, key)) == 0;
        set_typing(view, key, &NSNumber::new_isize(isize::from(on)));
        return;
    }
    edit_attributes(view, selection, |storage| {
        // SAFETY: the selection starts inside the storage; a number value over it.
        unsafe {
            let current = number_of(storage.attribute_atIndex_effectiveRange(key, selection.location, std::ptr::null_mut()));
            storage.addAttribute_value_range(key, &NSNumber::new_isize(isize::from(current == 0)), selection);
        }
    });
}

fn aligned(value: Option<Retained<AnyObject>>, alignment: NSTextAlignment) -> Retained<NSMutableParagraphStyle> {
    let style: Retained<NSMutableParagraphStyle> = match value.and_then(|v| v.downcast::<NSParagraphStyle>().ok()) {
        // SAFETY: the mutable copy of a paragraph style is a mutable paragraph style.
        Some(existing) => unsafe { msg_send![&*existing, mutableCopy] },
        None => NSMutableParagraphStyle::new(),
    };
    style.setAlignment(alignment);
    style
}

pub fn set_alignment(view: &NSTextView, alignment: NSTextAlignment) {
    // SAFETY: AppKit's attribute name constant.
    let key = unsafe { NSParagraphStyleAttributeName };
    let paragraphs = view.string().paragraphRangeForRange(view.selectedRange());
    if paragraphs.length > 0 {
        edit_attributes(view, paragraphs, |storage| {
            for (value, range) in runs(storage, key, paragraphs) {
                // SAFETY: a paragraph style over a range inside the storage.
                unsafe { storage.addAttribute_value_range(key, &aligned(value, alignment), range) };
            }
        });
    }
    let style = aligned(typing_value(view, key), alignment);
    set_typing(view, key, &style);
}

/// What the side panel shows as switched on for the current selection.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct State {
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    pub size: f64,
    pub alignment: NSTextAlignment,
    pub checklist: bool,
    pub numbered: bool,
}

impl Default for State {
    fn default() -> Self {
        State {
            bold: false,
            italic: false,
            underline: false,
            size: NOTE_FONT_SIZE,
            alignment: NSTextAlignment::Left,
            checklist: false,
            numbered: false,
        }
    }
}

/// Reads the state, keeping the previous font and alignment where the text has none.
pub fn state(view: &NSTextView, previous: State) -> State {
    let mut state = previous;
    let selection = view.selectedRange();
    let storage = unsafe { view.textStorage() };
    let attributes = match &storage {
        // SAFETY: the location is inside the storage.
        Some(s) if selection.length > 0 && selection.location < s.length() => unsafe {
            s.attributesAtIndex_effectiveRange(selection.location, std::ptr::null_mut())
        },
        _ => view.typingAttributes(),
    };
    // SAFETY: AppKit's attribute name constants.
    let (font_key, underline_key, paragraph_key) =
        unsafe { (NSFontAttributeName, NSUnderlineStyleAttributeName, NSParagraphStyleAttributeName) };
    if let Some(font) = font_of(attributes.objectForKey(font_key)) {
        let traits = font.fontDescriptor().symbolicTraits();
        state.bold = traits.contains(NSFontDescriptorSymbolicTraits::TraitBold);
        state.italic = traits.contains(NSFontDescriptorSymbolicTraits::TraitItalic);
        state.size = font.pointSize();
    }
    state.underline = number_of(attributes.objectForKey(underline_key)) != 0;
    if let Some(style) = attributes.objectForKey(paragraph_key).and_then(|v| v.downcast::<NSParagraphStyle>().ok()) {
        state.alignment = style.alignment();
    }
    let text = view.string();
    state.checklist = false;
    state.numbered = false;
    if text.length() > 0 {
        let (_, line) = line_at(&text, selection.location.min(text.length() - 1));
        state.checklist = editing::is_checklist_line(&line);
        state.numbered = editing::numbered_prefix(&line).is_some();
    }
    state
}
