//! The menu bar and its popups: the bar drawn in a window's non-client area, the popup menu
//! windows (the system's menu class, #32768) and their items, DrawMenuBar, EndMenu (the menu loop,
//! [`crate::menuloop`], ends at its next message), GetMenuItemRect and GetMenuCheckMarkDimensions;
//! the state of the menu loop running in the process, which the bar's drawing reads.
//!
//! The bar is one row of the menu font (Tahoma, 8 points): each item its text with [`BAR_PAD`]
//! pixels on either side, the mnemonic underlined, a grayed item embossed. The selected item is
//! raised while the bar alone is selected, sunken while its popup is open. A popup's items are
//! [`item_height`] pixels high (a separator [`SEPARATOR`]): the check mark (Marlett's, or a radio
//! item's bullet) in its first column, the text, the accelerator text after its tab
//! right-aligned, the arrow of a nested popup in its last column; the selected item in
//! COLOR_HIGHLIGHT. With SPI_GETKEYBOARDCUES off (Windows 2000's default: menus `cues`) the
//! mnemonics' underlines are hidden, whatever the window's UISF_HIDEACCEL, but while Alt is held
//! (the bar of the window the default procedure is handed Alt's WM_SYSKEYDOWN for, redrawn as Alt
//! goes down and again as it comes up, as Windows 2000's xxxDrawMenuBarUnderlines does: menus
//! `underline`) and while the keyboard menu loop runs (inferred).

use core::sync::atomic::{AtomicU32, Ordering};

use rtl::display::{
    COLOR_3DHILIGHT,
    COLOR_3DSHADOW,
    COLOR_GRAYTEXT,
    COLOR_HIGHLIGHT,
    COLOR_HIGHLIGHTTEXT,
    COLOR_MENU,
    COLOR_MENUTEXT,
};
use rtl::gdi::{Rect, TRANSPARENT};
use rtl::menu::{
    MenuItemAnswer,
    MFS_CHECKED,
    MFT_RADIOCHECK,
    MFT_SEPARATOR,
    MF_BYPOSITION,
    MF_DISABLED,
    MF_GRAYED,
};
use rtl::nonclient::MENU;
use rtl::user::{
    WM_ERASEBKGND,
    WM_NULL,
    WM_PAINT,
    WS_EX_DLGMODALFRAME,
    WS_EX_TOOLWINDOW,
    WS_EX_WINDOWEDGE,
};

use crate::draw::{
    self,
    BDR_RAISEDINNER,
    BDR_SUNKENOUTER,
    BF_RECT,
    DT_CENTER,
    DT_LEFT,
    DT_NOPREFIX,
    DT_RIGHT,
    DT_SINGLELINE,
    DT_VCENTER,
};
use crate::imports;
use crate::nonclient::{self, color, Framed, Glyph};
use crate::{message, paint, window};

/// The menu class's atom: the documented #32768.
pub const MENU_CLASS_ATOM: u16 = 0x8000;
/// A popup menu window's extra bytes: its menu at 0, its selected item at 4 (-1 for none).
pub const MENU_EXTRA: i32 = 8;
pub(crate) const EXTRA_MENU: i32 = 0;
pub(crate) const EXTRA_SELECTED: i32 = 4;

/// A bar item's room either side of its text.
pub const BAR_PAD: i32 = 6;
/// A popup's columns: the check mark's (the text starts after it) and the arrow's.
const CHECK_COLUMN: i32 = 17;
const ARROW_COLUMN: i32 = 17;
/// The gap between an item's text and its accelerator text.
const ACCEL_GAP: i32 = 16;
/// A separator's height.
pub const SEPARATOR: i32 = 9;

/// The popup windows' styles: a popup with a dialog frame (Windows 2000's menus have its raised
/// edge), a tool window, over every other window.
pub(crate) const POPUP_STYLE: u32 = 0x8000_0000;
pub(crate) const POPUP_EX_STYLE: u32 =
    WS_EX_DLGMODALFRAME | WS_EX_WINDOWEDGE | WS_EX_TOOLWINDOW | 0x0000_0008;

/// The window whose menu loop runs in this process (0 for none), its bar's selected item
/// (u32::MAX for none) and whether that item's popup is open, for the drawing of its bar; whether
/// EndMenu asked the loop to end.
pub(crate) static OWNER: AtomicU32 = AtomicU32::new(0);
pub(crate) static BAR_SELECTED: AtomicU32 = AtomicU32::new(u32::MAX);
pub(crate) static BAR_OPEN: AtomicU32 = AtomicU32::new(0);
pub(crate) static END_MENU: AtomicU32 = AtomicU32::new(0);
/// The thread the menu loop runs on (its id), whose EndMenu alone ends it.
pub(crate) static LOOP_THREAD: AtomicU32 = AtomicU32::new(0);
/// The popup windows the loop shows, by level (0 for none), for GetMenuItemRect to find a popup
/// menu's window by.
pub(crate) static SHOWN: [AtomicU32; crate::menuloop::LEVELS] =
    [const { AtomicU32::new(0) }; crate::menuloop::LEVELS];

/// The window the running menu loop shows the popup `menu` in, if it shows it.
fn shown_popup(menu: usize) -> Option<usize> {
    SHOWN
        .iter()
        .map(|shown| shown.load(Ordering::Acquire) as usize)
        .find(|&popup| popup != 0 && popup_state(popup).0 == menu)
}

/// The menu loop of `owner` begins on the calling thread: false while another loop runs in the
/// process.
pub(crate) fn begin_loop(owner: usize) -> bool {
    if OWNER
        .compare_exchange(0, owner as u32, Ordering::AcqRel, Ordering::Acquire)
        .is_err()
    {
        return false;
    }
    LOOP_THREAD.store(rtl::sys::current_thread_id(), Ordering::Release);
    true
}

/// The window whose bar shows its mnemonics' underlines while Alt is held, 0 for none.
static ALT_HELD: AtomicU32 = AtomicU32::new(0);

/// Alt gone down (`held`) or up for the window `window`: its bar's underlines shown or hidden
/// again, the bar redrawn when that changes them.
pub fn alt_held(window: usize, held: bool) {
    let shown = if held { window as u32 } else { 0 };
    let before = ALT_HELD.swap(shown, Ordering::AcqRel);
    if before != shown {
        for changed in [before, shown] {
            if changed != 0 && window::is_window_alive(changed as usize) {
                redraw_bar(changed as usize);
            }
        }
    }
}

/// The window whose menu loop runs in this process, 0 for none.
pub fn loop_owner() -> usize {
    OWNER.load(Ordering::Acquire) as usize
}

/// The selection of `window`'s bar while its menu loop runs: the item, and whether its popup is
/// open.
pub fn bar_selection(window: usize) -> Option<(u32, bool)> {
    (loop_owner() == window && window != 0)
        .then(|| BAR_SELECTED.load(Ordering::Acquire))
        .filter(|&item| item != u32::MAX)
        .map(|item| (item, BAR_OPEN.load(Ordering::Acquire) != 0))
}

// --- The items -----------------------------------------------------------------------------------

/// The item at `position` of `menu`; none past its end.
pub(crate) fn item(menu: usize, position: u32) -> Option<MenuItemAnswer> {
    crate::menu::query(menu, position, MF_BYPOSITION).ok()
}

/// How many items `menu` has.
pub(crate) fn count(menu: usize) -> u32 {
    item(menu, 0).map_or(0, |answer| answer.count)
}

/// Whether the item is a separator.
pub(crate) fn is_separator(item: &MenuItemAnswer) -> bool {
    item.item_type & MFT_SEPARATOR != 0
}

/// Whether the item is grayed or disabled.
pub(crate) fn is_dimmed(item: &MenuItemAnswer) -> bool {
    item.state & (MF_GRAYED | MF_DISABLED) != 0
}

/// The item's label and accelerator text: its text before and after its first tab.
pub(crate) fn parts(item: &MenuItemAnswer) -> (&[u16], &[u16]) {
    let text = item.text();
    match text.iter().position(|&unit| unit == u16::from(b'\t')) {
        Some(tab) => (&text[..tab], &text[tab + 1..]),
        None => (text, &[]),
    }
}

/// The width of `label` in the DC's font, its prefixes left out.
fn label_width(dc: usize, label: &[u16]) -> i32 {
    let (_, rect) = draw::draw_text_in(
        dc,
        label,
        Rect::default(),
        DT_LEFT | DT_SINGLELINE | draw::DT_CALCRECT,
    );
    rect.right - rect.left
}

/// `f`'s answer for a DC of the screen with the menu font selected (released after); none when no
/// DC could be had.
pub(crate) fn with_menu_dc<R>(f: impl FnOnce(usize) -> R) -> Option<R> {
    let dc = imports::get_dc(0).ok()? as usize;
    let previous = select_menu_font(dc);
    let answer = f(dc);
    if let Some(previous) = previous {
        imports::select_object(dc, previous);
    }
    let _ = imports::delete_dc(dc);
    Some(answer)
}

/// The font the menus are drawn in selected into `dc`: the DC's font before.
pub(crate) fn select_menu_font(dc: usize) -> Option<usize> {
    let font = nonclient::menu_font();
    (font != 0)
        .then(|| imports::select_object(dc, font))
        .flatten()
}

/// DT_HIDEPREFIX while the mnemonics' underlines are hidden: the keyboard cues off
/// (SPI_GETKEYBOARDCUES), Alt not held over a bar and no keyboard menu loop running in the
/// process; 0 otherwise.
fn hidden_prefixes() -> u32 {
    prefixes_for(
        crate::display::keyboard_cues(),
        loop_owner() | ALT_HELD.load(Ordering::Acquire) as usize,
    )
}

/// [`hidden_prefixes`]'s rule, for the keyboard cues `cues` and `owner`, the loop's owner or the
/// window Alt is held over.
fn prefixes_for(cues: bool, owner: usize) -> u32 {
    if !cues && owner == 0 {
        draw::DT_HIDEPREFIX
    } else {
        0
    }
}

/// The text of an item drawn into `rect`: COLOR_MENUTEXT, the selection's text color, or a dimmed
/// item's (embossed unless selected); its mnemonic's underline hidden as [`hidden_prefixes`] says.
fn draw_label(dc: usize, label: &[u16], rect: Rect, format: u32, dimmed: bool, selected: bool) {
    let format = format | hidden_prefixes();
    imports::set_bk_mode(dc, TRANSPARENT);
    let ink = |index: u32| imports::set_text_color(dc, crate::display::get_sys_color(index as i32));
    if dimmed && !selected {
        ink(COLOR_3DHILIGHT);
        let offset = Rect {
            left: rect.left + 1,
            top: rect.top + 1,
            right: rect.right + 1,
            bottom: rect.bottom + 1,
        };
        draw::draw_text_in(dc, label, offset, format);
        ink(COLOR_3DSHADOW);
    } else if dimmed {
        ink(COLOR_GRAYTEXT);
    } else if selected {
        ink(COLOR_HIGHLIGHTTEXT);
    } else {
        ink(COLOR_MENUTEXT);
    }
    draw::draw_text_in(dc, label, rect, format);
}

// --- The bar -------------------------------------------------------------------------------------

/// The rectangle of the bar item at `index` in the bar `bar`, its height the bar's less the line
/// under it; none past the last item. `dc` has the menu font selected.
pub(crate) fn bar_item(dc: usize, menu: usize, bar: Rect, index: u32) -> Option<Rect> {
    let mut x = bar.left;
    for position in 0..=index {
        let answer = item(menu, position)?;
        let width = label_width(dc, parts(&answer).0) + 2 * BAR_PAD;
        if position == index {
            return Some(Rect {
                left: x,
                top: bar.top,
                right: (x + width).min(bar.right),
                bottom: bar.top + MENU - 1,
            });
        }
        x += width;
    }
    None
}

/// The menu bar of `menu` drawn into `dc` at `bar` (the line under it included), its item
/// `selection` raised, or sunken when its popup is open.
pub fn draw_bar(dc: usize, menu: usize, bar: Rect, selection: Option<(u32, bool)>) {
    draw::fill(dc, bar, color(COLOR_MENU));
    let previous = select_menu_font(dc);
    for index in 0..count(menu) {
        let (Some(answer), Some(rect)) = (item(menu, index), bar_item(dc, menu, bar, index)) else {
            break;
        };
        if rect.left >= bar.right {
            break;
        }
        let mut text_rect = rect;
        match selection {
            Some((selected, open)) if selected == index => {
                if open {
                    draw::draw_edge_in(dc, rect, BDR_SUNKENOUTER, BF_RECT);
                    text_rect.left += 1;
                    text_rect.top += 1;
                    text_rect.right += 1;
                    text_rect.bottom += 1;
                } else {
                    draw::draw_edge_in(dc, rect, BDR_RAISEDINNER, BF_RECT);
                }
            }
            _ => {}
        }
        draw_label(
            dc,
            parts(&answer).0,
            text_rect,
            DT_CENTER | DT_VCENTER | DT_SINGLELINE,
            is_dimmed(&answer),
            false,
        );
    }
    if let Some(previous) = previous {
        imports::select_object(dc, previous);
    }
}

/// The bar of `window` redrawn as it stands (no bar: nothing).
pub(crate) fn redraw_bar(window: usize) {
    let Some(framed) = Framed::of(window) else {
        return;
    };
    let Some(bar) = framed.frame().menu_bar(framed.local()) else {
        return;
    };
    if window::is_window_visible(window) == 0 {
        return;
    }
    let Ok(dc) = imports::get_window_dc(window) else {
        return;
    };
    draw_bar(dc as usize, framed.menu, bar, bar_selection(window));
    let _ = imports::delete_dc(dc as usize);
}

/// DrawMenuBar: the window's menu bar redrawn, its items as they now stand; TRUE, or FALSE with
/// 1400 for a handle naming no window.
#[unsafe(export_name = "f2k_export_DrawMenuBar")]
pub extern "system" fn draw_menu_bar(window: usize) -> u32 {
    if !window::is_window_alive(window) {
        return crate::failed(crate::ERROR_INVALID_WINDOW_HANDLE).unwrap_or(0);
    }
    redraw_bar(window);
    1
}

/// EndMenu: the calling thread's menu loop ended (its owner woken by a WM_NULL); TRUE. Windows
/// 2000's menu state is the thread's: another thread's EndMenu leaves the loop running, TRUE all
/// the same (menus `endmenu`: the loop ends at the WM_CANCELMODE sent to its owner after).
#[unsafe(export_name = "f2k_export_EndMenu")]
pub extern "system" fn end_menu() -> u32 {
    let owner = loop_owner();
    if owner != 0 && LOOP_THREAD.load(Ordering::Acquire) == rtl::sys::current_thread_id() {
        END_MENU.store(1, Ordering::Release);
        let _ = imports::post_message(owner, WM_NULL, 0, 0);
    }
    1
}

// --- The popups ----------------------------------------------------------------------------------

/// A popup item's height: the menu font's height and four pixels, no less than a check mark's
/// cell's and four.
pub fn item_height(dc: usize) -> i32 {
    let height = imports::text_metrics(dc).map_or(16, |metric| metric.height);
    height.max(rtl::nonclient::MENU_CHECK) + 4
}

/// The rectangle of the popup item at `index` of `menu`, in its window's client coordinates
/// `width` wide. `dc` has the menu font selected.
pub(crate) fn popup_item(dc: usize, menu: usize, index: u32, width: i32) -> Option<Rect> {
    let height = item_height(dc);
    let mut y = 0;
    for position in 0..=index {
        let answer = item(menu, position)?;
        let h = if is_separator(&answer) {
            SEPARATOR
        } else {
            height
        };
        if position == index {
            return Some(Rect {
                left: 0,
                top: y,
                right: width,
                bottom: y + h,
            });
        }
        y += h;
    }
    None
}

/// The client size of `menu`'s popup. `dc` has the menu font selected.
pub(crate) fn popup_size(dc: usize, menu: usize) -> (i32, i32) {
    let height = item_height(dc);
    let (mut label, mut accel, mut total) = (0, 0, 0);
    for index in 0..count(menu) {
        let Some(answer) = item(menu, index) else {
            break;
        };
        if is_separator(&answer) {
            total += SEPARATOR;
            continue;
        }
        total += height;
        let (text, keys) = parts(&answer);
        label = label.max(label_width(dc, text));
        if !keys.is_empty() {
            accel = accel.max(label_width(dc, keys));
        }
    }
    let accel = if accel > 0 { ACCEL_GAP + accel } else { 0 };
    (CHECK_COLUMN + label + accel + ARROW_COLUMN, total)
}

/// The items of the popup `menu` drawn into `dc` over its client area `client`, `selected`
/// highlighted.
fn draw_popup(dc: usize, menu: usize, client: Rect, selected: Option<u32>) {
    draw::fill(dc, client, color(COLOR_MENU));
    let previous = select_menu_font(dc);
    for index in 0..count(menu) {
        let (Some(answer), Some(rect)) = (
            item(menu, index),
            popup_item(dc, menu, index, client.right - client.left),
        ) else {
            break;
        };
        if is_separator(&answer) {
            let middle = rect.top + SEPARATOR / 2;
            let line = |top: i32, index: u32| {
                let row = Rect {
                    left: rect.left + 1,
                    top,
                    right: rect.right - 1,
                    bottom: top + 1,
                };
                draw::fill(dc, row, color(index));
            };
            line(middle - 1, COLOR_3DSHADOW);
            line(middle, COLOR_3DHILIGHT);
            continue;
        }
        let is_selected = selected == Some(index);
        if is_selected {
            draw::fill(dc, rect, color(COLOR_HIGHLIGHT));
        }
        let dimmed = is_dimmed(&answer);
        let ink = if is_selected {
            COLOR_HIGHLIGHTTEXT
        } else {
            COLOR_MENUTEXT
        };
        if answer.state & MFS_CHECKED != 0 {
            let glyph = if answer.item_type & MFT_RADIOCHECK != 0 {
                Glyph::Bullet
            } else {
                Glyph::Check
            };
            let column = Rect {
                right: rect.left + CHECK_COLUMN,
                ..rect
            };
            nonclient::draw_glyph(dc, glyph, column, !dimmed || is_selected, ink);
        }
        let (label, keys) = parts(&answer);
        let text = Rect {
            left: rect.left + CHECK_COLUMN,
            right: rect.right - ARROW_COLUMN,
            ..rect
        };
        let format = DT_VCENTER | DT_SINGLELINE;
        draw_label(dc, label, text, DT_LEFT | format, dimmed, is_selected);
        if !keys.is_empty() {
            draw_label(
                dc,
                keys,
                text,
                DT_RIGHT | DT_NOPREFIX | format,
                dimmed,
                is_selected,
            );
        }
        if answer.submenu != 0 {
            let column = Rect {
                left: rect.right - ARROW_COLUMN,
                ..rect
            };
            nonclient::draw_glyph(dc, Glyph::Arrow, column, !dimmed || is_selected, ink);
        }
    }
    if let Some(previous) = previous {
        imports::select_object(dc, previous);
    }
}

/// A popup menu window's menu and selection, from its extra bytes.
fn popup_state(window: usize) -> (usize, Option<u32>) {
    let menu = window::get_window_long_w(window, EXTRA_MENU) as u32 as usize;
    let selected = window::get_window_long_w(window, EXTRA_SELECTED);
    (menu, (selected >= 0).then_some(selected as u32))
}

/// The popup window's items drawn into a DC of its client area, as they now stand.
pub(crate) fn redraw_popup(window: usize) {
    let (menu, selected) = popup_state(window);
    let Some(client) = window::client_rect(window) else {
        return;
    };
    let Ok(dc) = imports::get_dc(window) else {
        return;
    };
    draw_popup(dc as usize, menu, client, selected);
    let _ = imports::delete_dc(dc as usize);
}

/// The menu class's procedure (#32768), both forms: its items painted on WM_PAINT, its background
/// the menu's color; the rest the default procedure's.
pub fn menu_proc(window: usize, message: u32, wparam: u32, lparam: i32, ansi: bool) -> i32 {
    match message {
        WM_PAINT => {
            if let Some(painting) = paint::Painting::begin(window) {
                let (menu, selected) = popup_state(window);
                if let Some(client) = window::client_rect(window) {
                    draw_popup(painting.dc(), menu, client, selected);
                }
            }
            0
        }
        WM_ERASEBKGND => {
            if let Some(client) = window::client_rect(window) {
                draw::fill(wparam as usize, client, color(COLOR_MENU));
            }
            1
        }
        _ => message::default_procedure(window, message, wparam, lparam, ansi),
    }
}

/// The menu class's wide procedure.
pub extern "system" fn menu_proc_w(window: usize, message: u32, wparam: u32, lparam: i32) -> i32 {
    menu_proc(window, message, wparam, lparam, false)
}

/// The menu class's narrow procedure.
pub extern "system" fn menu_proc_a(window: usize, message: u32, wparam: u32, lparam: i32) -> i32 {
    menu_proc(window, message, wparam, lparam, true)
}

/// GetMenuCheckMarkDimensions: a menu check mark's cell, SM_CXMENUCHECK in the low word and
/// SM_CYMENUCHECK in the high.
#[unsafe(export_name = "f2k_export_GetMenuCheckMarkDimensions")]
pub extern "system" fn get_menu_check_mark_dimensions() -> u32 {
    let cx = crate::display::get_system_metrics(71) as u32;
    let cy = crate::display::get_system_metrics(72) as u32;
    (cx & 0xFFFF) | (cy & 0xFFFF) << 16
}

/// GetMenuItemRect: the rectangle, in screen coordinates, of the item at `position` of `menu`:
/// an item of `window`'s bar where the bar lies in its frame (hidden or not), as wide as its text
/// and its room, its height the bar's less the line under it (the menus fixture's `itemrect`
/// capture); an item of another menu (a popup) at its place in a popup window at the screen's
/// corner. With a NULL window, a popup's item where the running menu loop shows it (Windows 2000's
/// GetMenuPwnd finds the popup's window), FALSE for a popup not shown (`itemrect`). FALSE, the last
/// error untouched, for a NULL window and a bar, or an item past the end; with
/// ERROR_INVALID_MENU_HANDLE for a handle naming no menu.
///
/// # Safety
///
/// `rect` is the caller's RECT, as for the platform's.
#[unsafe(export_name = "f2k_export_GetMenuItemRect")]
pub unsafe extern "system" fn get_menu_item_rect(
    window: usize,
    menu: usize,
    position: u32,
    rect: *mut Rect,
) -> i32 {
    if crate::menu::is_menu(menu) == 0 {
        return 0;
    }
    let found = if window == 0 {
        shown_popup(menu).and_then(|popup| shown_item_rect(popup, position))
    } else {
        item_rect(window, menu, position)
    };
    let Some(found) = found else {
        return 0;
    };
    // SAFETY: the caller's contract.
    unsafe { crate::Out::new(rect) }.set(found);
    1
}

/// The screen rectangle of the item at `position` of `menu`, for [`get_menu_item_rect`].
fn item_rect(window: usize, menu: usize, position: u32) -> Option<Rect> {
    item(menu, position)?;
    let framed = Framed::of(window).filter(|framed| framed.menu == menu);
    with_menu_dc(|dc| match framed {
        Some(framed) => framed
            .frame()
            .menu_bar(framed.rect)
            .and_then(|bar| bar_item(dc, menu, bar, position)),
        None => {
            let (width, _) = popup_size(dc, menu);
            popup_item(dc, menu, position, width)
        }
    })
    .flatten()
}

/// The screen rectangle of the item at `position` of the menu the popup window `popup` shows.
pub(crate) fn shown_item_rect(popup: usize, position: u32) -> Option<Rect> {
    let (menu, _) = popup_state(popup);
    let client = window::window_info(popup).ok()?.client;
    let width = client.right - client.left;
    let found = with_menu_dc(|dc| popup_item(dc, menu, position, width)).flatten()?;
    Some(Rect {
        left: client.left + found.left,
        top: client.top + found.top,
        right: client.left + found.right,
        bottom: client.top + found.bottom,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// With the keyboard cues off, the mnemonics' underlines are hidden outside a keyboard menu
    /// loop.
    #[test]
    fn the_underlines_hide_without_the_keyboard_cues() {
        assert_eq!(prefixes_for(false, 0), draw::DT_HIDEPREFIX);
        assert_eq!(
            prefixes_for(false, 0x1234),
            0,
            "the keyboard loop shows them"
        );
        assert_eq!(prefixes_for(true, 0), 0, "the cues on");
    }

    /// GetMenuCheckMarkDimensions: the check mark's metrics in its two words.
    ///
    /// Pins: user32.GetMenuCheckMarkDimensions
    #[test]
    fn check_mark_dimensions_are_the_metrics() {
        let cell = rtl::nonclient::MENU_CHECK as u32;
        assert_eq!(get_menu_check_mark_dimensions(), cell | cell << 16);
    }
}
