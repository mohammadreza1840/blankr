//! Reading and writing documents with AppKit, and the text styles. Plain-text files stay
//! plain text; notes that carry formatting are written as RTF so bold, size, underline and
//! alignment survive.

use std::cell::Cell;
use std::io;
use std::path::{Path, PathBuf};
use std::ptr::NonNull;

use blankr_core::highlight::{Role, Token};
use blankr_core::text::{Decoded, decode};
use blankr_core::theme::{CODE_FONT_SIZE, NOTE_FONT_SIZE, code_color};
use blankr_core::workspace::Platform;
use blankr_ui::mac::{dynamic, mtm, ns, user_directory};
use block2::RcBlock;
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, Bool};
use objc2::{AnyThread, ClassType, msg_send};
use objc2_app_kit::{
    NSAttachmentAttributeName, NSAttributedStringAppKitDocumentFormats, NSAttributedStringDocumentFormats, NSColor,
    NSDocumentTypeDocumentAttribute, NSFont, NSFontAttributeName, NSFontDescriptorSymbolicTraits, NSFontManager,
    NSFontTraitMask, NSFontWeightBold, NSFontWeightRegular, NSForegroundColorAttributeName, NSMutableParagraphStyle,
    NSParagraphStyle, NSParagraphStyleAttributeName, NSRTFDTextDocumentType, NSRTFTextDocumentType, NSTextAlignment,
    NSTextStorage, NSUnderlineStyleAttributeName,
};
use objc2_foundation::{
    NSAttributedString, NSAttributedStringEnumerationOptions, NSData, NSDataWritingOptions, NSDate, NSDateFormatter,
    NSDictionary, NSFileWrapperWritingOptions, NSKeyedArchiver, NSKeyedUnarchiver, NSLocale, NSMutableAttributedString,
    NSMutableDictionary, NSNumber, NSRange, NSSearchPathDirectory, NSSize, NSString, NSStringEncoding, NSURL,
    NSUTF8StringEncoding,
};

/// A tab's text with its formatting.
pub type Content = Retained<NSAttributedString>;
pub type Attributes = NSDictionary<NSString, AnyObject>;

const NOTE_SIZE: f64 = NOTE_FONT_SIZE;

pub fn note_font() -> Retained<NSFont> {
    NSFont::systemFontOfSize(NOTE_SIZE)
}

pub fn code_font(bold: bool) -> Retained<NSFont> {
    // SAFETY: AppKit's weight constants.
    let weight = unsafe { if bold { NSFontWeightBold } else { NSFontWeightRegular } };
    NSFont::monospacedSystemFontOfSize_weight(CODE_FONT_SIZE, weight)
}

fn italic_code_font() -> Retained<NSFont> {
    NSFontManager::sharedFontManager(mtm()).convertFont_toHaveTrait(&code_font(false), NSFontTraitMask::ItalicFontMask)
}

pub fn attributes(pairs: &[(&NSString, &AnyObject)]) -> Retained<Attributes> {
    let dictionary = NSMutableDictionary::<NSString, AnyObject>::new();
    for (key, value) in pairs {
        dictionary.insert(*key, value);
    }
    Retained::into_super(dictionary)
}

fn text_attributes(font: &NSFont, paragraph: &NSParagraphStyle) -> Retained<Attributes> {
    // SAFETY: AppKit's attribute name constants.
    let (font_key, color_key, paragraph_key) =
        unsafe { (NSFontAttributeName, NSForegroundColorAttributeName, NSParagraphStyleAttributeName) };
    attributes(&[
        (font_key, font.as_ref()),
        (color_key, NSColor::textColor().as_ref()),
        (paragraph_key, paragraph.as_ref()),
    ])
}

/// The style of a new note.
pub fn note_attributes() -> Retained<Attributes> {
    let paragraph = NSMutableParagraphStyle::new();
    paragraph.setAlignment(NSTextAlignment::Left);
    text_attributes(&note_font(), &paragraph)
}

/// The style of Markdown source and code.
pub fn code_attributes() -> Retained<Attributes> {
    thread_local! {
        static BASE: Retained<Attributes> = {
            let paragraph = NSMutableParagraphStyle::new();
            paragraph.setLineHeightMultiple(1.15);
            let font = code_font(false);
            // Tabs are four character cells. SAFETY: glyph 32 exists in every font.
            let cell: NSSize = unsafe { msg_send![&*font, advancementForGlyph: 32u32] };
            paragraph.setDefaultTabInterval(if cell.width > 0.0 { cell.width * 4.0 } else { 28.0 });
            paragraph.setTabStops(Some(&objc2_foundation::NSArray::new()));
            text_attributes(&font, &paragraph)
        };
    }
    BASE.with(Retained::clone)
}

pub fn attributed(text: &str, attributes: &Attributes) -> Content {
    // SAFETY: the dictionary holds attribute values of the expected types.
    unsafe { NSAttributedString::new_with_attributes(&ns(text), attributes) }
}

fn role_color(role: Role) -> Retained<NSColor> {
    thread_local! {
        static COLORS: std::cell::RefCell<std::collections::HashMap<u8, Retained<NSColor>>> = Default::default();
    }
    COLORS.with(|colors| {
        colors
            .borrow_mut()
            .entry(role as u8)
            .or_insert_with(|| code_color(role).map_or_else(NSColor::textColor, dynamic))
            .clone()
    })
}

/// Restyles the whole storage as code and colors it. Only attributes change; the
/// characters are left exactly as they are.
pub fn apply_highlighting(tokens: &[Token], storage: &NSTextStorage) {
    let length = storage.length();
    let (bold, italic) = (code_font(true), italic_code_font());
    // SAFETY: AppKit's attribute name constants, and values of the matching types over
    // ranges inside the storage.
    unsafe {
        storage.beginEditing();
        storage.setAttributes_range(Some(&code_attributes()), NSRange::new(0, length));
        for token in tokens {
            if token.start + token.len > length {
                break;
            }
            let range = NSRange::new(token.start, token.len);
            storage.addAttribute_value_range(NSForegroundColorAttributeName, &role_color(token.role), range);
            match token.role {
                Role::Heading | Role::Strong => storage.addAttribute_value_range(NSFontAttributeName, &bold, range),
                Role::Emphasis | Role::Comment => storage.addAttribute_value_range(NSFontAttributeName, &italic, range),
                _ => {}
            }
        }
        storage.endEditing();
    }
}

/// Every stretch of equal attributes.
fn each_run(content: &NSAttributedString, mut visit: impl FnMut(&Attributes, NSRange)) {
    let visit: *mut dyn FnMut(&Attributes, NSRange) = &mut visit;
    // SAFETY: the pointer is only used during the synchronous enumeration below.
    let visit: *mut (dyn FnMut(&Attributes, NSRange) + 'static) = unsafe { std::mem::transmute(visit) };
    let block = RcBlock::new(move |attributes: NonNull<Attributes>, range: NSRange, _stop: NonNull<Bool>| {
        // SAFETY: AppKit passes valid attributes; `visit` outlives the enumeration.
        unsafe { (*visit)(attributes.as_ref(), range) };
    });
    // SAFETY: the whole range of the string.
    {
        content.enumerateAttributesInRange_options_usingBlock(
            NSRange::new(0, content.length()),
            NSAttributedStringEnumerationOptions(0),
            &block,
        );
    }
}

fn value<T: ClassType + objc2::DowncastTarget>(attributes: &Attributes, key: &NSString) -> Option<Retained<T>> {
    attributes.objectForKey(key)?.downcast::<T>().ok()
}

/// RTF stores the system font as Helvetica Neue and drops dynamic colors. Map both back
/// so a saved note reopens looking exactly like it did in the editor.
pub(super) fn normalized_after_rtf_read(raw: &NSAttributedString) -> Content {
    let result = NSMutableAttributedString::from_attributed_nsstring(raw);
    let manager = NSFontManager::sharedFontManager(mtm());
    each_run(raw, |attributes, range| {
        // SAFETY: AppKit's attribute name constants and matching value types.
        unsafe {
            match value::<NSFont>(attributes, NSFontAttributeName) {
                None => result.addAttribute_value_range(NSFontAttributeName, &note_font(), range),
                Some(font) => {
                    let family = font.familyName().map(|f| f.to_string()).unwrap_or_default();
                    if family == "Helvetica Neue" || font.fontName().to_string().starts_with(".AppleSystemUIFont") {
                        let traits = font.fontDescriptor().symbolicTraits();
                        let mut system = NSFont::systemFontOfSize(font.pointSize());
                        if traits.contains(NSFontDescriptorSymbolicTraits::TraitBold) {
                            system = manager.convertFont_toHaveTrait(&system, NSFontTraitMask::BoldFontMask);
                        }
                        if traits.contains(NSFontDescriptorSymbolicTraits::TraitItalic) {
                            system = manager.convertFont_toHaveTrait(&system, NSFontTraitMask::ItalicFontMask);
                        }
                        result.addAttribute_value_range(NSFontAttributeName, &system, range);
                    }
                }
            }
            if attributes.objectForKey(NSForegroundColorAttributeName).is_none() {
                result.addAttribute_value_range(NSForegroundColorAttributeName, &NSColor::textColor(), range);
            }
        }
    });
    Retained::into_super(result)
}

/// The editor colors text with the dynamic system text color. Writing it out would bake in
/// black or white, so leave color off and let the reader apply its default.
fn rich_copy(content: &NSAttributedString) -> Retained<NSMutableAttributedString> {
    let copy = NSMutableAttributedString::from_attributed_nsstring(content);
    let text_color = NSColor::textColor();
    each_run(content, |attributes, range| {
        // SAFETY: AppKit's attribute name constant.
        unsafe {
            if value::<NSColor>(attributes, NSForegroundColorAttributeName).is_some_and(|c| *c == *text_color) {
                copy.removeAttribute_range(NSForegroundColorAttributeName, range);
            }
        }
    });
    copy
}

fn rich_data(content: &NSAttributedString, attachments: bool) -> Option<Retained<NSData>> {
    let copy = rich_copy(content);
    // SAFETY: AppKit's document attribute constants.
    unsafe {
        if attachments {
            copy.RTFDFromRange_documentAttributes(NSRange::new(0, copy.length()), &Attributes::new())
        } else {
            let options = attributes(&[(NSDocumentTypeDocumentAttribute, NSRTFTextDocumentType.as_ref())]);
            copy.dataFromRange_documentAttributes_error(NSRange::new(0, copy.length()), &options).ok()
        }
    }
}

fn file_url(path: &Path) -> Option<Retained<NSURL>> {
    Some(NSURL::fileURLWithPath(&ns(path.to_str()?)))
}

fn is_rich_text(path: &Path) -> bool {
    path.extension().is_some_and(|e| e.eq_ignore_ascii_case("rtf") || e.eq_ignore_ascii_case("rtfd"))
}

pub(super) fn has_attachments(content: &NSAttributedString) -> bool {
    let found = Cell::new(false);
    each_run(content, |attributes, _| {
        // SAFETY: AppKit's attachment attribute key.
        if unsafe { attributes.objectForKey(NSAttachmentAttributeName) }.is_some() {
            found.set(true);
        }
    });
    found.get()
}

fn unreadable() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "not readable text")
}

/// Legacy encodings: let Foundation work out which one.
fn read_legacy(url: &NSURL) -> Option<Retained<NSString>> {
    let mut encoding: NSStringEncoding = NSUTF8StringEncoding;
    // SAFETY: `encoding` is a valid out parameter.
    unsafe { NSString::stringWithContentsOfURL_usedEncoding_error(url, &mut encoding) }.ok()
}

pub struct MacPlatform;

impl Platform for MacPlatform {
    type Content = Content;

    fn empty(&self) -> Content {
        NSAttributedString::new()
    }

    fn code_content(&self, text: &str) -> Content {
        attributed(text, &code_attributes())
    }

    fn plain_text(&self, content: &Content) -> String {
        content.string().to_string()
    }

    fn is_empty(&self, content: &Content) -> bool {
        content.length() == 0
    }

    fn has_formatting(&self, content: &Content) -> bool {
        if has_attachments(content) {
            return true;
        }
        let found = Cell::new(false);
        each_run(content, |attributes, _| {
            // SAFETY: AppKit's attribute name constants.
            let (font_key, underline_key, paragraph_key) =
                unsafe { (NSFontAttributeName, NSUnderlineStyleAttributeName, NSParagraphStyleAttributeName) };
            if let Some(font) = value::<NSFont>(attributes, font_key) {
                let traits = font.fontDescriptor().symbolicTraits();
                if traits
                    .intersects(NSFontDescriptorSymbolicTraits::TraitBold | NSFontDescriptorSymbolicTraits::TraitItalic)
                    || font.pointSize() != NOTE_SIZE
                {
                    found.set(true);
                }
            }
            if value::<NSNumber>(attributes, underline_key).is_some_and(|n| n.integerValue() != 0) {
                found.set(true);
            }
            if value::<NSParagraphStyle>(attributes, paragraph_key)
                .is_some_and(|p| p.alignment() != NSTextAlignment::Left && p.alignment() != NSTextAlignment::Natural)
            {
                found.set(true);
            }
        });
        found.get()
    }

    fn rich_text_extension(&self, content: &Content) -> &'static str {
        if has_attachments(content) { "rtfd" } else { "rtf" }
    }

    fn has_attachments(&self, content: &Content) -> bool {
        has_attachments(content)
    }

    fn read_document(&self, path: &Path) -> io::Result<Content> {
        let url = file_url(path).ok_or_else(unreadable)?;
        if is_rich_text(path) {
            if path.extension().is_some_and(|e| e.eq_ignore_ascii_case("rtfd")) && path.is_file() {
                let data = NSData::with_bytes(&std::fs::read(path)?);
                // SAFETY: flattened RTFD contains its attachment file wrappers.
                let raw = unsafe {
                    NSAttributedString::initWithRTFD_documentAttributes(NSAttributedString::alloc(), &data, None)
                }
                .ok_or_else(unreadable)?;
                return Ok(normalized_after_rtf_read(&raw));
            }
            // SAFETY: AppKit's reading option constants.
            let options = unsafe {
                attributes(&[(
                    objc2_app_kit::NSDocumentTypeDocumentOption,
                    if path.is_dir() { NSRTFDTextDocumentType.as_ref() } else { NSRTFTextDocumentType.as_ref() },
                )])
            };
            // SAFETY: options of the expected types; no attributes are returned.
            let raw = unsafe {
                NSAttributedString::initWithURL_options_documentAttributes_error(
                    NSAttributedString::alloc(),
                    &url,
                    &options,
                    None,
                )
            }
            .map_err(|_| unreadable())?;
            return Ok(normalized_after_rtf_read(&raw));
        }
        let data = std::fs::read(path)?;
        let text = match decode(&data) {
            Decoded::Text(text) => ns(&text),
            Decoded::Binary => return Err(unreadable()),
            Decoded::UnknownEncoding => read_legacy(&url).ok_or_else(unreadable)?,
        };
        // SAFETY: the dictionary holds attribute values of the expected types.
        Ok(unsafe { NSAttributedString::new_with_attributes(&text, &note_attributes()) })
    }

    fn write_document(&self, content: &Content, path: &Path) -> io::Result<()> {
        let url = file_url(path).ok_or(io::ErrorKind::InvalidInput)?;
        let failed = |e: Retained<objc2_foundation::NSError>| io::Error::other(e.localizedDescription().to_string());
        if is_rich_text(path) {
            let rtfd = path.extension().is_some_and(|e| e.eq_ignore_ascii_case("rtfd"));
            if !rtfd && has_attachments(content) {
                return Err(io::Error::other("attachments need an RTFD note"));
            }
            if rtfd && path.is_dir() {
                // Keep an existing native RTFD package a package. Flattened NSData
                // cannot atomically replace the directory the user opened.
                let copy = rich_copy(content);
                // SAFETY: the whole attributed string with an empty options dictionary.
                let wrapper = unsafe {
                    copy.RTFDFileWrapperFromRange_documentAttributes(NSRange::new(0, copy.length()), &Attributes::new())
                }
                .ok_or_else(|| io::Error::other("could not create RTFD package"))?;
                return wrapper
                    .writeToURL_options_originalContentsURL_error(&url, NSFileWrapperWritingOptions::Atomic, None)
                    .map_err(failed);
            }
            let data = rich_data(content, rtfd).ok_or_else(|| io::Error::other("could not create rich text"))?;
            data.writeToURL_options_error(&url, NSDataWritingOptions::Atomic).map_err(failed)
        } else {
            // SAFETY: writing a string atomically to a file URL.
            content.string().writeToURL_atomically_encoding_error(&url, true, NSUTF8StringEncoding).map_err(failed)
        }
    }

    fn encode_snapshot(&self, content: &Content) -> Option<Vec<u8>> {
        // SAFETY: attributed strings support secure coding.
        let data =
            unsafe { NSKeyedArchiver::archivedDataWithRootObject_requiringSecureCoding_error(content, true) }.ok()?;
        Some(data.to_vec())
    }

    fn decode_snapshot(&self, data: &[u8]) -> Option<Content> {
        let data = NSData::with_bytes(data);
        // SAFETY: only an attributed string is accepted.
        let object =
            unsafe { NSKeyedUnarchiver::unarchivedObjectOfClass_fromData_error(NSAttributedString::class(), &data) }
                .ok()?;
        object.downcast::<NSAttributedString>().ok()
    }

    fn desktop_directory(&self) -> Option<PathBuf> {
        user_directory(NSSearchPathDirectory::DesktopDirectory).filter(|p| p.is_dir())
    }

    fn timestamp_name(&self) -> String {
        let formatter = NSDateFormatter::new();
        formatter.setLocale(Some(&NSLocale::localeWithLocaleIdentifier(&ns("en_US_POSIX"))));
        formatter.setDateFormat(Some(&ns("yyyy-MM-dd_HH-mm")));
        formatter.stringFromDate(&NSDate::now()).to_string()
    }
}
