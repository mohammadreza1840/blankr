//! Doing things later on the main thread.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

use windows::Win32::Foundation::HWND;
use windows::Win32::UI::WindowsAndMessaging::{KillTimer, SetTimer};

enum Action {
    Once(Box<dyn FnOnce()>),
    Repeat(Rc<dyn Fn()>),
}

thread_local! {
    static TIMERS: RefCell<HashMap<usize, Action>> = RefCell::new(HashMap::new());
}

unsafe extern "system" fn fired(_window: HWND, _message: u32, id: usize, _time: u32) {
    let repeat = TIMERS.with(|timers| match timers.borrow().get(&id) {
        Some(Action::Repeat(action)) => Some(action.clone()),
        _ => None,
    });
    if let Some(action) = repeat {
        return action();
    }
    let once = TIMERS.with(|timers| timers.borrow_mut().remove(&id));
    stop_timer(id);
    if let Some(Action::Once(action)) = once {
        action();
    }
}

fn start(seconds: f64, action: Action) -> usize {
    let milliseconds = (seconds * 1000.0).max(0.0) as u32;
    // SAFETY: a thread timer delivered to this thread's message loop.
    let id = unsafe { SetTimer(None, 0, milliseconds, Some(fired)) };
    TIMERS.with(|timers| timers.borrow_mut().insert(id, action));
    id
}

/// Runs `action` once, after `seconds`.
pub fn after(seconds: f64, action: impl FnOnce() + 'static) -> usize {
    start(seconds, Action::Once(Box::new(action)))
}

/// Runs `action` repeatedly until [`stop_timer`].
pub fn every(seconds: f64, action: impl Fn() + 'static) -> usize {
    start(seconds, Action::Repeat(Rc::new(action)))
}

pub fn stop_timer(id: usize) {
    TIMERS.with(|timers| timers.borrow_mut().remove(&id));
    // SAFETY: a timer this thread created; unknown ids are ignored.
    unsafe {
        let _ = KillTimer(None, id);
    }
}

/// Runs only the last action scheduled once things have been quiet for a moment.
#[derive(Default)]
pub struct Debounce(RefCell<Option<Rc<Cell<usize>>>>);

impl Debounce {
    pub fn schedule(&self, seconds: f64, action: impl FnOnce() + 'static) {
        self.cancel();
        // The id of the waiting timer; zero once it has run, because Windows reuses ids.
        let waiting = Rc::new(Cell::new(0));
        let seen = waiting.clone();
        let id = after(seconds, move || {
            seen.set(0);
            action();
        });
        waiting.set(id);
        *self.0.borrow_mut() = Some(waiting);
    }

    pub fn cancel(&self) {
        if let Some(waiting) = self.0.borrow_mut().take()
            && waiting.get() != 0
        {
            stop_timer(waiting.get());
        }
    }
}
