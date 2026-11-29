//! System-wide shortcuts. The old Carbon call is still the one macOS offers for this that
//! needs no permission: the app is told only about its own shortcuts, never other typing.

use std::cell::{Cell, RefCell};
use std::ffi::c_void;

use blankr_store::Hotkey;
use objc2_app_kit::NSEvent;

#[repr(C)]
struct EventType {
    class: u32,
    kind: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct HotKeyId {
    signature: u32,
    id: u32,
}

type Handler = extern "C" fn(*mut c_void, *mut c_void, *mut c_void) -> i32;

#[link(name = "Carbon", kind = "framework")]
unsafe extern "C" {
    fn GetApplicationEventTarget() -> *mut c_void;
    fn InstallEventHandler(
        target: *mut c_void,
        handler: Handler,
        count: usize,
        types: *const EventType,
        user: *mut c_void,
        out: *mut *mut c_void,
    ) -> i32;
    fn RegisterEventHotKey(
        code: u32,
        modifiers: u32,
        id: HotKeyId,
        target: *mut c_void,
        options: u32,
        out: *mut *mut c_void,
    ) -> i32;
    fn UnregisterEventHotKey(hotkey: *mut c_void) -> i32;
    fn GetEventParameter(
        event: *mut c_void,
        name: u32,
        kind: u32,
        actual_kind: *mut u32,
        size: usize,
        actual_size: *mut usize,
        data: *mut c_void,
    ) -> i32;
}

const KEYBOARD: u32 = u32::from_be_bytes(*b"keyb");
const HOT_KEY_PRESSED: u32 = 5;
const DIRECT_OBJECT: u32 = u32::from_be_bytes(*b"----");
const HOT_KEY_ID: u32 = u32::from_be_bytes(*b"hkid");
const SIGNATURE: u32 = u32::from_be_bytes(*b"Blnk");

extern "C" fn pressed(_next: *mut c_void, event: *mut c_void, _user: *mut c_void) -> i32 {
    let mut id = HotKeyId::default();
    // SAFETY: asking the event for its hot key id, into a value of that exact size.
    let status = unsafe {
        GetEventParameter(
            event,
            DIRECT_OBJECT,
            HOT_KEY_ID,
            std::ptr::null_mut(),
            size_of::<HotKeyId>(),
            std::ptr::null_mut(),
            (&raw mut id).cast(),
        )
    };
    if status == 0 && id.signature == SIGNATURE {
        // After the event has been dealt with, on the same thread.
        blankr_ui::mac::after(0.0, move || {
            super::with(|app| app.hotkey(id.id));
        });
    }
    0
}

#[derive(Default)]
pub struct Hotkeys {
    registered: RefCell<Vec<*mut c_void>>,
    listening: Cell<bool>,
}

impl Hotkeys {
    fn listen(&self) {
        if self.listening.replace(true) {
            return;
        }
        let types = [EventType { class: KEYBOARD, kind: HOT_KEY_PRESSED }];
        // SAFETY: the handler is a plain function that lives as long as the program.
        unsafe {
            InstallEventHandler(
                GetApplicationEventTarget(),
                pressed,
                types.len(),
                types.as_ptr(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            );
        }
    }

    /// False when macOS or another program already uses the combination.
    pub fn register(&self, id: u32, hotkey: &Hotkey) -> bool {
        self.listen();
        let held = [(hotkey.command, 0x100), (hotkey.shift, 0x200), (hotkey.option, 0x800), (hotkey.control, 0x1000)];
        let modifiers = held.iter().filter(|(on, _)| *on).fold(0, |all, (_, bit)| all | bit);
        let mut reference = std::ptr::null_mut();
        let name = HotKeyId { signature: SIGNATURE, id };
        // SAFETY: registers one shortcut and receives its reference.
        let status = unsafe {
            RegisterEventHotKey(hotkey.code, modifiers, name, GetApplicationEventTarget(), 0, &raw mut reference)
        };
        if status != 0 || reference.is_null() {
            return false;
        }
        self.registered.borrow_mut().push(reference);
        true
    }

    pub fn unregister_all(&self) {
        for reference in self.registered.take() {
            // SAFETY: a reference returned by RegisterEventHotKey, released once.
            unsafe { UnregisterEventHotKey(reference) };
        }
    }
}

/// How a recorded key is written, such as "V", "Space" or "F5".
pub fn key_name(event: &NSEvent) -> Option<String> {
    let named = match event.keyCode() {
        36 => "\u{21a9}",
        48 => "\u{21e5}",
        49 => "Space",
        51 => "\u{232b}",
        123 => "\u{2190}",
        124 => "\u{2192}",
        125 => "\u{2193}",
        126 => "\u{2191}",
        122 => "F1",
        120 => "F2",
        99 => "F3",
        118 => "F4",
        96 => "F5",
        97 => "F6",
        98 => "F7",
        100 => "F8",
        101 => "F9",
        109 => "F10",
        103 => "F11",
        111 => "F12",
        _ => {
            let typed = event.charactersIgnoringModifiers()?.to_string();
            let key = typed.chars().next().filter(|c| !c.is_control() && !c.is_whitespace())?;
            return Some(key.to_uppercase().collect());
        }
    };
    Some(named.to_owned())
}
