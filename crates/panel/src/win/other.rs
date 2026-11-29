//! The "Other" tab: one card per utility, built from its description in `blankr-core`.

use blankr_core::theme::{CHROME, IDLE_TAB, Rgba, SECONDARY_TEXT, TEXT, rgb};
use blankr_core::tools::{Control, Fix, Id};
use blankr_ui::win::{after, blend, themed};

use super::app::App;
use super::page::{Column, Dropdown, ScrollPage, Style, Tick};

const MARGIN: f64 = 12.0;
const PADDING: f64 = 14.0;
const ORANGE: Rgba = rgb(0xE8871E);

fn card_color() -> Rgba {
    blend(themed(IDLE_TAB), themed(CHROME))
}

pub struct OtherView {
    pub page: ScrollPage,
}

impl OtherView {
    pub fn new(parent: blankr_ui::win::windows::Win32::Foundation::HWND) -> OtherView {
        OtherView { page: ScrollPage::new(parent) }
    }

    pub fn rebuild(&self, app: &App, scale: f64) {
        self.page.build(scale, |c| fill(c, app));
    }
}

fn fill(c: &mut Column, app: &App) {
    let width = c.width() - 2.0 * MARGIN;
    let inner = width - 2.0 * PADDING;
    let left = MARGIN + PADDING;
    let background = card_color();
    c.y = MARGIN;
    let saved = app.settings().tool_choices;
    for id in Id::ALL {
        let info = id.info();
        let top = c.y;
        let style = Style::new(13.0, themed(TEXT), background).semibold();
        c.text_at(info.name, left, top + 12.0, inner - 50.0, style);
        c.switch(info.name, app.tool_on(id), MARGIN + width - PADDING, top + 21.0, card_color, move |on| {
            // Rebuilding the page removes the switch, so act afterwards.
            after(0.0, move || {
                super::with(|app| app.set_tool(id, on));
            });
        });
        c.y = top + 38.0;
        let style = Style::new(11.5, themed(SECONDARY_TEXT), background);
        let (_, height) = c.text_at(info.summary, left, c.y, inner, style);
        c.y += height + 10.0;

        for control in info.controls {
            let value = control.value(&saved);
            let key = control.key();
            let choose = move |value: u32| {
                after(0.0, move || {
                    super::with(|app| app.set_tool_choice(key, value));
                });
            };
            match control {
                Control::Check { title, .. } => {
                    let tick = Tick { title, on: value != 0, size: 12.0, background: card_color };
                    c.checkbox(tick, left, inner, move |on| choose(u32::from(on)));
                    c.y += 28.0;
                }
                Control::Choice { title, choices, .. } => {
                    c.text_at(title, left, c.y + 4.0, 100.0, Style::new(12.0, themed(TEXT), background));
                    let names = choices.iter().map(|(_, name)| *name).collect();
                    let selected = choices.iter().position(|(v, _)| *v == value).unwrap_or(0);
                    let menu = Dropdown { name: title, choices: names, selected, background: card_color };
                    c.dropdown(menu, left + 104.0, 140.0, move |index| {
                        if let Some((value, _)) = choices.get(index) {
                            choose(*value);
                        }
                    });
                    c.y += 32.0;
                }
            }
        }

        if let Some(note) = app.tool_note(id) {
            let (_, height) = c.text_at(&note.text, left, c.y, inner, Style::new(11.5, ORANGE, background));
            c.y += height + 8.0;
            if let Some(fix @ Fix::Accessibility) = note.fix {
                // Only macOS asks for this permission.
                c.button(fix.title(), left, card_color, || {});
                c.y += 32.0;
            }
        }
        c.y += 6.0;
        c.card(MARGIN, top, width);
        c.y += 10.0;
    }
    c.y += 2.0;
}
