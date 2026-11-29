//! Windows' own slider (so the keyboard and screen readers work with it), drawn to match
//! the panel. It paints solid; on glass its whole layer is blended like the rest.

use blankr_core::theme::{ACCENT, BASE, Rgba, TEXT, rgb};
use blankr_ui::win::windows::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT};
use blankr_ui::win::windows::Win32::UI::Controls::{
    CDDS_ITEMPREPAINT, CDDS_PREPAINT, CDRF_NOTIFYITEMDRAW, CDRF_SKIPDEFAULT, NM_CUSTOMDRAW, NMCUSTOMDRAW, TBCD_CHANNEL,
    TBCD_THUMB, TBCD_TICS, TBM_SETPAGESIZE, TBM_SETPOS, TBM_SETRANGE, TBS_NOTICKS,
};
use blankr_ui::win::windows::Win32::UI::WindowsAndMessaging::{WINDOW_EX_STYLE, WS_TABSTOP, WS_VISIBLE};
use blankr_ui::win::windows::core::w;
use blankr_ui::win::{Canvas, blend, create_control, send, set_colors, themed};

pub fn create(parent: HWND, name: &str, value: u8, background: Rgba) -> HWND {
    let style = TBS_NOTICKS | WS_VISIBLE.0 | WS_TABSTOP.0;
    let control = create_control(w!("msctls_trackbar32"), name, style, WINDOW_EX_STYLE::default(), parent);
    send(control, TBM_SETRANGE, 0, 100 << 16);
    send(control, TBM_SETPAGESIZE, 0, 10);
    send(control, TBM_SETPOS, 1, isize::from(value));
    set_colors(control, themed(TEXT), background);
    control
}

/// Draws the track and the knob. `None` for other notifications.
pub fn draw(lparam: LPARAM, scale: f64) -> Option<LRESULT> {
    // SAFETY: every WM_NOTIFY starts with this header; custom draw ones carry the rest.
    let custom = unsafe {
        let custom = &*(lparam.0 as *const NMCUSTOMDRAW);
        if custom.hdr.code != NM_CUSTOMDRAW {
            return None;
        }
        custom
    };
    if custom.dwDrawStage == CDDS_PREPAINT {
        return Some(LRESULT(CDRF_NOTIFYITEMDRAW as isize));
    }
    if custom.dwDrawStage != CDDS_ITEMPREPAINT {
        return None;
    }
    let chrome = themed(BASE);
    let area = custom.rc;
    match custom.dwItemSpec as u32 {
        TBCD_CHANNEL => {
            let middle = (area.top + area.bottom) / 2;
            let half = (2.0 * scale).round() as i32;
            let track = RECT { top: middle - half, bottom: middle + half, ..area };
            Canvas::paint(custom.hdc, track, |canvas| {
                canvas.fill(canvas.bounds(), chrome);
                canvas.round(canvas.bounds(), f64::from(half), blend(Rgba { a: 0.25, ..themed(TEXT) }, chrome));
            });
        }
        TBCD_THUMB => {
            Canvas::paint(custom.hdc, area, |canvas| {
                canvas.fill(canvas.bounds(), chrome);
                let side = canvas.width.min(canvas.height);
                let (left, top) = ((canvas.width - side) / 2, (canvas.height - side) / 2);
                let knob = RECT { left, top, right: left + side, bottom: top + side };
                canvas.round(knob, f64::from(side) / 2.0, themed(ACCENT));
                let inner = (side as f64 * 0.3) as i32;
                let dot = RECT {
                    left: knob.left + inner,
                    top: knob.top + inner,
                    right: knob.right - inner,
                    bottom: knob.bottom - inner,
                };
                canvas.round(dot, f64::from(dot.right - dot.left) / 2.0, rgb(0xFFFFFF));
            });
        }
        TBCD_TICS => {}
        _ => return None,
    }
    Some(LRESULT(CDRF_SKIPDEFAULT as isize))
}
