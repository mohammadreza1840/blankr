//! The "Recorder" tab: choose the screen, an area of it, or the microphone and record;
//! pause and stop; then find the file on the Desktop.

use std::cell::{Cell, RefCell};
use std::path::Path;

use blankr_recorder::session::{Kind, Notice, Phase, Session};
use blankr_recorder::{audio, format_elapsed, text};
use blankr_ui::mac::{Backdrop, IconButton, Style, font, label, mtm, ns, rect};
use objc2::rc::Retained;
use objc2::runtime::Sel;
use objc2::{DefinedClass, MainThreadOnly, define_class, msg_send, sel};
use objc2_app_kit::{
    NSAccessibility, NSBezierPath, NSButton, NSColor, NSControlSize, NSFont, NSFontWeightMedium, NSFontWeightRegular,
    NSFontWeightSemibold, NSLineBreakMode, NSPopUpButton, NSProgressIndicator, NSProgressIndicatorStyle,
    NSSegmentSwitchTracking, NSSegmentedControl, NSTextAlignment, NSTextField, NSView, NSWorkspace,
};
use objc2_foundation::{NSArray, NSObject, NSObjectProtocol, NSRect, NSSize, NSURL};

use super::app::App;
use super::window::{HEIGHT, WIDTH};

const MARGIN: f64 = 12.0;
const CARD: f64 = WIDTH - 2.0 * MARGIN;
/// The level display's bars, and the space from one to the next.
const BAR: f64 = 3.0;
const STEP: f64 = 6.0;

define_class!(
    // SAFETY: NSObject allows subclassing; this subclass has no Drop.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "BlankrRecorderTarget"]
    struct Target;

    unsafe impl NSObjectProtocol for Target {}

    impl Target {
        // These rebuild the page, removing the sender, so they act afterwards.
        #[unsafe(method(blankrRecorderKind:))]
        fn kind(&self, sender: &NSSegmentedControl) {
            let kind = if sender.selectedSegment() == 1 { Kind::Audio } else { Kind::Screen };
            later(move |app| app.set_capture_kind(kind));
        }

        #[unsafe(method(blankrRecorderMode:))]
        fn mode(&self, sender: &NSSegmentedControl) {
            let area = sender.selectedSegment() == 1;
            later(move |app| app.set_capture_area_mode(area));
        }

        #[unsafe(method(blankrRecorderDisplay:))]
        fn display(&self, sender: &NSPopUpButton) {
            let Ok(index) = usize::try_from(sender.indexOfSelectedItem()) else { return };
            later(move |app| app.set_capture_display(index));
        }

        #[unsafe(method(blankrRecorderReveal:))]
        fn reveal(&self, _sender: &NSButton) {
            later(App::reveal_capture);
        }

        #[unsafe(method(blankrRecorderAllow:))]
        fn allow(&self, _sender: &NSButton) {
            super::system::open_screen_recording_settings();
        }

        #[unsafe(method(blankrRecorderAllowMicrophone:))]
        fn allow_microphone(&self, _sender: &NSButton) {
            super::system::open_microphone_settings();
        }
    }
);

#[derive(Default)]
struct Heard {
    /// Oldest first, from 0 to 1.
    levels: RefCell<Vec<f32>>,
    paused: Cell<bool>,
}

define_class!(
    /// How loud the microphone has been in the last two seconds, newest on the right.
    // SAFETY: NSView allows subclassing; this subclass has no Drop.
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[name = "BlankrLevels"]
    #[ivars = Heard]
    struct Levels;

    unsafe impl NSObjectProtocol for Levels {}

    impl Levels {
        #[unsafe(method(drawRect:))]
        fn draw_rect(&self, _dirty: NSRect) {
            let heard = self.ivars();
            if heard.paused.get() {
                NSColor::tertiaryLabelColor().setFill();
            } else {
                NSColor::systemRedColor().setFill();
            }
            let levels = heard.levels.borrow();
            let height = self.bounds().size.height;
            let silent = audio::BARS.saturating_sub(levels.len());
            for bar in 0..audio::BARS {
                let level = bar.checked_sub(silent).and_then(|i| levels.get(i)).copied().unwrap_or(0.0);
                let tall = BAR + f64::from(level) * (height - BAR);
                let place = rect(bar as f64 * STEP, (height - tall) / 2.0, BAR, tall);
                NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(place, BAR / 2.0, BAR / 2.0).fill();
            }
        }
    }
);

impl Levels {
    fn new() -> Retained<Levels> {
        let this = Levels::alloc(mtm()).set_ivars(Heard::default());
        // SAFETY: NSView's designated initializer.
        let this: Retained<Levels> = unsafe { msg_send![super(this), initWithFrame: NSRect::ZERO] };
        this.setAccessibilityElement(true);
        this.setAccessibilityLabel(Some(&ns(text::LEVEL)));
        this
    }

    fn show(&self, session: &Session) {
        *self.ivars().levels.borrow_mut() = session.levels();
        self.ivars().paused.set(session.phase() == Phase::Paused);
        self.setNeedsDisplay(true);
    }
}

fn later(action: impl FnOnce(&App) + 'static) {
    blankr_ui::mac::after(0.0, move || {
        super::with(action);
    });
}

/// Shows a saved recording in Finder.
pub fn reveal(saved: &Path) {
    let url = NSURL::fileURLWithPath(&ns(&saved.to_string_lossy()));
    NSWorkspace::sharedWorkspace().activateFileViewerSelectingURLs(&NSArray::from_retained_slice(&[url]));
}

fn centered(words: &str, face: &NSFont, color: &NSColor, y: f64, height: f64) -> Retained<NSTextField> {
    let field = label(words, face, color);
    field.setAlignment(NSTextAlignment::Center);
    field.setFrame(rect(MARGIN, y, CARD, height));
    field
}

fn wrapped(words: &str, color: &NSColor, width: f64) -> (Retained<NSTextField>, f64) {
    let field = NSTextField::wrappingLabelWithString(&ns(words), mtm());
    // SAFETY: AppKit's weight constant.
    field.setFont(Some(&font(11.0, unsafe { NSFontWeightRegular })));
    field.setTextColor(Some(color));
    field.setSelectable(false);
    field.setPreferredMaxLayoutWidth(width);
    let height = field.sizeThatFits(NSSize::new(width, 1000.0)).height.ceil();
    (field, height)
}

pub struct RecorderView {
    pub view: Retained<Backdrop>,
    target: Retained<Target>,
    /// The running time, updated without rebuilding the page.
    time: RefCell<Option<Retained<NSTextField>>>,
    /// The level display of a recording of sound, likewise.
    levels: RefCell<Option<Retained<Levels>>>,
}

impl RecorderView {
    pub fn new() -> RecorderView {
        let view = Backdrop::new(None, &[]);
        view.setFrame(rect(0.0, 0.0, WIDTH, HEIGHT - 44.0));
        // SAFETY: plain NSObject initialization.
        let target: Retained<Target> = unsafe { msg_send![Target::alloc(mtm()), init] };
        RecorderView { view, target, time: RefCell::new(None), levels: RefCell::new(None) }
    }

    /// The page's contents as they are now, for tests.
    #[cfg(feature = "test-hooks")]
    pub fn page(&self) -> &NSView {
        &self.view
    }

    pub fn rebuild(&self, app: &App) {
        let page = Backdrop::new(None, &[]);
        page.setFrame(rect(0.0, 0.0, WIDTH, HEIGHT - 44.0));
        *self.time.borrow_mut() = None;
        *self.levels.borrow_mut() = None;
        let session = app.capture();
        match session.phase() {
            Phase::Ready => self.ready(app, &session, &page),
            Phase::Saving => saving(&page),
            _ => self.recording(&session, &page),
        }
        drop(session);
        for old in self.view.subviews() {
            old.removeFromSuperview();
        }
        self.view.addSubview(&page);
    }

    /// Shows the time recorded so far.
    pub fn tick(&self, session: &Session) {
        if let Some(time) = self.time.borrow().as_ref() {
            time.setStringValue(&ns(&format_elapsed(session.elapsed())));
        }
    }

    /// Moves the level display on.
    pub fn meter(&self, session: &Session) {
        if let Some(levels) = self.levels.borrow().as_ref() {
            levels.show(session);
        }
    }

    /// A centred control with two choices, of which `chosen` is selected.
    fn choice(&self, words: [&str; 2], chosen: bool, action: Sel, width: f64) -> Retained<NSSegmentedControl> {
        let choices = NSArray::from_retained_slice(&[ns(words[0]), ns(words[1])]);
        // SAFETY: the target implements the action and outlives the page.
        let control = unsafe {
            NSSegmentedControl::segmentedControlWithLabels_trackingMode_target_action(
                &choices,
                NSSegmentSwitchTracking::SelectOne,
                Some(&self.target),
                Some(action),
                mtm(),
            )
        };
        control.setSelectedSegment(isize::from(chosen));
        for segment in 0..2 {
            control.setWidth_forSegment(width, segment);
        }
        control
    }

    fn ready(&self, app: &App, session: &Session, page: &NSView) {
        // SAFETY: AppKit's weight constants.
        let (regular, semibold) = unsafe { (NSFontWeightRegular, NSFontWeightSemibold) };
        let sound = app.capture_kind() == Kind::Audio;
        let area = !sound && app.capture_area_mode();
        let place = |control: &NSSegmentedControl, y: f64| {
            let size = control.fittingSize();
            control.setFrame(rect(((WIDTH - size.width) / 2.0).round(), y, size.width, size.height));
            page.addSubview(control);
        };
        let words = [text::SCREEN_RECORDING, text::AUDIO_RECORDING];
        place(&self.choice(words, sound, sel!(blankrRecorderKind:), 136.0), 16.0);

        // The record button stays put when the kind changes.
        let mut y = 108.0;
        let displays = if sound { Vec::new() } else { blankr_recorder::displays() };
        if !sound {
            let words = [text::WHOLE_SCREEN, text::AREA];
            let mode = self.choice(words, area, sel!(blankrRecorderMode:), 108.0);
            mode.setControlSize(NSControlSize::Small);
            mode.setFont(Some(&font(11.0, regular)));
            place(&mode, 54.0);
        }
        if displays.len() > 1 {
            y = 90.0;
            let heading = label(text::DISPLAY, &font(12.0, regular), &NSColor::secondaryLabelColor());
            heading.setFrame(rect(40.0, y + 4.0, 56.0, 16.0));
            page.addSubview(&heading);
            let popup = NSPopUpButton::new(mtm());
            // Added one by one, because identical screens may have identical names.
            if let Some(menu) = popup.menu() {
                for display in &displays {
                    let item = objc2_app_kit::NSMenuItem::new(mtm());
                    item.setTitle(&ns(&display.label()));
                    menu.addItem(&item);
                }
            }
            let chosen = app.capture_display(&displays).map(|d| d.id);
            let index = displays.iter().position(|d| Some(d.id) == chosen).unwrap_or(0);
            popup.selectItemAtIndex(index as isize);
            popup.setControlSize(NSControlSize::Small);
            // SAFETY: the target implements the action and outlives the page.
            unsafe {
                popup.setTarget(Some(&self.target));
                popup.setAction(Some(sel!(blankrRecorderDisplay:)));
            }
            popup.setFrame(rect(98.0, y, WIDTH - 138.0, 24.0));
            page.addSubview(&popup);
            y += 40.0;
        }

        let title = if area { text::SELECT_AREA } else { text::RECORD };
        let red = NSColor::systemRedColor();
        let record = IconButton::new(Style { tint: red.clone(), active_tint: red, radius: 40.0 }, title, || {
            later(App::record_pressed);
        });
        record.set_symbol("record.circle", 62.0, regular);
        record.setFrame(rect((WIDTH - 80.0) / 2.0, y, 80.0, 80.0));
        page.addSubview(&record);
        y += 86.0;
        page.addSubview(&centered(title, &font(14.0, semibold), &NSColor::labelColor(), y, 18.0));
        y += 28.0;
        let words = if sound { text::ABOUT_AUDIO } else { text::ABOUT };
        let (about, height) = wrapped(words, &NSColor::secondaryLabelColor(), CARD - 40.0);
        about.setAlignment(NSTextAlignment::Center);
        about.setFrame(rect(MARGIN + 20.0, y, CARD - 40.0, height));
        page.addSubview(&about);
        y += height + 20.0;

        if let Some(notice) = session.notice() {
            let card = self.notice(notice);
            card.setFrameOrigin(objc2_foundation::NSPoint::new(MARGIN, y));
            page.addSubview(&card);
        }
    }

    fn notice(&self, notice: &Notice) -> Retained<Backdrop> {
        const PADDING: f64 = 14.0;
        let inner = CARD - 2.0 * PADDING;
        // SAFETY: AppKit's weight constants.
        let (regular, semibold) = unsafe { (NSFontWeightRegular, NSFontWeightSemibold) };
        let card = Backdrop::new(None, &[]);
        card.outline(10.0);
        let (title, color) = match notice {
            Notice::Saved(_) => (text::SAVED, NSColor::labelColor()),
            Notice::Recovered(_) => (text::RECOVERED, NSColor::labelColor()),
            Notice::CutShort(..) => (text::CUT_SHORT, NSColor::systemOrangeColor()),
            Notice::Failed(_) => (text::FAILED, NSColor::systemOrangeColor()),
            Notice::NotStarted(_) => (text::NOT_STARTED, NSColor::systemOrangeColor()),
            Notice::Permission => (text::PERMISSION_TITLE, NSColor::systemOrangeColor()),
            Notice::MicrophonePermission => (text::MICROPHONE_TITLE, NSColor::systemOrangeColor()),
        };
        let (heading, height) = wrapped(title, &color, inner);
        heading.setFont(Some(&font(12.0, semibold)));
        let height = height.max(heading.sizeThatFits(NSSize::new(inner, 1000.0)).height.ceil());
        heading.setFrame(rect(PADDING - 2.0, 12.0, inner, height));
        card.addSubview(&heading);
        let mut y = 12.0 + height + 4.0;
        let mut button = None;
        if let Notice::CutShort(_, why) = notice {
            let (field, height) = wrapped(why, &NSColor::secondaryLabelColor(), inner);
            field.setFrame(rect(PADDING - 2.0, y, inner, height));
            card.addSubview(&field);
            y += height + 6.0;
        }
        match notice {
            Notice::Saved(saved) | Notice::Recovered(saved) | Notice::CutShort(saved, _) => {
                let name = saved.file_name().unwrap_or_default().to_string_lossy();
                let name = label(&name, &font(11.0, regular), &NSColor::secondaryLabelColor());
                name.setLineBreakMode(NSLineBreakMode::ByTruncatingMiddle);
                name.setFrame(rect(PADDING - 2.0, y, inner, 15.0));
                card.addSubview(&name);
                y += 23.0;
                button = Some((text::SHOW_MAC, sel!(blankrRecorderReveal:)));
            }
            Notice::Failed(message) | Notice::NotStarted(message) => {
                let (field, height) = wrapped(message, &NSColor::secondaryLabelColor(), inner);
                field.setFrame(rect(PADDING - 2.0, y, inner, height));
                card.addSubview(&field);
                y += height + 6.0;
            }
            Notice::Permission | Notice::MicrophonePermission => {
                // macOS lists these permissions under the app's name.
                let program = blankr_ui::product().name;
                let (help, allow) = if *notice == Notice::Permission {
                    (text::permission_help(program), sel!(blankrRecorderAllow:))
                } else {
                    (text::microphone_help(program), sel!(blankrRecorderAllowMicrophone:))
                };
                let (field, height) = wrapped(&help, &NSColor::secondaryLabelColor(), inner);
                field.setFrame(rect(PADDING - 2.0, y, inner, height));
                card.addSubview(&field);
                y += height + 8.0;
                button = Some((text::ALLOW, allow));
            }
        }
        if let Some((title, action)) = button {
            // SAFETY: the target implements the action and outlives the page.
            let button =
                unsafe { NSButton::buttonWithTitle_target_action(&ns(title), Some(&self.target), Some(action), mtm()) };
            button.setControlSize(NSControlSize::Small);
            let width = button.fittingSize().width + 8.0;
            button.setFrame(rect(PADDING - 6.0, y, width, 24.0));
            card.addSubview(&button);
            y += 28.0;
        }
        card.setFrameSize(NSSize::new(CARD, y + 8.0));
        card
    }

    fn recording(&self, session: &Session, page: &NSView) {
        // SAFETY: AppKit's weight constants.
        let (regular, medium, semibold) = unsafe { (NSFontWeightRegular, NSFontWeightMedium, NSFontWeightSemibold) };
        let phase = session.phase();
        let (state, color) = match phase {
            Phase::Starting => (text::STARTING.to_owned(), NSColor::secondaryLabelColor()),
            Phase::Paused => (format!("\u{275a}\u{275a}  {}", text::PAUSED), NSColor::systemOrangeColor()),
            _ => (format!("\u{25cf}  {}", text::RECORDING), NSColor::systemRedColor()),
        };
        page.addSubview(&centered(&state, &font(14.0, semibold), &color, 76.0, 18.0));
        let digits = NSFont::monospacedDigitSystemFontOfSize_weight(56.0, medium);
        let time = centered(&format_elapsed(session.elapsed()), &digits, &NSColor::labelColor(), 104.0, 68.0);
        page.addSubview(&time);
        *self.time.borrow_mut() = Some(time);
        let sound = session.kind() == Kind::Audio;
        if sound {
            let levels = Levels::new();
            let width = (audio::BARS - 1) as f64 * STEP + BAR;
            levels.setFrame(rect(((WIDTH - width) / 2.0).round(), 178.0, width, 34.0));
            levels.show(session);
            page.addSubview(&levels);
            *self.levels.borrow_mut() = Some(levels);
        } else {
            let ((width, height), area) = session.picture();
            let what = if area { text::AREA } else { text::WHOLE_SCREEN };
            let size = format!("{what} \u{b7} {width} \u{d7} {height}");
            page.addSubview(&centered(&size, &font(12.0, regular), &NSColor::secondaryLabelColor(), 178.0, 16.0));
        }

        let control = |symbol: &str, title: &str, x: f64, tint: Retained<NSColor>, action: fn(&App)| {
            let style = Style { tint: tint.clone(), active_tint: tint, radius: 28.0 };
            let button = IconButton::new(style, title, move || later(action));
            button.set_symbol(symbol, 22.0, semibold);
            button.setFrame(rect(x - 28.0, 226.0, 56.0, 56.0));
            button.set_framed();
            page.addSubview(&button);
            let name = label(title, &font(12.0, regular), &NSColor::labelColor());
            name.setAlignment(NSTextAlignment::Center);
            name.setFrame(rect(x - 45.0, 288.0, 90.0, 16.0));
            page.addSubview(&name);
            button
        };
        let (symbol, title) =
            if phase == Phase::Paused { ("play.fill", text::RESUME) } else { ("pause.fill", text::PAUSE) };
        let pause = control(symbol, title, WIDTH / 2.0 - 52.0, NSColor::labelColor(), App::pause_capture);
        pause.set_disabled(phase == Phase::Starting);
        control("stop.fill", text::STOP, WIDTH / 2.0 + 52.0, NSColor::systemRedColor(), App::stop_capture);

        let note = if sound { text::CARRIES_ON } else { text::NOT_RECORDED };
        let note = centered(note, &font(11.0, regular), &NSColor::tertiaryLabelColor(), 340.0, 15.0);
        page.addSubview(&note);
    }
}

fn saving(page: &NSView) {
    // SAFETY: AppKit's weight constant.
    let semibold = unsafe { NSFontWeightSemibold };
    let spinner = NSProgressIndicator::new(mtm());
    spinner.setStyle(NSProgressIndicatorStyle::Spinning);
    spinner.setFrame(rect(WIDTH / 2.0 - 16.0, 150.0, 32.0, 32.0));
    // SAFETY: no sender is needed.
    unsafe { spinner.startAnimation(None) };
    page.addSubview(&spinner);
    page.addSubview(&centered(text::SAVING, &font(14.0, semibold), &NSColor::labelColor(), 196.0, 18.0));
}
