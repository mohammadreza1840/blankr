//! Keep Awake: asks Windows not to turn the screen off or sleep on its own, the way
//! video players do. Choosing Sleep, closing the lid, shutting down and a critical
//! battery still work, and Windows drops the request if this program ends.

use std::cell::{Cell, RefCell};

use blankr_core::tools::{Choices, Id, Note, Tool};
use blankr_ui::product;
use blankr_ui::win::windows::Win32::Foundation::{CloseHandle, HANDLE};
use blankr_ui::win::windows::Win32::System::Power::{
    ES_DISPLAY_REQUIRED, ES_SYSTEM_REQUIRED, PowerClearRequest, PowerCreateRequest, PowerRequestDisplayRequired,
    PowerRequestSystemRequired, PowerSetRequest, SetThreadExecutionState,
};
use blankr_ui::win::windows::Win32::System::SystemServices::POWER_REQUEST_CONTEXT_VERSION;
use blankr_ui::win::windows::Win32::System::Threading::{
    POWER_REQUEST_CONTEXT_SIMPLE_STRING, REASON_CONTEXT, REASON_CONTEXT_0,
};
use blankr_ui::win::windows::core::PWSTR;
use blankr_ui::win::{every, stop_timer, wide};

/// How often the idle timers are reset, which holds off the screen saver.
const BEAT: f64 = 30.0;

thread_local! {
    static LOCKED: Cell<bool> = const { Cell::new(false) };
}

/// While the screen is locked it is left to turn off as usual.
pub fn session_locked(locked: bool) {
    LOCKED.with(|l| l.set(locked));
}

/// A request that keeps the screen and computer on until dropped.
pub struct Awake(HANDLE);

impl Awake {
    /// `reason` is what `powercfg /requests` shows.
    pub fn display(reason: &str) -> Option<Awake> {
        let mut text = wide(reason);
        let context = REASON_CONTEXT {
            Version: POWER_REQUEST_CONTEXT_VERSION,
            Flags: POWER_REQUEST_CONTEXT_SIMPLE_STRING,
            Reason: REASON_CONTEXT_0 { SimpleReasonString: PWSTR(text.as_mut_ptr()) },
        };
        // SAFETY: the context and its string live for the call, which copies them.
        unsafe {
            let handle = PowerCreateRequest(&context).ok()?;
            let awake = Awake(handle);
            PowerSetRequest(handle, PowerRequestDisplayRequired).ok()?;
            PowerSetRequest(handle, PowerRequestSystemRequired).ok()?;
            Some(awake)
        }
    }
}

impl Drop for Awake {
    fn drop(&mut self) {
        // SAFETY: releasing the request this value made.
        unsafe {
            let _ = PowerClearRequest(self.0, PowerRequestDisplayRequired);
            let _ = PowerClearRequest(self.0, PowerRequestSystemRequired);
            let _ = CloseHandle(self.0);
        }
    }
}

fn beat() {
    if !LOCKED.with(Cell::get) {
        // SAFETY: resets the idle timers once; nothing stays set.
        unsafe {
            SetThreadExecutionState(ES_DISPLAY_REQUIRED | ES_SYSTEM_REQUIRED);
        }
    }
}

#[derive(Default)]
pub struct KeepAwake {
    on: RefCell<Option<(Awake, usize)>>,
}

impl Tool for KeepAwake {
    fn id(&self) -> Id {
        Id::KeepAwake
    }

    fn is_on(&self) -> bool {
        self.on.borrow().is_some()
    }

    fn start(&self, _choices: &Choices) -> Result<(), Note> {
        if self.is_on() {
            return Ok(());
        }
        let awake = Awake::display(&format!("{} Keep Awake", product().name))
            .ok_or_else(|| Note::new("Windows didn't accept the request to stay awake. Try again."))?;
        beat();
        *self.on.borrow_mut() = Some((awake, every(BEAT, beat)));
        Ok(())
    }

    fn stop(&self) {
        if let Some((awake, timer)) = self.on.borrow_mut().take() {
            stop_timer(timer);
            drop(awake);
        }
    }
}
