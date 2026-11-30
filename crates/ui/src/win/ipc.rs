//! Messages between the two programs, through a hidden window each one keeps.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{CloseHandle, HANDLE, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::System::DataExchange::COPYDATASTRUCT;
use windows::Win32::System::Threading::{OpenProcess, PROCESS_SYNCHRONIZE, WaitForSingleObject};
use windows::Win32::UI::WindowsAndMessaging::{
    AllowSetForegroundWindow, FindWindowExW, GetWindowThreadProcessId, SMTO_ABORTIFHUNG, SendMessageTimeoutW,
    WINDOW_EX_STYLE, WM_COPYDATA, WS_OVERLAPPED,
};
use windows::core::{HSTRING, w};

use super::window::{WindowSpec, create_window};
use super::{after, app_id, test_directory};

const MARK: usize = 0x426C_6E6B;

type Observer = Rc<dyn Fn(String)>;

thread_local! {
    static OWN: Cell<isize> = const { Cell::new(0) };
    static OBSERVERS: RefCell<HashMap<String, Observer>> = RefCell::new(HashMap::new());
}

/// Programs are told apart by the title of their message window.
fn title(role: &str) -> HSTRING {
    HSTRING::from(format!("{}.{role}", app_id()))
}

/// Creates this program's message window. `role` is "editor" or "panel".
pub fn listen(role: &str) -> HWND {
    let name = title(role).to_string();
    let hwnd = create_window(
        WindowSpec {
            class: "Blankr.Messages",
            title: &name,
            // Never shown. (A message-only window could not be found by the other program.)
            style: WS_OVERLAPPED,
            ex_style: WINDOW_EX_STYLE::default(),
            frame: RECT::default(),
            parent: None,
        },
        Box::new(|_, message, _, lparam: LPARAM| {
            if message != WM_COPYDATA {
                return None;
            }
            // SAFETY: Windows passes a COPYDATASTRUCT valid for this call.
            let data = unsafe { &*(lparam.0 as *const COPYDATASTRUCT) };
            if data.dwData != MARK || data.lpData.is_null() {
                return None;
            }
            // SAFETY: `cbData` bytes at `lpData`.
            let bytes = unsafe { std::slice::from_raw_parts(data.lpData.cast::<u8>(), data.cbData as usize) };
            let text = String::from_utf8_lossy(bytes).into_owned();
            // Dealt with afterwards, so the sender isn't kept waiting.
            after(0.0, move || {
                let Some((name, value)) = text.split_once('\0') else { return };
                let observer = OBSERVERS.with(|o| o.borrow().get(name).cloned());
                if let Some(observer) = observer {
                    observer(value.to_owned());
                }
            });
            Some(LRESULT(1))
        }),
    );
    OWN.with(|own| own.set(hwnd.0 as isize));
    hwnd
}

pub fn observe(message: &str, action: impl Fn(String) + 'static) {
    OBSERVERS.with(|o| o.borrow_mut().insert(message.to_owned(), Rc::new(action)));
}

fn find(role: &str) -> Vec<HWND> {
    titled(&title(role))
}

fn titled(wanted: &HSTRING) -> Vec<HWND> {
    let own = OWN.with(Cell::get);
    let mut found = Vec::new();
    let mut previous = None;
    // SAFETY: walking the top-level windows of one class.
    while let Ok(window) = unsafe { FindWindowExW(None, previous, w!("Blankr.Messages"), wanted) } {
        if window.0 as isize != own {
            found.push(window);
        }
        previous = Some(window);
    }
    found
}

/// Whether the other program is running.
pub fn running(role: &str) -> bool {
    !find(role).is_empty()
}

/// Whether the other product's panel is running. A test copy looks for a test copy.
pub fn companion_running() -> bool {
    let id = crate::product().companion.id;
    let test = if test_directory().is_some() { ".test" } else { "" };
    !titled(&HSTRING::from(format!("{id}{test}.panel"))).is_empty()
}

/// Waits up to five seconds for something another program is doing.
pub fn wait_until(done: impl Fn() -> bool) {
    for _ in 0..50 {
        if done() {
            return;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// Asks the programs with these roles to quit, sending each its message, and waits until
/// their processes have ended: only then can an installer replace or remove their files.
/// A program saving a long recording is given a minute.
pub fn quit_programs(requests: &[(&str, &str, &str)]) {
    // Found before asking, while their windows are still there.
    let processes: Vec<HANDLE> = requests
        .iter()
        .flat_map(|(role, ..)| find(role))
        .filter_map(|window| {
            let mut id = 0;
            // SAFETY: reads which process owns a window, then opens it only to wait for it.
            unsafe {
                GetWindowThreadProcessId(window, Some(&mut id));
                OpenProcess(PROCESS_SYNCHRONIZE, false, id).ok()
            }
        })
        .collect();
    for (role, message, value) in requests {
        post(role, message, value);
    }
    let deadline = Instant::now() + Duration::from_secs(60);
    for process in processes {
        let left = deadline.saturating_duration_since(Instant::now()).as_millis() as u32;
        // SAFETY: the handle was opened above and is closed once.
        unsafe {
            WaitForSingleObject(process, left);
            let _ = CloseHandle(process);
        }
    }
}

/// Sends a message to the program with that role, if it is running.
pub fn post(role: &str, message: &str, value: &str) {
    let payload = format!("{message}\0{value}");
    let data =
        COPYDATASTRUCT { dwData: MARK, cbData: payload.len() as u32, lpData: payload.as_ptr().cast_mut().cast() };
    for window in find(role) {
        // SAFETY: the structure and its bytes live until the call returns.
        unsafe {
            let mut process = 0;
            GetWindowThreadProcessId(window, Some(&mut process));
            // So it may bring its window forward in answer.
            let _ = AllowSetForegroundWindow(process);
            SendMessageTimeoutW(
                window,
                WM_COPYDATA,
                WPARAM(0),
                LPARAM(std::ptr::from_ref(&data) as isize),
                SMTO_ABORTIFHUNG,
                2000,
                None,
            );
        }
    }
}
