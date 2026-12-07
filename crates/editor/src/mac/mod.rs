//! The macOS editor: application lifecycle and the events that reach it.

mod app;
mod display;
mod formatting;
mod helper;
mod menu;
mod overlays;
mod platform;
mod preview;
mod ruler;
mod sidepanel;
mod tabbar;
mod textview;

use std::cell::OnceCell;
use std::path::PathBuf;
use std::ptr::NonNull;
use std::rc::Rc;

use app::App;
use blankr_core::theme::{Appearance, Look};
use blankr_ui::messages;
use block2::RcBlock;
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, ProtocolObject, Sel};
use objc2::{MainThreadMarker, MainThreadOnly, define_class, msg_send, sel};
use objc2_app_kit::{
    NSApplication, NSApplicationDelegate, NSControlStateValueOff, NSControlStateValueOn, NSEvent, NSEventMask,
    NSEventModifierFlags, NSEventPhase, NSEventType, NSMenuItem, NSMenuItemValidation, NSTextAttachmentCellProtocol,
    NSTextDelegate, NSTextView, NSTextViewDelegate, NSWindow, NSWindowDelegate, NSWorkspace,
    NSWorkspaceWillPowerOffNotification,
};
use objc2_foundation::{NSArray, NSNotification, NSObject, NSObjectProtocol, NSRect, NSURL};

thread_local! {
    static APP: OnceCell<Rc<App>> = const { OnceCell::new() };
}

/// Runs `action` on the editor, once it exists.
fn with<R>(action: impl FnOnce(&App) -> R) -> Option<R> {
    let app = APP.with(|app| app.get().cloned())?;
    Some(action(&app))
}

define_class!(
    // SAFETY: NSObject allows subclassing; this subclass has no Drop.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "BlankrAppDelegate"]
    pub struct Delegate;

    unsafe impl NSObjectProtocol for Delegate {}

    unsafe impl NSApplicationDelegate for Delegate {
        // The window is built before launch finishes, because files to open arrive first.
        #[unsafe(method(applicationWillFinishLaunching:))]
        fn will_finish_launching(&self, _notification: &NSNotification) {
            let application = NSApplication::sharedApplication(self.mtm());
            menu::install(&application);
            let app = Rc::new(App::new(self));
            APP.with(|slot| {
                let _ = slot.set(app);
            });
            with(App::start);
        }

        #[unsafe(method(applicationDidFinishLaunching:))]
        fn did_finish_launching(&self, _notification: &NSNotification) {
            with(App::show_window);
            install_event_monitors();
            observe_system(self);
        }

        #[unsafe(method(applicationShouldTerminateAfterLastWindowClosed:))]
        fn terminate_after_last_window(&self, _application: &NSApplication) -> bool {
            true
        }

        #[unsafe(method(applicationSupportsSecureRestorableState:))]
        fn secure_restorable_state(&self, _application: &NSApplication) -> bool {
            true
        }

        #[unsafe(method(applicationWillTerminate:))]
        fn will_terminate(&self, _notification: &NSNotification) {
            with(App::save_all);
        }

        #[unsafe(method(applicationWillResignActive:))]
        fn will_resign_active(&self, _notification: &NSNotification) {
            with(App::snapshot);
        }

        #[unsafe(method(applicationDidChangeScreenParameters:))]
        fn screen_parameters_changed(&self, _notification: &NSNotification) {
            with(|app| app.adapt_to_screen(false));
        }

        #[unsafe(method(application:openURLs:))]
        fn open_urls(&self, _application: &NSApplication, urls: &NSArray<NSURL>) {
            let paths: Vec<PathBuf> = urls
                .iter()
                .filter(|u| u.isFileURL())
                .filter_map(|u| u.path())
                .map(|p| PathBuf::from(p.to_string()))
                .collect();
            with(|app| app.open_files(&paths));
        }
    }

    unsafe impl NSWindowDelegate for Delegate {
        #[unsafe(method(windowDidChangeScreen:))]
        fn window_changed_screen(&self, _notification: &NSNotification) {
            with(App::screen_changed);
        }
    }

    unsafe impl NSTextDelegate for Delegate {
        #[unsafe(method(textDidChange:))]
        fn text_changed(&self, _notification: &NSNotification) {
            with(App::text_changed);
        }
    }

    unsafe impl NSTextViewDelegate for Delegate {
        #[unsafe(method(textView:doubleClickedOnCell:inRect:atIndex:))]
        fn open_attachment(&self, _view: &NSTextView, cell: &ProtocolObject<dyn NSTextAttachmentCellProtocol>, _rect: NSRect, _index: usize) {
            with(|app| app.open_attachment(cell));
        }

        #[unsafe(method(textViewDidChangeSelection:))]
        fn selection_changed(&self, _notification: &NSNotification) {
            with(App::selection_changed);
        }

        #[unsafe(method(textView:doCommandBySelector:))]
        fn command(&self, _view: &NSTextView, command: Sel) -> bool {
            command == sel!(insertNewline:) && with(App::insert_newline) == Some(true)
        }
    }

    unsafe impl NSMenuItemValidation for Delegate {
        #[unsafe(method(validateMenuItem:))]
        fn validate(&self, item: &NSMenuItem) -> bool {
            if item.action() == Some(sel!(blankrAppearance:)) {
                let current = with(App::appearance);
                let own = usize::try_from(item.tag()).ok().and_then(|i| Appearance::ALL.get(i).copied());
                item.setState(if own == current { NSControlStateValueOn } else { NSControlStateValueOff });
            }
            if item.action() == Some(sel!(blankrToggleBackground:)) {
                let on = with(App::runs_in_background) == Some(true);
                item.setState(if on { NSControlStateValueOn } else { NSControlStateValueOff });
            }
            true
        }
    }

    // Menu commands, and the checkbox in the side panel.
    impl Delegate {
        #[unsafe(method(blankrNewTab:))]
        fn new_tab(&self, _sender: Option<&AnyObject>) {
            with(App::new_tab);
        }

        #[unsafe(method(blankrOpen:))]
        fn open(&self, _sender: Option<&AnyObject>) {
            with(App::present_open_panel);
        }

        #[unsafe(method(blankrZoomIn:))]
        fn zoom_in(&self, _sender: Option<&AnyObject>) {
            with(|app| app.zoom_step(true));
        }

        #[unsafe(method(blankrZoomOut:))]
        fn zoom_out(&self, _sender: Option<&AnyObject>) {
            with(|app| app.zoom_step(false));
        }

        #[unsafe(method(blankrActualSize:))]
        fn actual_size(&self, _sender: Option<&AnyObject>) {
            with(App::zoom_reset);
        }

        #[unsafe(method(blankrToggleLineNumbers:))]
        fn toggle_line_numbers(&self, _sender: Option<&AnyObject>) {
            with(App::toggle_line_numbers);
        }

        #[unsafe(method(toggleCopyLineBreaks:))]
        fn toggle_copy_line_breaks(&self, _sender: Option<&AnyObject>) {
            with(App::toggle_copy_line_breaks);
        }

        #[unsafe(method(blankrAppearance:))]
        fn choose_appearance(&self, sender: &NSMenuItem) {
            let chosen = usize::try_from(sender.tag()).ok().and_then(|i| Appearance::ALL.get(i).copied());
            if let Some(appearance) = chosen {
                with(|app| app.choose_appearance(appearance));
            }
        }

        #[unsafe(method(blankrShowPanel:))]
        fn show_panel(&self, _sender: Option<&AnyObject>) {
            with(App::show_panel);
        }

        #[unsafe(method(blankrToggleBackground:))]
        fn toggle_background(&self, _sender: Option<&AnyObject>) {
            with(App::toggle_background);
        }

        #[unsafe(method(blankrWillPowerOff:))]
        fn will_power_off(&self, _notification: &NSNotification) {
            with(App::save_all);
        }
    }
);

fn observe_system(delegate: &Delegate) {
    let workspace = NSWorkspace::sharedWorkspace();
    // SAFETY: AppKit's notification name; the delegate lives as long as the program.
    unsafe {
        workspace.notificationCenter().addObserver_selector_name_object(
            delegate,
            sel!(blankrWillPowerOff:),
            Some(NSWorkspaceWillPowerOffNotification),
            None,
        );
    }
    blankr_ui::mac::observe(messages::LOOK_FROM_PANEL, |message| {
        if let Some(look) = Look::parse(&message) {
            with(|app| app.show_look(look));
        }
    });
    blankr_ui::mac::on_display_options_changed(|| {
        with(App::refresh_glass);
    });
    #[cfg(feature = "test-hooks")]
    blankr_ui::mac::observe("testAppearance", |value| blankr_ui::mac::pretend_system_appearance(value == "dark"));
    #[cfg(feature = "test-hooks")]
    blankr_ui::mac::observe("testTheme", |value| {
        with(|app| app.choose_appearance(blankr_core::theme::Appearance::from_key(&value)));
    });
    #[cfg(feature = "test-hooks")]
    blankr_ui::mac::observe("testEditorSnapshot", |path| {
        with(|app| app.test_snapshot(&path));
    });
    #[cfg(feature = "test-hooks")]
    blankr_ui::mac::observe("testZoom", |value| {
        let zoom_in = value != "out";
        with(|app| app.zoom_step(zoom_in));
    });
}

/// Which zoom a key press means: ⌘ with = or +, - or _, or 0, on either keyboard.
fn zoom_key(event: &NSEvent) -> Option<Option<bool>> {
    let modifiers = event.modifierFlags()
        & (NSEventModifierFlags::Command | NSEventModifierFlags::Control | NSEventModifierFlags::Option);
    if modifiers != NSEventModifierFlags::Command {
        return None;
    }
    match event.keyCode() {
        69 => return Some(Some(true)),
        78 => return Some(Some(false)),
        82 => return Some(None),
        _ => {}
    }
    match event.charactersIgnoringModifiers()?.to_string().as_str() {
        "=" | "+" => Some(Some(true)),
        "-" | "_" | "\u{2212}" => Some(Some(false)),
        "0" => Some(None),
        _ => None,
    }
}

/// Zoom keys and pinches are caught before any view sees them: the menu's key equivalents
/// don't match ⌘+ with Shift or the keypad, and the text and web views would swallow
/// pinches.
fn install_event_monitors() {
    let block = RcBlock::new(|event: NonNull<NSEvent>| -> *mut NSEvent {
        // SAFETY: AppKit passes a valid event, on the main thread.
        let (event_ref, mtm) = unsafe { (event.as_ref(), MainThreadMarker::new_unchecked()) };
        let mut window: Option<Retained<NSWindow>> = event_ref.window(mtm);
        let pinch = event_ref.r#type() == NSEventType::Magnify;
        if pinch && window.is_none() {
            // Gestures go to the window under the pointer, if AppKit didn't say.
            let number = NSWindow::windowNumberAtPoint_belowWindowWithWindowNumber(NSEvent::mouseLocation(), 0, mtm);
            window = NSApplication::sharedApplication(mtm).windowWithWindowNumber(number);
        }
        let handled = with(|app| {
            if !app.takes_zoom_events(window.as_deref()) {
                return false;
            }
            if pinch {
                let ended = event_ref.phase().intersects(NSEventPhase::Ended | NSEventPhase::Cancelled);
                app.pinch(event_ref.magnification(), ended);
                return true;
            }
            match zoom_key(event_ref) {
                Some(Some(zoom_in)) => app.zoom_step(zoom_in),
                Some(None) => app.zoom_reset(),
                None => return false,
            }
            true
        });
        if handled == Some(true) { std::ptr::null_mut() } else { event.as_ptr() }
    });
    // SAFETY: the handler returns the event it was given, or null to swallow it.
    let monitor = unsafe {
        NSEvent::addLocalMonitorForEventsMatchingMask_handler(NSEventMask::KeyDown | NSEventMask::Magnify, &block)
    };
    // Installed for the life of the program.
    std::mem::forget(monitor);
}

pub fn run() {
    let mtm = MainThreadMarker::new().expect("main thread");
    let application = NSApplication::sharedApplication(mtm);
    NSWindow::setAllowsAutomaticWindowTabbing(false, mtm);
    #[cfg(feature = "test-hooks")]
    if let Ok(appearance) = std::env::var("BLANKR_TEST_APPEARANCE") {
        blankr_ui::mac::pretend_system_appearance(appearance == "dark");
    }
    // SAFETY: plain NSObject initialization.
    let delegate: Retained<Delegate> = unsafe { msg_send![Delegate::alloc(mtm), init] };
    application.setDelegate(Some(ProtocolObject::from_ref(&*delegate)));
    application.run();
}
