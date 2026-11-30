//! The "Recorder" tab: choose the screen, an area of it, or the microphone and record;
//! pause and stop; then find the file on the Desktop. Also here: bringing what a
//! recording reports back to the panel's thread, and keeping the panel's windows out of
//! the video.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, PoisonError};
use std::time::Duration;

use blankr_core::theme::{ACCENT, IDLE_TAB, Rgba, SECONDARY_TEXT, SELECTED_TAB, SEPARATOR, TERTIARY_TEXT, TEXT, rgb};
use blankr_recorder::session::{Kind, Notice, Phase};
use blankr_recorder::{Display, Event, audio, format_elapsed, text};
use blankr_ui::win::windows::Win32::Foundation::{HWND, LPARAM, RECT, WPARAM};
use blankr_ui::win::windows::Win32::System::Threading::GetCurrentThreadId;
use blankr_ui::win::windows::Win32::UI::WindowsAndMessaging::{
    EnumThreadWindows, GetWindowDisplayAffinity, MSGF_MENU, PostMessageW, SetWindowDisplayAffinity,
    WDA_EXCLUDEFROMCAPTURE, WDA_NONE, WM_APP,
};
use blankr_ui::win::windows::core::BOOL;
use blankr_ui::win::{
    Button, ButtonState, Canvas, Font, Surface, after, icon_font, ink, invalidate, set_window_text, themed, window_fill,
};

use super::app::App;
use super::page::{Column, Dropdown, ScrollPage, Style, backdrop, plain, set_text};
use super::system;

pub const RED: Rgba = rgb(0xE5484D);
pub const ORANGE: Rgba = rgb(0xE8871E);
const MARGIN: f64 = 12.0;
const PADDING: f64 = 14.0;
/// The level display's bars, the space from one to the next, and its height.
const BAR: f64 = 3.0;
const STEP: f64 = 6.0;
const LEVELS_HEIGHT: f64 = 34.0;

// What recordings report

/// Tells the hidden window that events are waiting.
pub const MESSAGE: u32 = WM_APP + 2;
/// Events on their way from the recording and saving threads to the panel's.
static EVENTS: Mutex<Vec<Event>> = Mutex::new(Vec::new());

/// Passes events on to the panel's thread, through its hidden window `hub`.
pub fn listener(hub: HWND) -> impl Fn(Event) + Send + Sync + 'static {
    let hub = hub.0 as isize;
    move |event| {
        EVENTS.lock().unwrap_or_else(PoisonError::into_inner).push(event);
        // SAFETY: posting a message without data to this program's own window.
        unsafe {
            let _ = PostMessageW(Some(HWND(hub as *mut _)), MESSAGE, WPARAM(0), LPARAM(0));
        }
    }
}

pub fn take_events() -> Vec<Event> {
    std::mem::take(&mut *EVENTS.lock().unwrap_or_else(PoisonError::into_inner))
}

// Keeping the panel out of the video

static OUT_OF_CAPTURE: AtomicBool = AtomicBool::new(false);

/// Leaves a window out of every screen capture, or puts it back. True if Windows does
/// so; versions before Windows 10 2004 can't.
pub fn leave_out(window: HWND, out: bool) -> bool {
    let wanted = if out { WDA_EXCLUDEFROMCAPTURE } else { WDA_NONE };
    let mut now = 0;
    // SAFETY: a setting of this program's own window, read back.
    unsafe {
        let _ = SetWindowDisplayAffinity(window, wanted);
        GetWindowDisplayAffinity(window, &mut now).is_ok() && now == wanted.0
    }
}

/// Keeps all of this program's windows out of recordings while one is being made.
pub fn hide_from_capture(on: bool) {
    unsafe extern "system" fn each(window: HWND, on: LPARAM) -> BOOL {
        leave_out(window, on.0 != 0);
        BOOL(1)
    }
    OUT_OF_CAPTURE.store(on, Ordering::Relaxed);
    // SAFETY: the callback only changes a setting of each window.
    unsafe {
        let _ = EnumThreadWindows(GetCurrentThreadId(), Some(each), LPARAM(isize::from(on)));
    }
}

/// A menu opened while recording is kept out too. For `WM_ENTERIDLE`.
pub fn menu_opened(wparam: WPARAM, lparam: LPARAM) {
    if wparam.0 == MSGF_MENU as usize && OUT_OF_CAPTURE.load(Ordering::Relaxed) {
        leave_out(HWND(lparam.0 as *mut _), true);
    }
}

// The page

/// What the page shows, copied so that nothing is borrowed while it is built.
pub struct State {
    /// What is being recorded, or what the Record button records.
    pub kind: Kind,
    /// How loud the sound has been lately, oldest first, from 0 to 1.
    pub levels: Vec<f32>,
    pub phase: Phase,
    pub elapsed: Duration,
    /// The video's size, and whether only an area of the screen is in it.
    pub picture: ((u32, u32), bool),
    pub notice: Option<Notice>,
    /// An area is to be chosen, not the entire screen.
    pub area_mode: bool,
    pub displays: Vec<Display>,
    /// Which of `displays` will be recorded.
    pub chosen: usize,
    /// Windows keeps the panel out of the video.
    pub panel_left_out: bool,
}

pub struct RecorderView {
    pub page: ScrollPage,
    /// The running time, updated without rebuilding the page.
    time: Cell<isize>,
    /// The level display of a recording of sound, likewise.
    meter: RefCell<Option<Meter>>,
}

/// The level display: a window that draws what it was last given.
struct Meter {
    window: HWND,
    heard: Rc<RefCell<Heard>>,
}

#[derive(Default)]
struct Heard {
    levels: Vec<f32>,
    paused: bool,
}

impl RecorderView {
    pub fn new(parent: HWND) -> RecorderView {
        RecorderView { page: ScrollPage::new(parent), time: Cell::new(0), meter: RefCell::default() }
    }

    pub fn rebuild(&self, state: &State, scale: f64) {
        self.time.set(0);
        self.meter.take();
        self.page.build(scale, |c| match state.phase {
            Phase::Ready => ready(c, state),
            Phase::Saving => saving(c),
            _ => {
                let (time, meter) = recording(c, state);
                self.time.set(time.0 as isize);
                *self.meter.borrow_mut() = meter;
            }
        });
    }

    /// Moves the level display on.
    pub fn meter(&self, levels: Vec<f32>) {
        if let Some(meter) = self.meter.borrow().as_ref() {
            meter.heard.borrow_mut().levels = levels;
            invalidate(meter.window);
        }
    }

    /// Shows the time recorded so far.
    pub fn tick(&self, elapsed: Duration) {
        let time = self.time.get();
        if time != 0 {
            set_text(HWND(time as *mut _), &format_elapsed(elapsed));
        }
    }
}

fn later(action: impl FnOnce(&App) + 'static) {
    // Acting rebuilds the page, which removes the control that was used.
    after(0.0, move || {
        super::with(action);
    });
}

/// Text centred across the page.
fn line(c: &mut Column, words: &str, y: f64, style: Style) -> (HWND, f64) {
    let width = c.width() - 2.0 * (MARGIN + 20.0);
    c.centered(words, MARGIN + 20.0, y, width, style)
}

fn ring(canvas: &Canvas, state: ButtonState, radius: f64, scale: f64) {
    if state.focused {
        canvas.outline(canvas.bounds(), radius, themed(ACCENT), scale.max(1.0));
    }
}

fn inset(area: RECT, by: i32) -> RECT {
    RECT { left: area.left + by, top: area.top + by, right: area.right - by, bottom: area.bottom - by }
}

fn ready(c: &mut Column, state: &State) {
    let wash = plain();
    let sound = state.kind == Kind::Audio;
    let kinds = Choice { titles: [text::SCREEN_RECORDING, text::AUDIO_RECORDING], width: 140.0, height: 28.0 };
    segments(c, 14.0, kinds, sound, |app, audio| {
        app.set_capture_kind(if audio { Kind::Audio } else { Kind::Screen });
    });
    if !sound {
        let areas = Choice { titles: [text::WHOLE_SCREEN, text::AREA], width: 112.0, height: 22.0 };
        segments(c, 52.0, areas, state.area_mode, App::set_capture_area_mode);
    }
    // The record button stays put when the kind changes.
    c.y = 108.0;
    if !sound && state.displays.len() > 1 {
        c.y = 88.0;
        c.text_at(text::DISPLAY, 40.0, c.y + 4.0, 60.0, Style::new(12.0, themed(SECONDARY_TEXT), wash));
        let choices = state.displays.iter().map(Display::label).collect();
        let menu = Dropdown { name: text::DISPLAY, choices, selected: state.chosen, wash: plain };
        let width = c.width() - 104.0 - 40.0;
        c.dropdown(menu, 104.0, width, |index| later(move |app| app.set_capture_display(index)));
        c.y += 42.0;
    }

    let title = if state.area_mode && !sound { text::SELECT_AREA } else { text::RECORD };
    let scale = c.scale;
    let record = Button::new(c.view.hwnd, title, move |canvas, state| {
        backdrop(canvas, plain());
        let half = f64::from(canvas.width) / 2.0;
        if state.hover || state.pressed {
            let strength = if state.pressed { 0.22 } else { 0.12 };
            canvas.round(canvas.bounds(), half, Rgba { a: strength, ..RED });
        }
        let outer = inset(canvas.bounds(), (9.0 * scale) as i32);
        canvas.outline(outer, f64::from(outer.right - outer.left) / 2.0, RED, 4.0 * scale);
        let dot = inset(canvas.bounds(), (22.0 * scale) as i32);
        canvas.round(dot, f64::from(dot.right - dot.left) / 2.0, RED);
        ring(canvas, state, half, scale);
    })
    .on_click(|| later(App::record_pressed));
    let middle = c.width() / 2.0;
    c.place(record.hwnd, middle - 40.0, c.y, 80.0, 80.0);
    c.y += 86.0;
    line(c, title, c.y, Style::new(14.0, themed(TEXT), wash).semibold());
    c.y += 30.0;
    let about = if sound { text::ABOUT_AUDIO } else { text::ABOUT };
    let (_, height) = line(c, about, c.y, Style::new(11.0, themed(SECONDARY_TEXT), wash));
    c.y += height + 20.0;

    if let Some(notice) = &state.notice {
        card(c, notice);
    }
}

/// Two choices and the size of each.
struct Choice {
    titles: [&'static str; 2],
    width: f64,
    height: f64,
}

/// Two choices side by side, of which the second or the first is selected.
fn segments(c: &mut Column, top: f64, choice: Choice, second: bool, choose: fn(&App, bool)) {
    let Choice { titles, width, height } = choice;
    let left = (c.width() / 2.0 - width).round();
    let scale = c.scale;
    // Smaller controls have smaller type.
    let size = if height < 26.0 { 11.0 } else { 12.0 };
    c.y = top + height + 4.0;
    c.card(left - 2.0, top, 2.0 * width + 4.0);
    for (index, title) in titles.into_iter().enumerate() {
        let selected = (index == 1) == second;
        let name = if selected { format!("{title}, selected") } else { title.to_owned() };
        let button = Button::new(c.view.hwnd, &name, move |canvas, state| {
            backdrop(canvas, themed(IDLE_TAB));
            let radius = 6.0 * scale;
            if selected {
                canvas.round(canvas.bounds(), radius, themed(SELECTED_TAB));
                canvas.outline(canvas.bounds(), radius, themed(SEPARATOR), 1.0);
            } else if state.hover {
                canvas.round(canvas.bounds(), radius, Rgba { a: 0.06, ..themed(TEXT) });
            }
            let font = if selected { Font::semibold(size * scale) } else { Font::ui(size * scale) };
            let color = themed(if selected { TEXT } else { SECONDARY_TEXT });
            canvas.text(title, canvas.bounds(), &font, ink(color), blankr_ui::win::Align::Center);
            ring(canvas, state, radius, scale);
        })
        .on_click(move || later(move |app| choose(app, index == 1)));
        c.place(button.hwnd, left + width * index as f64, top + 2.0, width, height);
    }
}

/// How the last recording ended, and where its file is.
fn card(c: &mut Column, notice: &Notice) {
    let wash = themed(IDLE_TAB);
    let width = c.width() - 2.0 * MARGIN;
    let (left, inner) = (MARGIN + PADDING, width - 2.0 * PADDING);
    let top = c.y;
    c.y += 12.0;
    let (title, color) = match notice {
        Notice::Saved(_) => (text::SAVED, themed(TEXT)),
        Notice::Recovered(_) => (text::RECOVERED, themed(TEXT)),
        Notice::CutShort(..) => (text::CUT_SHORT, ORANGE),
        Notice::Failed(_) => (text::FAILED, ORANGE),
        Notice::NotStarted(_) => (text::NOT_STARTED, ORANGE),
        // Only macOS asks to record the screen.
        Notice::Permission => (text::PERMISSION_TITLE, ORANGE),
        Notice::MicrophonePermission => (text::MICROPHONE_TITLE, ORANGE),
    };
    let (_, height) = c.text_at(title, left, c.y, inner, Style::new(12.0, color, wash).semibold());
    c.y += height + 4.0;
    let quiet = Style::new(11.0, themed(SECONDARY_TEXT), wash);
    if let Notice::CutShort(_, why) = notice {
        let (_, height) = c.text_at(why, left, c.y, inner, quiet);
        c.y += height + 6.0;
    }
    match notice {
        Notice::Saved(saved) | Notice::Recovered(saved) | Notice::CutShort(saved, _) => {
            let name = saved.file_name().unwrap_or_default().to_string_lossy();
            let (_, height) = c.text_at(&name, left, c.y, inner, quiet);
            c.y += height + 8.0;
            c.button(text::SHOW_WINDOWS, left, move || themed(IDLE_TAB), || later(App::reveal_capture));
            c.y += 28.0;
        }
        Notice::Failed(message) | Notice::NotStarted(message) => {
            let (_, height) = c.text_at(message, left, c.y, inner, quiet);
            c.y += height + 6.0;
        }
        Notice::Permission => {}
        Notice::MicrophonePermission => {
            let (_, height) = c.text_at(text::MICROPHONE_HELP_WINDOWS, left, c.y, inner, quiet);
            c.y += height + 8.0;
            let wash = move || themed(IDLE_TAB);
            c.button(text::ALLOW, left, wash, || later(|_| system::open_microphone_settings()));
            c.y += 28.0;
        }
    }
    c.y += 8.0;
    c.card(MARGIN, top, width);
    c.y += 12.0;
}

/// A round button with a symbol and, under it, its name.
fn control(c: &mut Column, glyph: &'static str, title: &str, middle: f64, tint: Rgba, action: fn(&App)) -> Button {
    let scale = c.scale;
    let button = Button::new(c.view.hwnd, title, move |canvas, state| {
        backdrop(canvas, plain());
        let radius = f64::from(canvas.width) / 2.0;
        canvas.round(canvas.bounds(), radius, themed(SELECTED_TAB));
        canvas.outline(canvas.bounds(), radius, themed(SEPARATOR), 1.0);
        if state.hover || state.pressed {
            let strength = if state.pressed { 0.12 } else { 0.06 };
            canvas.round(canvas.bounds(), radius, Rgba { a: strength, ..themed(TEXT) });
        }
        let color = if state.disabled { ink(themed(TERTIARY_TEXT)) } else { tint };
        canvas.text(glyph, canvas.bounds(), &icon_font(18.0 * scale), color, blankr_ui::win::Align::Center);
        ring(canvas, state, radius, scale);
    })
    .on_click(move || later(action));
    c.place(button.hwnd, middle - 28.0, 214.0, 56.0, 56.0);
    let style = Style::new(12.0, themed(TEXT), plain());
    c.centered(title, middle - 45.0, 276.0, 90.0, style);
    button
}

/// How loud the microphone has been, newest on the right.
fn levels(parent: HWND, heard: Rc<RefCell<Heard>>, scale: f64) -> Surface {
    let seen = heard.clone();
    let window = Surface::new(
        parent,
        move |canvas| {
            canvas.fill(canvas.bounds(), window_fill());
            let heard = seen.borrow();
            let color = if heard.paused { themed(TERTIARY_TEXT) } else { RED };
            let silent = audio::BARS.saturating_sub(heard.levels.len());
            let height = f64::from(canvas.height);
            for bar in 0..audio::BARS {
                let level = bar.checked_sub(silent).and_then(|i| heard.levels.get(i)).copied().unwrap_or(0.0);
                let tall = BAR * scale + f64::from(level) * (height - BAR * scale);
                let (left, top) = (bar as f64 * STEP * scale, (height - tall) / 2.0);
                let area = RECT {
                    left: left.round() as i32,
                    top: top.round() as i32,
                    right: (left + BAR * scale).round() as i32,
                    bottom: (top + tall).round() as i32,
                };
                canvas.round(area, BAR * scale / 2.0, color);
            }
        },
        |_, _, _, _| None,
    );
    // Its name for screen readers.
    set_window_text(window.hwnd, text::LEVEL);
    window
}

/// Returns the label showing the time, and the level display if sound is recorded.
fn recording(c: &mut Column, state: &State) -> (HWND, Option<Meter>) {
    let wash = plain();
    let paused = state.phase == Phase::Paused;
    let (words, color) = match state.phase {
        Phase::Starting => (text::STARTING.to_owned(), themed(SECONDARY_TEXT)),
        Phase::Paused => (format!("\u{275a}\u{275a}  {}", text::PAUSED), ORANGE),
        _ => (format!("\u{25cf}  {}", text::RECORDING), RED),
    };
    line(c, &words, 58.0, Style::new(14.0, color, wash).semibold());
    let style = Style::new(52.0, themed(TEXT), wash).semibold();
    let (time, _) = line(c, &format_elapsed(state.elapsed), 84.0, style);
    let sound = state.kind == Kind::Audio;
    let meter = if sound {
        let heard = Rc::new(RefCell::new(Heard { levels: state.levels.clone(), paused }));
        let window = levels(c.view.hwnd, heard.clone(), c.scale).hwnd;
        let width = (audio::BARS - 1) as f64 * STEP + BAR;
        let left = ((c.width() - width) / 2.0).round();
        c.place(window, left, 162.0, width, LEVELS_HEIGHT);
        Some(Meter { window, heard })
    } else {
        let ((width, height), area) = state.picture;
        let what = if area { text::AREA } else { text::WHOLE_SCREEN };
        let size = format!("{what} \u{b7} {width} \u{d7} {height}");
        line(c, &size, 166.0, Style::new(12.0, themed(SECONDARY_TEXT), wash));
        None
    };

    let middle = c.width() / 2.0;
    let (glyph, title) = if paused { ("\u{E768}", text::RESUME) } else { ("\u{E769}", text::PAUSE) };
    let pause = control(c, glyph, title, middle - 52.0, themed(TEXT), App::pause_capture);
    if state.phase == Phase::Starting {
        pause.set_enabled(false);
    }
    control(c, "\u{E71A}", text::STOP, middle + 52.0, RED, App::stop_capture);
    c.y = 330.0;
    let note = match sound {
        true => Some(text::CARRIES_ON),
        false => state.panel_left_out.then_some(text::NOT_RECORDED),
    };
    if let Some(note) = note {
        let (_, height) = line(c, note, c.y, Style::new(11.0, themed(TERTIARY_TEXT), wash));
        c.y += height + 8.0;
    }
    (time, meter)
}

fn saving(c: &mut Column) {
    line(c, text::SAVING, 150.0, Style::new(14.0, themed(TEXT), plain()).semibold());
    c.y = 190.0;
}
