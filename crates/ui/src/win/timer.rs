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
pub struct Debounce(Cell<Option<usize>>);

impl Debounce {
    pub fn schedule(&self, seconds: f64, action: impl FnOnce() + 'static) {
        self.cancel();
        // A finished timer's id may be reused, so it forgets itself before running.
        let mine = Rc::new(Cell::new(0));
        let seen = mine.clone();
        let id = after(seconds, move || {
            seen.set(0);
            action();
        });
        mine.set(id);
        self.0.set(Some(id));
        PENDING.with(|p| p.borrow_mut().insert(id, mine));
    }

    pub fn cancel(&self) {
        if let Some(id) = self.0.take() {
            let live = PENDING.with(|p| p.borrow_mut().remove(&id)).is_some_and(|m| m.get() == id);
            if live {
                stop_timer(id);
            }
        }
    }
}

thread_local! {
    /// Which debounced timers have not run yet.
    static PENDING: RefCell<HashMap<usize, Rc<Cell<usize>>>> = RefCell::new(HashMap::new());
}
