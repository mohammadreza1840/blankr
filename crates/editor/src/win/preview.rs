//! Rendered Markdown in a web view with page scripts off, shown over the editor. The web
//! view (Microsoft Edge WebView2, part of Windows 11 and most Windows 10 PCs) is only
//! created while a preview is visible.

use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::rc::Rc;

use blankr_core::theme::{EDITOR_BG, SECONDARY_TEXT};
use blankr_core::{DocumentKind, markdown};
use blankr_ui::product;
use blankr_ui::win::windows::Win32::Foundation::{HWND, LRESULT, RECT, WPARAM};
use blankr_ui::win::windows::Win32::System::Com::CoTaskMemFree;
use blankr_ui::win::windows::Win32::UI::Input::KeyboardAndMouse::{GetKeyState, VK_CONTROL, VK_F11, VK_MENU, VK_SHIFT};
use blankr_ui::win::windows::Win32::UI::WindowsAndMessaging::{
    GWL_STYLE, GetWindowLongPtrW, SetWindowLongPtrW, WS_CLIPCHILDREN,
};
use blankr_ui::win::windows::core::{HSTRING, Interface, PWSTR};
use blankr_ui::win::{
    Align, Font, Surface, after, client_size, dark, dpi_scale, ink, invalidate, is_glass, shell_open, show,
    test_directory, themed, window_fill,
};
use webview2_com::Microsoft::Web::WebView2::Win32::*;
use webview2_com::{
    AcceleratorKeyPressedEventHandler, CreateCoreWebView2ControllerCompletedHandler,
    CreateCoreWebView2EnvironmentCompletedHandler, NavigationStartingEventHandler, NewWindowRequestedEventHandler,
    ZoomFactorChangedEventHandler,
};

/// NavigateToString takes at most 2 MB.
const STRING_LIMIT: usize = 2 * 1024 * 1024 - 1024;

#[derive(Clone, PartialEq, Default)]
struct Page {
    tab: String,
    source: String,
    folder: Option<PathBuf>,
    /// Whether it was loaded on solid paper, for a window without glass.
    solid: bool,
}

#[derive(Default)]
struct State {
    host: Cell<isize>,
    controller: RefCell<Option<ICoreWebView2Controller>>,
    wanted: RefCell<Option<Page>>,
    loaded: RefCell<Option<Page>>,
    zoom: Cell<f64>,
    /// Bumped on hide, so a web view that arrives late is closed again.
    generation: Cell<u32>,
    creating: Cell<bool>,
    failed: Cell<bool>,
}

pub struct Preview {
    pub view: Surface,
    state: Rc<State>,
}

fn data_folder() -> PathBuf {
    if let Some(test) = test_directory() {
        return test.join("webview");
    }
    let local = std::env::var_os("LOCALAPPDATA").map_or_else(std::env::temp_dir, PathBuf::from);
    local.join(product().folder).join("WebView2")
}

/// A page on a see-through background: the panels behind code and tables let it show too.
fn on_clear_paper(page: &str) -> String {
    let washes = ":root { --code-bg: rgba(0,0,0,.05); --soft: rgba(0,0,0,.035); }\n\
                  @media (prefers-color-scheme: dark) { \
                  :root { --code-bg: rgba(255,255,255,.08); --soft: rgba(255,255,255,.05); } }\n</style>";
    page.replacen("</style>", washes, 1)
}

fn large_page_file() -> PathBuf {
    std::env::temp_dir().join(format!("blankr-preview-{}.html", std::process::id()))
}

fn file_address(path: &Path) -> String {
    let mut out = String::from("file:///");
    for byte in path.to_string_lossy().replace('\\', "/").bytes() {
        if byte.is_ascii_alphanumeric() || b"-_.~/:".contains(&byte) {
            out.push(byte as char);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

fn take(text: PWSTR) -> String {
    if text.is_null() {
        return String::new();
    }
    // SAFETY: a string WebView2 allocated for the caller, freed once read.
    unsafe {
        let result = text.to_string().unwrap_or_default();
        CoTaskMemFree(Some(text.0.cast_const().cast()));
        result
    }
}

/// A clicked link: another local document opens in a tab, the rest in their own program.
fn follow(target: String, folder: Option<PathBuf>) {
    let lower = target.to_ascii_lowercase();
    if lower.starts_with("file:") {
        let base = folder.unwrap_or_default();
        let Some(path) = markdown::local_path(&target, &base) else { return };
        let path = PathBuf::from(path.to_string_lossy().replace('/', "\\"));
        // Deferred: the web view may be replaced.
        after(0.0, move || {
            if path.is_file() && DocumentKind::opens_in_tab(&path) {
                super::with(|app| app.open_files(&[path]));
            } else if path.exists() {
                shell_open(&path.to_string_lossy());
            }
        });
    } else if ["http:", "https:", "mailto:"].iter().any(|s| lower.starts_with(s)) {
        shell_open(&target);
    }
}

impl State {
    fn host(&self) -> HWND {
        HWND(self.host.get() as *mut _)
    }

    fn bounds(&self) -> RECT {
        let (width, height) = client_size(self.host());
        RECT { left: 0, top: 0, right: width, bottom: height }
    }

    /// Web view zoom is relative to the display's own scaling.
    fn apply_zoom(&self) {
        if let Some(controller) = self.controller.borrow().as_ref() {
            // SAFETY: a call on this thread's web view.
            unsafe {
                let _ = controller.SetZoomFactor(self.zoom.get());
            }
        }
    }

    fn apply_theme(&self) {
        let Some(controller) = self.controller.borrow().clone() else { return };
        let color = themed(EDITOR_BG);
        // On glass the page has no background of its own: the view behind it, tinted like
        // the rest of the window, shows through.
        let opacity = if is_glass() { 0 } else { 255 };
        // SAFETY: calls on this thread's web view; older runtimes lack the interfaces.
        unsafe {
            if let Ok(controller) = controller.cast::<ICoreWebView2Controller2>() {
                let background = COREWEBVIEW2_COLOR { A: opacity, R: color.r, G: color.g, B: color.b };
                let _ = controller.SetDefaultBackgroundColor(background);
            }
            if let Ok(profile) = controller.CoreWebView2().and_then(|w| w.cast::<ICoreWebView2_13>()?.Profile()) {
                let _ = profile.SetPreferredColorScheme(if dark() {
                    COREWEBVIEW2_PREFERRED_COLOR_SCHEME_DARK
                } else {
                    COREWEBVIEW2_PREFERRED_COLOR_SCHEME_LIGHT
                });
            }
        }
    }

    fn load(&self) {
        let Some(controller) = self.controller.borrow().clone() else { return };
        let Some(mut page) = self.wanted.borrow().clone() else { return };
        page.solid = !is_glass();
        if self.loaded.borrow().as_ref() == Some(&page) {
            return;
        }
        *self.loaded.borrow_mut() = Some(page.clone());
        let mut body = markdown::render(&page.source);
        if let Some(folder) = &page.folder {
            body = markdown::link_local_files(&body, folder, file_address);
        }
        let html = markdown::page(&body, page.folder.as_deref());
        let html = if page.solid { markdown::on_solid_paper(&html) } else { on_clear_paper(&html) };
        // SAFETY: calls on this thread's web view.
        unsafe {
            let Ok(web) = controller.CoreWebView2() else { return };
            if html.len() < STRING_LIMIT {
                let _ = web.NavigateToString(&HSTRING::from(html));
            } else if std::fs::write(large_page_file(), html).is_ok() {
                let _ = web.Navigate(&HSTRING::from(file_address(&large_page_file())));
            }
        }
    }
}

/// Sets up a new web view: no page scripts, links opened by the editor, its shortcuts
/// kept.
fn configure(state: &Rc<State>, controller: &ICoreWebView2Controller) -> blankr_ui::win::windows::core::Result<()> {
    // SAFETY: configuring a new web view before first use.
    unsafe {
        let web = controller.CoreWebView2()?;
        let settings = web.Settings()?;
        settings.SetIsScriptEnabled(false)?;
        settings.SetAreDevToolsEnabled(false)?;
        settings.SetIsStatusBarEnabled(false)?;
        if let Ok(settings) = settings.cast::<ICoreWebView2Settings3>() {
            settings.SetAreBrowserAcceleratorKeysEnabled(false)?;
        }
        let mut token = 0;
        let shown = state.clone();
        web.add_NavigationStarting(
            &NavigationStartingEventHandler::create(Box::new(move |_, args| {
                let Some(args) = args else { return Ok(()) };
                let mut clicked = Default::default();
                args.IsUserInitiated(&mut clicked)?;
                let mut address = PWSTR::null();
                args.Uri(&mut address)?;
                let address = take(address);
                // The page itself, and jumps to headings within it.
                if !clicked.as_bool() || address.starts_with("about:blank#") {
                    return Ok(());
                }
                args.SetCancel(true)?;
                let folder = shown.wanted.borrow().as_ref().and_then(|p| p.folder.clone());
                follow(address, folder);
                Ok(())
            })),
            &mut token,
        )?;
        let shown = state.clone();
        web.add_NewWindowRequested(
            &NewWindowRequestedEventHandler::create(Box::new(move |_, args| {
                let Some(args) = args else { return Ok(()) };
                args.SetHandled(true)?;
                let mut address = PWSTR::null();
                args.Uri(&mut address)?;
                let folder = shown.wanted.borrow().as_ref().and_then(|p| p.folder.clone());
                follow(take(address), folder);
                Ok(())
            })),
            &mut token,
        )?;
        controller.add_AcceleratorKeyPressed(
            &AcceleratorKeyPressedEventHandler::create(Box::new(move |_, args| {
                let Some(args) = args else { return Ok(()) };
                let mut kind = Default::default();
                args.KeyEventKind(&mut kind)?;
                let mut key = 0;
                args.VirtualKey(&mut key)?;
                let held = |k: u16| GetKeyState(i32::from(k)) < 0;
                if kind != COREWEBVIEW2_KEY_EVENT_KIND_KEY_DOWN || held(VK_MENU.0) {
                    return Ok(());
                }
                if key == u32::from(VK_F11.0) {
                    args.SetHandled(true)?;
                    after(0.0, || {
                        super::with(|app| app.toggle_full_screen());
                    });
                    return Ok(());
                }
                if !held(VK_CONTROL.0) {
                    return Ok(());
                }
                let shift = held(VK_SHIFT.0);
                // New tab, open, close, zoom and line numbers.
                let ours = matches!(key, 0x54 | 0x4F | 0x57 | 0x30 | 0x60 | 0xBB | 0xBD | 0x6B | 0x6D)
                    || (shift && key == 0x4C);
                if ours {
                    args.SetHandled(true)?;
                    after(0.0, move || {
                        super::with(|app| app.shortcut(key, shift));
                    });
                }
                Ok(())
            })),
            &mut token,
        )?;
        // Ctrl+wheel and pinches zoom the page; the editor remembers the new size.
        let shown = state.clone();
        controller.add_ZoomFactorChanged(
            &ZoomFactorChangedEventHandler::create(Box::new(move |controller, _| {
                let Some(controller) = controller else { return Ok(()) };
                let mut factor = 0.0;
                controller.ZoomFactor(&mut factor)?;
                if (factor - shown.zoom.get()).abs() > 0.005 {
                    shown.zoom.set(factor);
                    after(0.0, move || {
                        super::with(|app| app.preview_zoomed(factor));
                    });
                }
                Ok(())
            })),
            &mut token,
        )?;
    }
    Ok(())
}

/// Asks Windows for a web view; it arrives later through the message loop.
fn create(state: Rc<State>) -> blankr_ui::win::windows::core::Result<()> {
    let generation = state.generation.get();
    state.creating.set(true);
    let arrived = state.clone();
    let environment_ready =
        CreateCoreWebView2EnvironmentCompletedHandler::create(Box::new(move |result, environment| {
            let state = arrived;
            let environment = match (result, environment) {
                (Ok(()), Some(environment)) => environment,
                _ => {
                    give_up(&state);
                    return Ok(());
                }
            };
            let owner = state.clone();
            let ready = CreateCoreWebView2ControllerCompletedHandler::create(Box::new(move |result, controller| {
                let state = owner;
                state.creating.set(false);
                let (Ok(()), Some(controller)) = (result, controller) else {
                    give_up(&state);
                    return Ok(());
                };
                if state.generation.get() != generation || state.wanted.borrow().is_none() {
                    // SAFETY: closing a web view nobody wants any more.
                    unsafe {
                        let _ = controller.Close();
                    }
                    // Hidden and shown again while this one was on its way.
                    if state.wanted.borrow().is_some() && create(state.clone()).is_err() {
                        give_up(&state);
                    }
                    return Ok(());
                }
                if configure(&state, &controller).is_err() {
                    give_up(&state);
                    return Ok(());
                }
                let bounds = state.bounds();
                *state.controller.borrow_mut() = Some(controller.clone());
                // SAFETY: calls on this thread's web view.
                unsafe {
                    controller.SetBounds(bounds)?;
                    controller.SetIsVisible(true)?;
                }
                state.apply_theme();
                state.apply_zoom();
                state.load();
                // SAFETY: moving the keyboard to the page, for scrolling and copying.
                unsafe {
                    let _ = controller.MoveFocus(COREWEBVIEW2_MOVE_FOCUS_REASON_PROGRAMMATIC);
                }
                Ok(())
            }));
            // SAFETY: the host window lives as long as the program.
            if unsafe { environment.CreateCoreWebView2Controller(state.host(), &ready) }.is_err() {
                give_up(&state);
            }
            Ok(())
        }));
    let folder = HSTRING::from(data_folder().as_os_str());
    // SAFETY: standard WebView2 start-up with a private data folder.
    unsafe { CreateCoreWebView2EnvironmentWithOptions(None, &folder, None, &environment_ready) }
}

fn give_up(state: &State) {
    state.creating.set(false);
    state.failed.set(true);
    invalidate(state.host());
}

impl Preview {
    pub fn new(parent: HWND) -> Preview {
        let state = Rc::new(State { zoom: Cell::new(1.0), ..State::default() });
        let painted = state.clone();
        let view = Surface::new(
            parent,
            move |canvas| {
                canvas.fill(canvas.bounds(), window_fill());
                if painted.failed.get() {
                    let scale = dpi_scale(painted.host());
                    let area = RECT {
                        left: (40.0 * scale) as i32,
                        top: (40.0 * scale) as i32,
                        right: canvas.width - (40.0 * scale) as i32,
                        bottom: canvas.height,
                    };
                    canvas.paragraph(
                        "The preview needs the Microsoft Edge WebView2 Runtime, which isn't available on this PC. \
                         Install it from Microsoft, or use the pencil button to read and edit the source.",
                        area,
                        &Font::ui(13.0 * scale),
                        ink(themed(SECONDARY_TEXT)),
                        Align::Left,
                    );
                }
            },
            {
                let state = state.clone();
                move |_, message, _: WPARAM, _| {
                    // WM_SIZE
                    if message == 5
                        && let Some(controller) = state.controller.borrow().as_ref()
                    {
                        // SAFETY: a call on this thread's web view.
                        unsafe {
                            let _ = controller.SetBounds(state.bounds());
                        }
                    }
                    None::<LRESULT>
                }
            },
        );
        // Painted behind the web view too, which on glass is see-through.
        // SAFETY: changing a style of this program's window.
        unsafe {
            let style = GetWindowLongPtrW(view.hwnd, GWL_STYLE);
            SetWindowLongPtrW(view.hwnd, GWL_STYLE, style & !(WS_CLIPCHILDREN.0 as isize));
        }
        state.host.set(view.hwnd.0 as isize);
        show(view.hwnd, false);
        Preview { view, state }
    }

    pub fn show(&self, tab: &str, source: &str, folder: Option<&Path>, zoom: f64) {
        let state = &self.state;
        state.zoom.set(zoom);
        *state.wanted.borrow_mut() = Some(Page {
            tab: tab.to_owned(),
            source: source.to_owned(),
            folder: folder.map(Path::to_owned),
            solid: true,
        });
        show(self.view.hwnd, true);
        if state.controller.borrow().is_some() {
            state.apply_zoom();
            state.load();
        } else if !state.creating.get() {
            state.failed.set(false);
            if create(state.clone()).is_err() {
                give_up(state);
            }
        }
    }

    pub fn hide(&self) {
        let state = &self.state;
        show(self.view.hwnd, false);
        state.generation.set(state.generation.get().wrapping_add(1));
        state.wanted.borrow_mut().take();
        state.loaded.borrow_mut().take();
        let controller = state.controller.borrow_mut().take();
        if let Some(controller) = controller {
            // SAFETY: closing this thread's web view releases its processes.
            unsafe {
                let _ = controller.Close();
            }
            let _ = std::fs::remove_file(large_page_file());
        }
    }

    pub fn is_visible(&self) -> bool {
        self.state.wanted.borrow().is_some()
    }

    pub fn set_zoom(&self, zoom: f64) {
        if self.state.zoom.replace(zoom) != zoom {
            self.state.apply_zoom();
        }
    }

    pub fn focus(&self) {
        if let Some(controller) = self.state.controller.borrow().as_ref() {
            // SAFETY: a call on this thread's web view.
            unsafe {
                let _ = controller.MoveFocus(COREWEBVIEW2_MOVE_FOCUS_REASON_PROGRAMMATIC);
            }
        }
    }

    /// The window moved: the web view's menus and tooltips follow.
    pub fn moved(&self) {
        if let Some(controller) = self.state.controller.borrow().as_ref() {
            // SAFETY: a call on this thread's web view.
            unsafe {
                let _ = controller.NotifyParentWindowPositionChanged();
            }
        }
    }

    /// Follows a change of theme or glass.
    pub fn theme_changed(&self) {
        self.state.apply_theme();
        // Loads again only if the paper has to change with the glass.
        self.state.load();
        invalidate(self.view.hwnd);
    }
}
