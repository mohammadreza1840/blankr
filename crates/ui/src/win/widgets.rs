//! Custom-drawn surfaces, buttons and labels.
//!
//! Buttons and labels are real Windows controls that draw themselves, so the keyboard,
//! screen readers and automation tools still see them by name.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

use blankr_core::theme::{Rgba, TEXT, alpha};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, CreateSolidBrush, EndPaint, HBRUSH, HDC, PAINTSTRUCT, SetBkColor, SetTextColor,
};
use windows::Win32::UI::Controls::{
    DRAWITEMSTRUCT, MEASUREITEMSTRUCT, ODS_DISABLED, ODS_FOCUS, ODS_NOFOCUSRECT, ODS_SELECTED, TOOLTIPS_CLASSW,
    TTF_IDISHWND, TTF_SUBCLASS, TTM_ADDTOOLW, TTM_DELTOOLW, TTM_SETMAXTIPWIDTH, TTS_ALWAYSTIP, TTS_NOPREFIX,
    TTTOOLINFOW, WM_MOUSELEAVE,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{PWSTR, w};

use super::draw::{Align, Canvas, Font};
use super::glass::{clear_behind_layers, ink, window_fill};
use super::wide;
use super::window::{self, WindowSpec, colorref, create_control, create_window, subclass, themed};

/// Draws a surface or a button.
pub type Paint = Rc<dyn Fn(&Canvas, ButtonState)>;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ButtonState {
    pub hover: bool,
    pub pressed: bool,
    pub disabled: bool,
    pub focused: bool,
}

type Action = Rc<dyn Fn()>;
type DrawItem = Rc<dyn Fn(&DRAWITEMSTRUCT)>;
type ItemHeight = Rc<dyn Fn(usize) -> u32>;

#[derive(Default)]
struct Callbacks {
    click: Option<Action>,
    double: Option<Action>,
    menu: Option<Rc<dyn Fn(POINT)>>,
}

struct Data {
    paint: RefCell<Paint>,
    callbacks: RefCell<Callbacks>,
    hover: Cell<bool>,
}

thread_local! {
    static BUTTONS: RefCell<HashMap<isize, Rc<Data>>> = RefCell::new(HashMap::new());
    /// Owner-drawn controls other than buttons: how to draw and how tall an item is.
    static LISTS: RefCell<HashMap<isize, (DrawItem, ItemHeight)>> = RefCell::new(HashMap::new());
    static COLORS: RefCell<HashMap<isize, (Rgba, Rgba)>> = RefCell::new(HashMap::new());
    static BRUSHES: RefCell<HashMap<u32, isize>> = RefCell::new(HashMap::new());
    static TOOLTIPS: RefCell<HashMap<isize, HWND>> = RefCell::new(HashMap::new());
    static FONTS: RefCell<HashMap<isize, Font>> = RefCell::new(HashMap::new());
}

fn key(hwnd: HWND) -> isize {
    hwnd.0 as isize
}

fn brush(color: Rgba) -> HBRUSH {
    let value = colorref(color);
    BRUSHES.with(|brushes| {
        HBRUSH(*brushes.borrow_mut().entry(value.0).or_insert_with(|| {
            // SAFETY: cached for the life of the program.
            unsafe { CreateSolidBrush(value).0 as isize }
        }) as *mut _)
    })
}

/// Text and background colors for a text field or list; for a [`label`], the text's
/// color and a wash laid over the window's background.
pub fn set_colors(control: HWND, text: Rgba, background: Rgba) {
    COLORS.with(|c| c.borrow_mut().insert(key(control), (text, background)));
    window::invalidate(control);
}

/// How a list draws its rows and how tall each is, in pixels.
pub fn set_list_drawing(list: HWND, draw: impl Fn(&DRAWITEMSTRUCT) + 'static, height: impl Fn(usize) -> u32 + 'static) {
    LISTS.with(|l| l.borrow_mut().insert(key(list), (Rc::new(draw), Rc::new(height))));
}

/// The messages a parent receives on behalf of its children. Every container passes its
/// messages here first.
pub fn child_message(parent: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> Option<LRESULT> {
    match message {
        WM_DRAWITEM => {
            // SAFETY: Windows passes a DRAWITEMSTRUCT.
            let item = unsafe { &*(lparam.0 as *const DRAWITEMSTRUCT) };
            if let Some(data) = BUTTONS.with(|b| b.borrow().get(&key(item.hwndItem)).cloned()) {
                let flag = |bit| item.itemState.0 & bit != 0;
                let state = ButtonState {
                    hover: data.hover.get(),
                    pressed: flag(ODS_SELECTED.0),
                    disabled: flag(ODS_DISABLED.0),
                    focused: flag(ODS_FOCUS.0) && !flag(ODS_NOFOCUSRECT.0),
                };
                let paint = data.paint.borrow().clone();
                Canvas::paint(item.hDC, item.rcItem, |canvas| paint(canvas, state));
                return Some(LRESULT(1));
            }
            let draw = LISTS.with(|l| l.borrow().get(&key(item.hwndItem)).map(|l| l.0.clone()))?;
            draw(item);
            Some(LRESULT(1))
        }
        WM_MEASUREITEM => {
            // SAFETY: Windows passes a MEASUREITEMSTRUCT.
            let item = unsafe { &mut *(lparam.0 as *mut MEASUREITEMSTRUCT) };
            // Asked while the list is being filled; the id names the list's own window.
            // SAFETY: a query for a child by its identifier.
            let list = unsafe { GetDlgItem(Some(parent), item.CtlID as i32) }.ok()?;
            let height = LISTS.with(|l| l.borrow().get(&key(list)).map(|l| l.1.clone()))?;
            item.itemHeight = height(item.itemID as usize);
            Some(LRESULT(1))
        }
        WM_COMMAND if lparam.0 != 0 => {
            let control = HWND(lparam.0 as *mut _);
            let data = BUTTONS.with(|b| b.borrow().get(&key(control)).cloned())?;
            let code = (wparam.0 >> 16) as u32;
            let action = {
                let callbacks = data.callbacks.borrow();
                match code {
                    BN_CLICKED => callbacks.click.clone(),
                    BN_DOUBLECLICKED => callbacks.double.clone().or_else(|| callbacks.click.clone()),
                    _ => return None,
                }
            };
            if let Some(action) = action {
                action();
            }
            Some(LRESULT(0))
        }
        WM_CTLCOLOREDIT | WM_CTLCOLORSTATIC | WM_CTLCOLORLISTBOX => {
            let control = HWND(lparam.0 as *mut _);
            let (text, background) = COLORS.with(|c| c.borrow().get(&key(control)).copied())?;
            let dc = HDC(wparam.0 as *mut _);
            // SAFETY: the device context Windows is about to draw with.
            unsafe {
                SetTextColor(dc, colorref(text));
                SetBkColor(dc, colorref(background));
            }
            Some(LRESULT(brush(background).0 as isize))
        }
        _ => None,
    }
}

/// A child window that paints itself and holds other controls.
#[derive(Debug, Clone, Copy)]
pub struct Surface {
    pub hwnd: HWND,
}

impl Surface {
    /// `paint` fills the background; `handler` sees every other message.
    pub fn new(
        parent: HWND,
        paint: impl Fn(&Canvas) + 'static,
        handler: impl Fn(HWND, u32, WPARAM, LPARAM) -> Option<LRESULT> + 'static,
    ) -> Surface {
        let hwnd = create_window(
            WindowSpec {
                class: "Blankr.Surface",
                title: "",
                style: WS_CHILD | WS_VISIBLE | WS_CLIPCHILDREN | WS_CLIPSIBLINGS,
                ex_style: WS_EX_CONTROLPARENT,
                frame: RECT::default(),
                parent: Some(parent),
            },
            Box::new(move |hwnd, message, wparam, lparam| {
                if let Some(result) = surface_message(hwnd, message, wparam, lparam, &paint) {
                    return Some(result);
                }
                handler(hwnd, message, wparam, lparam)
            }),
        );
        Surface { hwnd }
    }
}

/// What every surface does, usable by top-level windows too.
pub fn surface_message(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    paint: &dyn Fn(&Canvas),
) -> Option<LRESULT> {
    match message {
        WM_ERASEBKGND => Some(LRESULT(1)),
        WM_PAINT => {
            paint_window(hwnd, paint);
            clear_behind_layers(hwnd);
            Some(LRESULT(0))
        }
        _ => child_message(hwnd, message, wparam, lparam),
    }
}

/// Answers WM_PAINT by drawing the whole client area.
fn paint_window(hwnd: HWND, paint: &dyn Fn(&Canvas)) {
    let mut painting = PAINTSTRUCT::default();
    let (width, height) = window::client_size(hwnd);
    // SAFETY: paired begin and end.
    unsafe {
        let dc = BeginPaint(hwnd, &mut painting);
        Canvas::paint(dc, RECT { left: 0, top: 0, right: width, bottom: height }, |canvas| paint(canvas));
        let _ = EndPaint(hwnd, &painting);
    }
}

/// Plain text that wraps to its width and can sit on glass: one of Windows' labels,
/// painted here. [`set_colors`] gives its color and any wash under it.
pub fn label(parent: HWND, text: &str, font: Font, align: Align) -> HWND {
    // SS_NOPREFIX: "&" is just a character.
    let style = 0x0080 | WS_VISIBLE.0 | WS_CLIPSIBLINGS.0;
    let control = create_control(w!("STATIC"), text, style, WINDOW_EX_STYLE::default(), parent);
    FONTS.with(|f| f.borrow_mut().insert(key(control), font));
    subclass(
        control,
        Box::new(move |hwnd, message, wparam, lparam| match message {
            WM_ERASEBKGND => Some(LRESULT(1)),
            WM_PAINT => {
                let colors = COLORS.with(|c| c.borrow().get(&key(hwnd)).copied());
                let (color, wash) = colors.unwrap_or_else(|| (themed(TEXT), alpha(0, 0.0)));
                let text = window::window_text(hwnd);
                let font = FONTS.with(|f| f.borrow().get(&key(hwnd)).copied()).unwrap_or(font);
                paint_window(hwnd, &|canvas| {
                    canvas.fill(canvas.bounds(), window_fill());
                    canvas.fill(canvas.bounds(), wash);
                    canvas.paragraph(&text, canvas.bounds(), &font, ink(color), align);
                });
                Some(LRESULT(0))
            }
            WM_SETTEXT => {
                // The usual handling would draw the text itself, solid.
                // SAFETY: storing the window's text as every window does.
                let result = unsafe { DefWindowProcW(hwnd, message, wparam, lparam) };
                window::invalidate(hwnd);
                Some(result)
            }
            WM_NCDESTROY => {
                COLORS.with(|c| c.borrow_mut().remove(&key(hwnd)));
                FONTS.with(|f| f.borrow_mut().remove(&key(hwnd)));
                None
            }
            _ => None,
        }),
    );
    control
}

/// Changes the type of a [`label`], as when the display's scaling changes.
pub fn set_label_font(label: HWND, font: Font) {
    FONTS.with(|f| f.borrow_mut().insert(key(label), font));
    window::invalidate(label);
}

#[derive(Debug, Clone, Copy)]
pub struct Button {
    pub hwnd: HWND,
}

impl Button {
    /// `name` is read out by screen readers.
    pub fn new(parent: HWND, name: &str, paint: impl Fn(&Canvas, ButtonState) + 'static) -> Button {
        let style = BS_OWNERDRAW as u32 | BS_NOTIFY as u32 | WS_VISIBLE.0 | WS_CLIPSIBLINGS.0;
        let hwnd = create_control(w!("BUTTON"), name, style, WINDOW_EX_STYLE::default(), parent);
        let data = Rc::new(Data {
            paint: RefCell::new(Rc::new(paint)),
            callbacks: RefCell::default(),
            hover: Cell::new(false),
        });
        BUTTONS.with(|b| b.borrow_mut().insert(key(hwnd), data.clone()));
        subclass(
            hwnd,
            Box::new(move |hwnd, message, _, lparam| {
                match message {
                    WM_MOUSEMOVE if !data.hover.replace(true) => {
                        let mut track = TRACKMOUSEEVENT {
                            cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                            dwFlags: TME_LEAVE,
                            hwndTrack: hwnd,
                            dwHoverTime: 0,
                        };
                        // SAFETY: asking to be told when the pointer leaves.
                        unsafe {
                            let _ = TrackMouseEvent(&mut track);
                        }
                        window::invalidate(hwnd);
                    }
                    WM_MOUSELEAVE => {
                        data.hover.set(false);
                        window::invalidate(hwnd);
                    }
                    WM_ERASEBKGND => return Some(LRESULT(1)),
                    WM_CONTEXTMENU => {
                        let menu = data.callbacks.borrow().menu.clone();
                        if let Some(menu) = menu {
                            // From the keyboard there is no position; use the button's.
                            let at = if lparam.0 == -1 {
                                let r = window::window_rect(hwnd);
                                POINT { x: r.left, y: r.bottom }
                            } else {
                                window::cursor_position()
                            };
                            menu(at);
                            return Some(LRESULT(0));
                        }
                    }
                    WM_NCDESTROY => {
                        BUTTONS.with(|b| b.borrow_mut().remove(&key(hwnd)));
                        remove_tooltip(hwnd);
                    }
                    _ => {}
                }
                None
            }),
        );
        Button { hwnd }
    }

    fn data(&self) -> Option<Rc<Data>> {
        BUTTONS.with(|b| b.borrow().get(&key(self.hwnd)).cloned())
    }

    pub fn on_click(self, action: impl Fn() + 'static) -> Button {
        if let Some(data) = self.data() {
            data.callbacks.borrow_mut().click = Some(Rc::new(action));
        }
        self
    }

    pub fn on_double_click(self, action: impl Fn() + 'static) -> Button {
        if let Some(data) = self.data() {
            data.callbacks.borrow_mut().double = Some(Rc::new(action));
        }
        self
    }

    pub fn on_menu(self, action: impl Fn(POINT) + 'static) -> Button {
        if let Some(data) = self.data() {
            data.callbacks.borrow_mut().menu = Some(Rc::new(action));
        }
        self
    }

    pub fn set_paint(&self, paint: impl Fn(&Canvas, ButtonState) + 'static) {
        if let Some(data) = self.data() {
            *data.paint.borrow_mut() = Rc::new(paint);
        }
        window::invalidate(self.hwnd);
    }

    pub fn set_enabled(&self, enabled: bool) {
        // SAFETY: enabling a control of this thread.
        unsafe {
            let _ = windows::Win32::UI::Input::KeyboardAndMouse::EnableWindow(self.hwnd, enabled);
        }
        window::invalidate(self.hwnd);
    }

    pub fn place(&self, x: i32, y: i32, width: i32, height: i32) {
        window::move_window(self.hwnd, x, y, width, height);
    }
}

fn root_of(hwnd: HWND) -> HWND {
    // SAFETY: a query.
    unsafe { GetAncestor(hwnd, GA_ROOT) }
}

fn tool_info(owner: HWND, control: HWND) -> TTTOOLINFOW {
    TTTOOLINFOW {
        cbSize: size_of::<TTTOOLINFOW>() as u32,
        uFlags: TTF_IDISHWND | TTF_SUBCLASS,
        hwnd: owner,
        uId: control.0 as usize,
        ..Default::default()
    }
}

fn remove_tooltip(control: HWND) {
    let root = root_of(control);
    let tips = TOOLTIPS.with(|t| t.borrow().get(&key(root)).copied());
    if let Some(tips) = tips {
        let mut info = tool_info(root, control);
        window::send_ref(tips, TTM_DELTOOLW, 0, &mut info);
    }
}

/// The text shown when the pointer rests on a control.
pub fn tooltip(control: HWND, text: &str) {
    let root = root_of(control);
    let tips = TOOLTIPS.with(|t| {
        let mut all = t.borrow_mut();
        // SAFETY: a query, then a standard tooltip window owned by the top-level window.
        unsafe {
            all.retain(|_, tips| IsWindow(Some(*tips)).as_bool());
            *all.entry(key(root)).or_insert_with(|| {
                let tips = CreateWindowExW(
                    WS_EX_TOPMOST,
                    TOOLTIPS_CLASSW,
                    None,
                    WS_POPUP | WINDOW_STYLE(TTS_ALWAYSTIP | TTS_NOPREFIX),
                    0,
                    0,
                    0,
                    0,
                    Some(root),
                    None,
                    Some(window::instance()),
                    None,
                )
                .unwrap_or_default();
                window::send(tips, TTM_SETMAXTIPWIDTH, 0, 400);
                tips
            })
        }
    });
    remove_tooltip(control);
    if text.is_empty() {
        return;
    }
    let mut buffer = wide(text);
    let mut info = tool_info(root, control);
    info.lpszText = PWSTR(buffer.as_mut_ptr());
    // The tooltip copies the text.
    window::send_ref(tips, TTM_ADDTOOLW, 0, &mut info);
}

/// Drops what was remembered about a control that is being destroyed.
pub fn forget(control: HWND) {
    COLORS.with(|c| c.borrow_mut().remove(&key(control)));
    LISTS.with(|l| l.borrow_mut().remove(&key(control)));
}
