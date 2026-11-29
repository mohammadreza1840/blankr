//! Shortcuts that open the panel from anywhere.

use blankr_store::Hotkey;
use blankr_ui::win::Modifiers;
use blankr_ui::win::windows::Win32::Foundation::HWND;
use blankr_ui::win::windows::Win32::UI::Input::KeyboardAndMouse::*;

/// Why a shortcut isn't working.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Problem {
    /// Another program holds it.
    Taken,
    /// The keyboard layout uses it to type a character (Ctrl+Alt is AltGr).
    Types,
}

/// Whether Ctrl+Alt with this key types something on the current layout.
fn types_a_character(hotkey: &Hotkey) -> bool {
    if !(hotkey.control && hotkey.option) || hotkey.command {
        return false;
    }
    let mut state = [0u8; 256];
    state[usize::from(VK_CONTROL.0)] = 0x80;
    state[usize::from(VK_MENU.0)] = 0x80;
    if hotkey.shift {
        state[usize::from(VK_SHIFT.0)] = 0x80;
    }
    let mut typed = [0u16; 8];
    // SAFETY: arrays of the documented sizes; flag 4 leaves the keyboard state alone.
    unsafe {
        let layout = GetKeyboardLayout(0);
        let scan = MapVirtualKeyExW(hotkey.code, MAPVK_VK_TO_VSC, Some(layout));
        let result = ToUnicodeEx(hotkey.code, scan, &state, &mut typed, 4, Some(layout));
        result != 0 && (result < 0 || typed[0] >= 0x20)
    }
}

pub fn register(window: HWND, id: i32, hotkey: &Hotkey) -> Result<(), Problem> {
    if types_a_character(hotkey) {
        return Err(Problem::Types);
    }
    let mut modifiers = MOD_NOREPEAT;
    for (held, flag) in
        [(hotkey.control, MOD_CONTROL), (hotkey.option, MOD_ALT), (hotkey.shift, MOD_SHIFT), (hotkey.command, MOD_WIN)]
    {
        if held {
            modifiers |= flag;
        }
    }
    // SAFETY: registering for a window of this thread.
    unsafe { RegisterHotKey(Some(window), id, modifiers, hotkey.code) }.map_err(|_| Problem::Taken)
}

pub fn unregister(window: HWND, id: i32) {
    // SAFETY: unknown ids are ignored.
    unsafe {
        let _ = UnregisterHotKey(Some(window), id);
    }
}

/// A key's name as printed on the keyboard; `None` for modifier keys.
fn key_name(code: u32) -> Option<String> {
    let key = VIRTUAL_KEY(u16::try_from(code).ok()?);
    if matches!(
        key,
        VK_SHIFT
            | VK_CONTROL
            | VK_MENU
            | VK_LSHIFT
            | VK_RSHIFT
            | VK_LCONTROL
            | VK_RCONTROL
            | VK_LMENU
            | VK_RMENU
            | VK_LWIN
            | VK_RWIN
            | VK_CAPITAL
            | VK_NUMLOCK
            | VK_PROCESSKEY
    ) {
        return None;
    }
    match code {
        0x30..=0x39 | 0x41..=0x5A => char::from_u32(code).map(String::from),
        0x70..=0x87 => Some(format!("F{}", code - 0x6F)),
        0x60..=0x69 => Some(format!("Num {}", code - 0x60)),
        0x20 => Some("Space".to_owned()),
        _ => {
            // SAFETY: a buffer of the length passed.
            unsafe {
                let scan = MapVirtualKeyW(code, MAPVK_VK_TO_VSC_EX);
                let extended = i32::from(scan >> 8 == 0xE0 || matches!(code, 0x21..=0x28 | 0x2D | 0x2E));
                let lparam = ((scan & 0xFF) as i32) << 16 | extended << 24;
                let mut name = [0u16; 32];
                let length = GetKeyNameTextW(lparam, &mut name).max(0) as usize;
                (length > 0).then(|| String::from_utf16_lossy(&name[..length]))
            }
        }
    }
}

/// The shortcut made by pressing `code` with these modifiers.
pub fn recorded(code: u32, held: Modifiers) -> Option<Hotkey> {
    Some(Hotkey {
        control: held.control,
        option: held.alt,
        shift: held.shift,
        command: held.win,
        code,
        key: key_name(code)?,
    })
}
