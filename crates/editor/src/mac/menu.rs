//! The menu bar.

use blankr_core::theme::Appearance;
use blankr_ui::mac::{mtm, ns};
use objc2::rc::Retained;
use objc2::runtime::Sel;
use objc2::{MainThreadOnly, sel};
use objc2_app_kit::{NSApplication, NSEventModifierFlags, NSMenu, NSMenuItem, NSTextFinderAction};

const COMMAND: NSEventModifierFlags = NSEventModifierFlags::Command;

fn menu(title: &str) -> Retained<NSMenu> {
    NSMenu::initWithTitle(NSMenu::alloc(mtm()), &ns(title))
}

/// A command sent to whatever has the keyboard, then up to the app delegate.
fn item(menu: &NSMenu, title: &str, action: Sel, key: &str) -> Retained<NSMenuItem> {
    // SAFETY: every action used here takes one object argument.
    unsafe { menu.addItemWithTitle_action_keyEquivalent(&ns(title), Some(action), &ns(key)) }
}

fn item_with(menu: &NSMenu, title: &str, action: Sel, key: &str, modifiers: NSEventModifierFlags) {
    item(menu, title, action, key).setKeyEquivalentModifierMask(modifiers);
}

fn separator(menu: &NSMenu) {
    menu.addItem(&NSMenuItem::separatorItem(mtm()));
}

fn submenu(parent: &NSMenu, title: &str) -> Retained<NSMenu> {
    let child = menu(title);
    let holder = NSMenuItem::new(mtm());
    holder.setTitle(&ns(title));
    holder.setSubmenu(Some(&child));
    parent.addItem(&holder);
    child
}

/// System, Light and Dark; the app delegate ticks the one in use.
pub fn appearance_items(menu: &NSMenu) {
    for (index, appearance) in Appearance::ALL.iter().enumerate() {
        item(menu, appearance.title(), sel!(blankrAppearance:), "").setTag(index as isize);
    }
}

pub fn install(application: &NSApplication) {
    let shift = NSEventModifierFlags::Shift;
    let option = NSEventModifierFlags::Option;
    let bar = menu("");

    let app = submenu(&bar, "blankr.");
    item(&app, "About blankr.", sel!(orderFrontStandardAboutPanel:), "");
    separator(&app);
    item(&app, "Quick Notes & Clipboard", sel!(blankrShowPanel:), "");
    item(&app, "Run in Menu Bar", sel!(blankrToggleBackground:), "");
    separator(&app);
    let services = submenu(&app, "Services");
    application.setServicesMenu(Some(&services));
    separator(&app);
    item(&app, "Hide blankr.", sel!(hide:), "h");
    item_with(&app, "Hide Others", sel!(hideOtherApplications:), "h", COMMAND | option);
    item(&app, "Show All", sel!(unhideAllApplications:), "");
    separator(&app);
    item(&app, "Quit blankr.", sel!(terminate:), "q");

    let file = submenu(&bar, "File");
    item(&file, "New Tab", sel!(blankrNewTab:), "t");
    item(&file, "Open\u{2026}", sel!(blankrOpen:), "o");
    separator(&file);
    item(&file, "Close", sel!(performClose:), "w");

    let edit = submenu(&bar, "Edit");
    item(&edit, "Undo", sel!(undo:), "z");
    item_with(&edit, "Redo", sel!(redo:), "z", COMMAND | shift);
    separator(&edit);
    item(&edit, "Cut", sel!(cut:), "x");
    item(&edit, "Copy", sel!(copy:), "c");
    item(&edit, "Paste", sel!(paste:), "v");
    item_with(&edit, "Paste and Match Style", sel!(pasteAsPlainText:), "v", COMMAND | option | shift);
    item(&edit, "Delete", sel!(delete:), "");
    item(&edit, "Select All", sel!(selectAll:), "a");
    separator(&edit);
    let find = submenu(&edit, "Find");
    let finder = |title: &str, action: NSTextFinderAction, key: &str, modifiers| {
        let entry = item(&find, title, sel!(performTextFinderAction:), key);
        entry.setKeyEquivalentModifierMask(modifiers);
        entry.setTag(action.0);
    };
    finder("Find\u{2026}", NSTextFinderAction::ShowFindInterface, "f", COMMAND);
    finder("Find and Replace\u{2026}", NSTextFinderAction::ShowReplaceInterface, "f", COMMAND | option);
    finder("Find Next", NSTextFinderAction::NextMatch, "g", COMMAND);
    finder("Find Previous", NSTextFinderAction::PreviousMatch, "g", COMMAND | shift);
    finder("Use Selection for Find", NSTextFinderAction::SetSearchString, "e", COMMAND);

    let view = submenu(&bar, "View");
    item(&view, "Zoom In", sel!(blankrZoomIn:), "+");
    item(&view, "Zoom Out", sel!(blankrZoomOut:), "-");
    item(&view, "Actual Size", sel!(blankrActualSize:), "0");
    separator(&view);
    item_with(&view, "Toggle Line Numbers", sel!(blankrToggleLineNumbers:), "l", COMMAND | option);
    separator(&view);
    appearance_items(&submenu(&view, "Appearance"));
    separator(&view);

    let window = submenu(&bar, "Window");
    item(&window, "Minimize", sel!(performMiniaturize:), "m");
    item(&window, "Zoom", sel!(performZoom:), "");
    separator(&window);
    item(&window, "Bring All to Front", sel!(arrangeInFront:), "");

    let help = submenu(&bar, "Help");

    application.setMainMenu(Some(&bar));
    application.setWindowsMenu(Some(&window));
    application.setHelpMenu(Some(&help));
}
