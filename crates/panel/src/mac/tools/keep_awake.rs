//! Keep Awake, using the power assertions macOS provides for video players and the like.
//!
//! An assertion only holds off *idle* sleep: choosing Sleep, closing the lid, shutting
//! down and low-battery protection still happen. macOS drops it by itself if this
//! program ends for any reason.

use std::cell::{Cell, RefCell};
use std::ffi::c_void;
use std::rc::Rc;

use blankr_core::tools::{Choices, Id, Note, Tool};
use blankr_ui::mac::{ns, timer};
use objc2::rc::Retained;
use objc2_app_kit::NSRunningApplication;
use objc2_core_graphics::{CGDisplayIsAsleep, CGMainDisplayID, CGSessionCopyCurrentDictionary};
use objc2_foundation::{NSDictionary, NSString, NSTimer};

#[link(name = "IOKit", kind = "framework")]
unsafe extern "C" {
    fn IOPMAssertionCreateWithName(kind: *const c_void, level: u32, name: *const c_void, id: *mut u32) -> i32;
    fn IOPMAssertionDeclareUserActivity(name: *const c_void, user: i32, id: *mut u32) -> i32;
    fn IOPMAssertionRelease(id: u32) -> i32;
}

const LEVEL_ON: u32 = 255;
/// Well under the shortest screen saver delay macOS offers (one minute).
const HEARTBEAT: f64 = 30.0;

fn cf(string: &NSString) -> *const c_void {
    // NSString and CFString are the same object.
    std::ptr::from_ref(string).cast()
}

/// Keeps the display on (and so the Mac awake) for as long as this value lives.
pub struct Assertion(u32);

impl Assertion {
    pub fn display(reason: &str) -> Option<Assertion> {
        let (kind, name) = (ns("PreventUserIdleDisplaySleep"), ns(reason));
        let mut id = 0;
        // SAFETY: two strings and a valid out parameter.
        let status = unsafe { IOPMAssertionCreateWithName(cf(&kind), LEVEL_ON, cf(&name), &mut id) };
        (status == 0).then_some(Assertion(id))
    }
}

impl Drop for Assertion {
    fn drop(&mut self) {
        // SAFETY: an assertion created above, released once.
        unsafe { IOPMAssertionRelease(self.0) };
    }
}

/// Whether the screen is locked, dark or showing the screen saver, because someone chose
/// that. Pretending to be active would undo it.
fn screen_put_away() -> bool {
    if CGDisplayIsAsleep(CGMainDisplayID()) {
        return true;
    }
    let locked = CGSessionCopyCurrentDictionary().is_some_and(|session| {
        // SAFETY: CFDictionary and NSDictionary are the same object, keyed by strings.
        let session: &NSDictionary<NSString> = unsafe { &*std::ptr::from_ref(&*session).cast() };
        session.objectForKey(&ns("CGSSessionScreenIsLocked")).is_some()
    });
    locked
        || NSRunningApplication::runningApplicationsWithBundleIdentifier(&ns("com.apple.ScreenSaver.Engine")).count()
            > 0
}

struct Held {
    _assertion: Assertion,
    /// Tells macOS someone is there, which holds off the screen saver.
    heartbeat: Retained<NSTimer>,
    activity: Rc<Cell<u32>>,
}

impl Drop for Held {
    fn drop(&mut self) {
        self.heartbeat.invalidate();
        let id = self.activity.get();
        if id != 0 {
            drop(Assertion(id));
        }
    }
}

#[derive(Default)]
pub struct KeepAwake(RefCell<Option<Held>>);

/// How the request to stay awake is listed by macOS.
fn keep_awake_name() -> String {
    format!("{} Keep Awake", blankr_ui::product().name)
}

fn declare_activity(id: &Cell<u32>) {
    if screen_put_away() {
        return;
    }
    let name = ns(&keep_awake_name());
    let mut current = id.get();
    // SAFETY: a string, "local user" activity, and the id to create or refresh.
    if unsafe { IOPMAssertionDeclareUserActivity(cf(&name), 0, &mut current) } == 0 {
        id.set(current);
    }
}

impl Tool for KeepAwake {
    fn id(&self) -> Id {
        Id::KeepAwake
    }

    fn is_on(&self) -> bool {
        self.0.borrow().is_some()
    }

    fn start(&self, _choices: &Choices) -> Result<(), Note> {
        if self.is_on() {
            return Ok(());
        }
        let assertion = Assertion::display(&keep_awake_name())
            .ok_or_else(|| Note::new("macOS didn't accept the request to stay awake."))?;
        let activity = Rc::new(Cell::new(0));
        let shared = activity.clone();
        let heartbeat = timer(HEARTBEAT, true, move || declare_activity(&shared));
        heartbeat.setTolerance(HEARTBEAT / 6.0);
        declare_activity(&activity);
        *self.0.borrow_mut() = Some(Held { _assertion: assertion, heartbeat, activity });
        Ok(())
    }

    fn stop(&self) {
        self.0.borrow_mut().take();
    }
}
