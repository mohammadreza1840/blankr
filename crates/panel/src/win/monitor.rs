//! The System tab: paints the shapes `blankr-monitor` lays out, and reads the computer
//! only while the tab is in view.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
#[cfg(feature = "test-hooks")]
use std::time::Instant;

use blankr_core::theme::{ACCENT, DANGER, GOOD, Pair, Rgba, SECONDARY_TEXT, SEPARATOR, TEXT, WARNING};
use blankr_monitor::scene::{Align as Side, Item, Rect, Scene, Tone, layout};
use blankr_monitor::{INTERVAL, Monitor};
use blankr_ui::win::windows::Win32::Foundation::{HWND, RECT};
use blankr_ui::win::{
    Align, Canvas, Debounce, Font, Surface, client_size, every, ink, invalidate, set_window_text, stop_timer, themed,
    window_fill,
};

use super::page::ScrollPage;

/// The second reading comes early, so the processor figure doesn't wait a full interval.
const FIRST_READING: f64 = 0.6;

pub struct MonitorView {
    pub page: ScrollPage,
    /// The whole page, including what is scrolled out of sight.
    content: Surface,
    scene: Rc<RefCell<Scene>>,
    scale: Rc<Cell<f64>>,
    /// Made the first time the tab is opened.
    monitor: RefCell<Option<Monitor>>,
    /// The repeating timer, while reading.
    reading: Cell<Option<usize>>,
    early: Debounce,
}

impl MonitorView {
    pub fn new(parent: HWND) -> MonitorView {
        let page = ScrollPage::new(parent);
        let scene: Rc<RefCell<Scene>> = Rc::default();
        let scale = Rc::new(Cell::new(1.0));
        let (painted, sized) = (scene.clone(), scale.clone());
        let content = Surface::new(
            page.view.hwnd,
            move |canvas| {
                canvas.fill(canvas.bounds(), window_fill());
                let scale = sized.get();
                for item in &painted.borrow().items {
                    draw(canvas, item, scale);
                }
            },
            |_, _, _, _| None,
        );
        MonitorView {
            page,
            content,
            scene,
            scale,
            monitor: RefCell::new(None),
            reading: Cell::new(None),
            early: Debounce::default(),
        }
    }

    pub fn layout(&self, scale: f64) {
        self.scale.set(scale);
        self.page.layout();
        self.show_reading();
    }

    /// Starts reading, if not already doing so.
    pub fn start(&self) {
        self.page.style_bar();
        if self.reading.get().is_some() {
            return;
        }
        let repeating = every(INTERVAL, || {
            super::with(|app| app.read_system());
        });
        self.reading.set(Some(repeating));
        self.read_if_running();
        self.early.schedule(FIRST_READING, || {
            super::with(|app| app.read_system());
        });
    }

    /// Stops reading altogether.
    pub fn stop(&self) {
        self.early.cancel();
        if let Some(repeating) = self.reading.take() {
            stop_timer(repeating);
            if let Some(monitor) = self.monitor.borrow_mut().as_mut() {
                monitor.pause();
            }
        }
    }

    /// One reading, shown at once. Does nothing once reading has stopped.
    pub fn read_if_running(&self) {
        if self.reading.get().is_none() {
            return;
        }
        #[cfg(feature = "test-hooks")]
        let started = Instant::now();
        self.monitor.borrow_mut().get_or_insert_with(Monitor::new).sample();
        #[cfg(feature = "test-hooks")]
        let took = started.elapsed();
        self.show_reading();
        #[cfg(feature = "test-hooks")]
        {
            eprintln!("system reading: {}", self.scene.borrow().summary);
            eprintln!("system reading time: {:.1} ms", took.as_secs_f64() * 1000.0);
        }
    }

    /// Lays out the latest reading for the page's present width.
    fn show_reading(&self) {
        let scale = self.scale.get();
        let (width, height) = client_size(self.page.view.hwnd);
        if width <= 0 {
            return;
        }
        let lay_out = |pixels: i32| {
            let slot = self.monitor.borrow();
            let monitor = slot.as_ref()?;
            Some(layout(&monitor.machine, &monitor.latest, &monitor.history, f64::from(pixels) / scale))
        };
        let tall = |scene: &Scene| (scene.height * scale).ceil() as i32;
        let Some(mut scene) = lay_out(width) else { return };
        // A page that will scroll is narrower, to leave the scroll bar its room.
        if tall(&scene) > height {
            let Some(narrower) = lay_out(width - self.page.bar_width()) else { return };
            scene = narrower;
        }
        let pixels = tall(&scene);
        // Read out by screen readers.
        set_window_text(self.content.hwnd, &scene.summary);
        *self.scene.borrow_mut() = scene;
        self.page.show_painted(self.content.hwnd, pixels);
        invalidate(self.content.hwnd);
    }
}

fn tone(tone: Tone) -> Rgba {
    let pair: Pair = match tone {
        Tone::Text => TEXT,
        Tone::Quiet => SECONDARY_TEXT,
        Tone::Accent => ACCENT,
        Tone::Good => GOOD,
        Tone::Warning => WARNING,
        Tone::Danger => DANGER,
    };
    themed(pair)
}

/// The faint groove behind a gauge or bar.
fn track() -> Rgba {
    Rgba { a: 0.1, ..themed(TEXT) }
}

fn draw(canvas: &Canvas, item: &Item, scale: f64) {
    let px = |v: f64| (v * scale).round() as i32;
    let area = |r: &Rect| RECT { left: px(r.x), top: px(r.y), right: px(r.x + r.width), bottom: px(r.y + r.height) };
    match item {
        Item::Card(r) => {
            canvas.round(area(r), 10.0 * scale, Rgba { a: 0.035, ..themed(TEXT) });
            canvas.outline(area(r), 10.0 * scale, themed(SEPARATOR), 1.0);
        }
        Item::Text { at, text, size, strong, tone: color, align } => {
            let font = if *strong { Font::semibold(size * scale) } else { Font::ui(size * scale) };
            let align = match align {
                Side::Left => Align::Left,
                Side::Center => Align::Center,
                Side::Right => Align::Right,
            };
            canvas.text(text, area(at), &font, ink(tone(*color)), align);
        }
        Item::Ring { center, radius, thickness, fraction, tone: color } => {
            let center = (center.0 * scale, center.1 * scale);
            let middle = (radius - thickness / 2.0) * scale;
            let width = thickness * scale;
            canvas.arc(center, middle, width, 1.0, track());
            canvas.arc(center, middle, width, fraction.min(1.0), tone(*color));
        }
        Item::Bar { at, fraction, tone: color } => {
            let radius = at.height * scale / 2.0;
            canvas.round(area(at), radius, track());
            if *fraction > 0.0 {
                let width = (at.width * fraction).max(at.height);
                canvas.round(area(&Rect { width, ..*at }), radius, tone(*color));
            }
        }
        Item::Chart { at, values, capacity, tone: color } => {
            let floor = at.y + at.height;
            canvas.fill(area(&Rect { y: floor - 1.0, height: 1.0, ..*at }), track());
            if values.len() < 2 || *capacity < 2 {
                return;
            }
            let step = at.width / (*capacity - 1) as f64;
            let start = at.x + at.width - step * (values.len() - 1) as f64;
            let line: Vec<(f64, f64)> = values
                .iter()
                .enumerate()
                .map(|(i, v)| {
                    let (x, y) = (start + step * i as f64, floor - 1.0 - v * (at.height - 2.0));
                    (x * scale, y * scale)
                })
                .collect();
            let mut under = line.clone();
            under.push(((at.x + at.width) * scale, floor * scale));
            under.push((start * scale, floor * scale));
            canvas.polygon(&under, Rgba { a: 0.14, ..tone(*color) });
            canvas.polyline(&line, tone(*color), 1.5 * scale);
        }
    }
}
