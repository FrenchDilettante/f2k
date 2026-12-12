//! The Button control: the class user32 registers in every process
//! ([`crate::class::register_system_classes`]), its procedure here in its two forms
//! ([`button_proc_w`], [`button_proc_a`]), as Windows 2000's user32 runs it.
//!
//! A button's state lives in a block of its own, kept by its window's record in [`kept`] (the
//! extra bytes [`BUTTON_EXTRA`] are Windows 2000's 4 for its button record's address, the guiclass
//! capture's cbWndExtra): its check state, pushed and focus bits (BM_GETSTATE's answer), and the
//! font WM_SETFONT gave it. The block is made at the first change and freed at WM_NCDESTROY. Its
//! behaviour, as the controls capture shows Windows 2000's:
//!
//! - BM_SETCHECK checks a check box or a radio button (any nonzero state is checked, but a
//!   three-state box keeps BST_INDETERMINATE), never another kind, and notifies nothing; an auto
//!   radio button checked so leaves its group as it is; a radio button takes WS_TABSTOP checked and
//!   loses it unchecked;
//! - BM_CLICK pushes the button and lets it go: the focus to it (a disabled one keeps none), an
//!   automatic check box toggled, an automatic three-state box stepped, an automatic radio button
//!   checked and its group's others unchecked, and BN_CLICKED sent to the parent, disabled or not;
//! - Space pushes it and its release clicks it, as BM_CLICK;
//! - a radio button the focus reaches unchecked, other than by a click, is notified BN_CLICKED, and
//!   the keyboard's focus (the dialog capture's arrows into a radio group) also clicks it, checking
//!   it; the dialog's initial focus leaves it unchecked;
//! - BM_SETSTYLE sets the style's low word; BM_SETSTATE the pushed bit;
//! - WM_LBUTTONDOWN takes the mouse capture and the focus and pushes it; under the capture
//!   WM_MOUSEMOVE lets it go off the button and pushes it again back over it; WM_LBUTTONUP lets it
//!   go, releases the capture and clicks it when it was still pushed (the mousein capture's button
//!   section: a press and a release over it send BN_CLICKED); a capture taken away mid-press lets
//!   it go unclicked (WM_CAPTURECHANGED); WM_LBUTTONDBLCLK sends BN_DBLCLK for a radio button, an
//!   owner-drawn one or a BS_NOTIFY one, and is another press for the others;
//! - BS_NOTIFY sends BN_SETFOCUS and BN_KILLFOCUS as the focus comes and goes;
//! - an owner-drawn button's focus and pushed state are drawn at once, WM_DRAWITEM with ODA_FOCUS
//!   and ODA_SELECT; the focus leaving redraws it whole too;
//! - WM_GETDLGCODE: DLGC_BUTTON with DLGC_DEFPUSHBUTTON, DLGC_UNDEFPUSHBUTTON or DLGC_RADIOBUTTON
//!   by kind, a group box DLGC_STATIC;
//! - WM_NCHITTEST: a group box answers HTTRANSPARENT, letting the point through to the windows
//!   under it in z-order, so a radio below a group box (a dialog template listing the group box
//!   before its radios) still takes the click; the other kinds get the default answer.
//!
//! It paints in [`drawing`], with the drawing calls in the system colors, as Windows 2000's classic
//! look draws.

use rtl::nonclient::HTTRANSPARENT;
use rtl::user::*;
use rtl::window::{WindowLinks, GWL_STYLE};

use crate::dialog::{self, BN_CLICKED, DLGC_BUTTON, DLGC_DEFPUSHBUTTON, DLGC_RADIOBUTTON};
use crate::dialog::{DLGC_STATIC, DLGC_UNDEFPUSHBUTTON};
use crate::{focus, imports, message, paint, window};

mod drawing;

/// The button kinds the procedure does not draw yet (drawn as a check box), and what Windows 2000
/// draws for each.
const UNDRAWN_KINDS: [(u32, &str); 2] =
    [(0x8, "BS_USERBUTTON buttons"), (0xA, "BS_PUSHBOX buttons")];

/// The style bits the procedure does not draw yet, and what each does.
const UNDRAWN_STYLES: [(u32, &str); 6] = [
    (0x0020, "BS_LEFTTEXT (the text left of the box)"),
    (0x0040, "BS_ICON (an icon for the text)"),
    (0x0080, "BS_BITMAP (a bitmap for the text)"),
    (
        0x1000,
        "BS_PUSHLIKE (a check box or radio button drawn as a push button)",
    ),
    (0x2000, "BS_MULTILINE (the text wrapped)"),
    (0x8000, "BS_FLAT (a flat button)"),
];

/// The text alignment bits: horizontal (BS_LEFT, BS_RIGHT, both BS_CENTER) and vertical (BS_TOP,
/// BS_BOTTOM, both BS_VCENTER).
const BS_HORIZONTAL: u32 = 0x0300;
const BS_VERTICAL: u32 = 0x0C00;

/// The notifications beyond BN_CLICKED (winuser.h's BN_*).
const BN_DBLCLK: u32 = 5;
const BN_SETFOCUS: u32 = 6;
const BN_KILLFOCUS: u32 = 7;

/// The cases logged in this process: a kind, a style bit, a message.
static LOGGED: rtl::stub::Logged<16> = rtl::stub::Logged::new();

/// The cases of the button's paint the procedure does not draw yet, logged for the message it is
/// handling (each once per process): its kind, its style bits, a text alignment other than the
/// one it draws (a push button's text centred both ways, a check box's or radio button's left of
/// centre and centred vertically, a group box's left).
fn log_undrawn(window: usize, call: (usize, u32, u32, i32)) {
    let style = style(window);
    let kind = style & BS_TYPEMASK;
    let log = |key: u32, reason: &dyn core::fmt::Display| {
        crate::stub::message_once(&LOGGED, key, &crate::stub::BUTTON_PROC, reason, call);
    };
    if let Some(&(_, what)) = UNDRAWN_KINDS.iter().find(|&&(undrawn, _)| undrawn == kind) {
        log(
            kind,
            &format_args!("{what} are not yet drawn: the button is drawn as a check box"),
        );
    }
    for &(bit, what) in &UNDRAWN_STYLES {
        if style & bit != 0 {
            log(bit, &format_args!("{what} is not yet drawn"));
        }
    }
    let (horizontal, vertical) = (style & BS_HORIZONTAL, style & BS_VERTICAL);
    let drawn = match kind {
        BS_PUSHBUTTON | BS_DEFPUSHBUTTON => {
            matches!(horizontal, 0 | BS_CENTER) && matches!(vertical, 0 | BS_VCENTER)
        }
        BS_GROUPBOX => matches!(horizontal, 0 | BS_LEFT) && vertical == 0,
        _ => matches!(horizontal, 0 | BS_LEFT) && matches!(vertical, 0 | BS_VCENTER),
    };
    if !drawn {
        log(
            BS_HORIZONTAL | BS_VERTICAL,
            &"a button's text alignment (BS_LEFT, BS_RIGHT, BS_TOP, BS_BOTTOM) is not yet drawn",
        );
    }
}

/// BM_GETSTATE's bits: the check state, pushed, the focus.
pub const BST_CHECKMASK: u32 = 0x0003;
pub const BST_PUSHED: u32 = 0x0004;
pub const BST_FOCUS: u32 = 0x0008;
/// The button is being clicked (BM_CLICK, Space, the mouse): its WM_SETFOCUS clicks nothing.
const CLICKING: u32 = 0x0100;
/// A mouse press took the capture: the button follows the mouse until the release.
const CAPTURED: u32 = 0x0200;

/// The button's extra bytes: Windows 2000's hold its button record's address (F2K's state is in
/// [`kept`]).
pub const BUTTON_EXTRA: i32 = 4;

/// A button's state (Windows 2000's button record, F2K's layout), in the fixed block its window's
/// record in [`kept`] names.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct State {
    /// The check state, the pushed and focus bits (BM_GETSTATE's answer), and the bits of a click
    /// in progress (CLICKING, CAPTURED).
    state: u32,
    /// The font WM_SETFONT gave it.
    font: u32,
}

// SAFETY: two dwords, any bytes.
unsafe impl rtl::pod::Pod for State {}

mod kept {
    use crate::records::Table;

    /// Each button's record: its window, its state block.
    static BUTTONS: Table<2> = Table::new();

    /// The state block `block` kept for `window`; false when the heap has no room for its record.
    pub fn keep(window: usize, block: usize) -> bool {
        BUTTONS.with(|buttons| buttons.set([window, block]))
    }

    /// The state block of `window`.
    pub fn block(window: usize) -> Option<usize> {
        BUTTONS
            .with(|buttons| buttons.get(window))
            .map(|[_, block]| block)
    }

    /// The state block of `window`, no longer kept.
    pub fn forget(window: usize) -> Option<usize> {
        BUTTONS
            .with(|buttons| buttons.take(window))
            .map(|[_, block]| block)
    }
}

/// The state of the button `window`; the default for a window no state block is kept for.
fn load(window: usize) -> State {
    let Some(block) = kept::block(window) else {
        return State::default();
    };
    // SAFETY: the state block its window's record names is the button's own fixed block, made
    // LMEM_ZEROINIT, freed only once its record is dropped; the value is read and dropped at once.
    unsafe { imports::LocalFixed::<State>::new(block) }
        .and_then(|block| block.as_slice().first().copied())
        .unwrap_or_default()
}

/// The state of the button `window` written back, its block made and kept first when it has none.
fn store(window: usize, state: &State) {
    let block = match kept::block(window) {
        Some(block) => block,
        None => {
            let Some(made) = imports::local_alloc(
                imports::LMEM_FIXED | imports::LMEM_ZEROINIT,
                core::mem::size_of::<State>(),
            ) else {
                return;
            };
            if !kept::keep(window, made) {
                imports::local_free(made);
                return;
            }
            made
        }
    };
    // SAFETY: as in `load`: the block is written and dropped at once.
    if let Some(mut block) = unsafe { imports::LocalFixed::<State>::new(block) } {
        if let Some(slot) = block.as_mut_slice().first_mut() {
            *slot = *state;
        }
    }
}

/// The button's state bits: 0 before its block is made.
fn state_of(window: usize) -> u32 {
    load(window).state
}

/// The button's state bits set to `state`.
fn set_state(window: usize, state: u32) {
    let mut s = load(window);
    s.state = state;
    store(window, &s);
}

/// The font WM_SETFONT gave the button: 0 before it is given one.
fn font_of(window: usize) -> u32 {
    load(window).font
}

/// The font WM_SETFONT gave the button set to `font`.
fn set_font(window: usize, font: u32) {
    let mut s = load(window);
    s.font = font;
    store(window, &s);
}

fn style(window: usize) -> u32 {
    window::style_of(window).unwrap_or(0)
}

fn kind(window: usize) -> u32 {
    style(window) & BS_TYPEMASK
}

/// Whether the button's kind has a check state.
fn checkable(kind: u32) -> bool {
    matches!(
        kind,
        BS_CHECKBOX
            | BS_AUTOCHECKBOX
            | BS_RADIOBUTTON
            | BS_3STATE
            | BS_AUTO3STATE
            | BS_AUTORADIOBUTTON
    )
}

fn radio(kind: u32) -> bool {
    matches!(kind, BS_RADIOBUTTON | BS_AUTORADIOBUTTON)
}

/// The button's state changed: `set` set, `clear` cleared, the button redrawn when it shows (an
/// owner-drawn one at once, its focus then its pushed state).
fn change(window: usize, set: u32, clear: u32) {
    let state = state_of(window);
    let changed = (state | set) & !clear;
    if changed == state {
        return;
    }
    set_state(window, changed);
    if kind(window) == BS_OWNERDRAW {
        let flipped = state ^ changed;
        if flipped & BST_FOCUS != 0 {
            draw_now(window, drawing::ODA_FOCUS);
        }
        if flipped & BST_PUSHED != 0 {
            draw_now(window, drawing::ODA_SELECT);
        }
    } else {
        let _ = imports::invalidate_rect(window, 0, false);
    }
}

/// An owner-drawn button shown drawn at once, in a DC of its own: WM_DRAWITEM with `action`.
fn draw_now(window: usize, action: u32) {
    if style(window) & WS_VISIBLE == 0 || parent_of(window) == 0 {
        return;
    }
    let dc = crate::dc::get_dc(window);
    if dc == 0 {
        return;
    }
    drawing::draw_item(window, dc, action);
    crate::dc::release_dc(window, dc);
}

/// A mouse press: the capture and the focus taken, the button pushed.
fn press(window: usize) {
    change(window, CLICKING | CAPTURED, 0);
    crate::mouse::set_capture(window);
    focus::set_focus(window);
    change(window, BST_PUSHED, 0);
}

/// A mouse move under the press's capture: the button pushed while the mouse is over it, let go
/// while it is off it (lParam the point, in the button's client coordinates).
fn follow(window: usize, lparam: i32) {
    let x = i32::from(lparam as u16 as i16);
    let y = i32::from((lparam >> 16) as u16 as i16);
    let over = window::client_rect(window).is_some_and(|client| client.contains(x, y));
    if over {
        change(window, BST_PUSHED, 0);
    } else {
        change(window, 0, BST_PUSHED);
    }
}

/// The release of a mouse press: the button let go, the capture released, and the button clicked
/// when it was still pushed (the mouse over it), as Windows 2000's xxxBNReleaseCapture does.
fn release(window: usize) {
    let pushed = state_of(window) & BST_PUSHED != 0;
    let captured = state_of(window) & CAPTURED != 0;
    change(window, 0, BST_PUSHED | CLICKING | CAPTURED);
    if captured {
        crate::mouse::release_capture();
    }
    if pushed {
        activate(window);
    }
}

/// The check state set (redrawn when it changes).
fn set_check(window: usize, check: u32) {
    change(window, check & BST_CHECKMASK, BST_CHECKMASK & !check);
}

/// BM_SETCHECK: a check box or radio button checked (any nonzero state is checked, but a
/// three-state box keeps BST_INDETERMINATE); a radio button takes WS_TABSTOP when checked and
/// loses it when not, so Tab lands on a group's checked radio (dialog `radiotab`).
fn set_checked(window: usize, wparam: u32) {
    let kind = kind(window);
    if !checkable(kind) {
        return;
    }
    let check = match kind {
        BS_3STATE | BS_AUTO3STATE => wparam.min(2),
        _ => (wparam != 0) as u32,
    };
    set_check(window, check);
    if radio(kind) {
        let style = style(window);
        let changed = if check != 0 {
            style | WS_TABSTOP
        } else {
            style & !WS_TABSTOP
        };
        if changed != style {
            let _ = imports::set_window_long(window, GWL_STYLE, changed, false);
        }
    }
}

/// The click of the button: its automatic check state moved, then BN_CLICKED to its parent.
fn activate(window: usize) {
    let state = state_of(window);
    let check = state & BST_CHECKMASK;
    match kind(window) {
        BS_AUTOCHECKBOX => set_check(window, (check == 0) as u32),
        BS_AUTO3STATE => set_check(window, (check + 1) % 3),
        BS_AUTORADIOBUTTON => {
            set_checked(window, 1);
            uncheck_group(window);
        }
        _ => {}
    }
    notify(window, BN_CLICKED);
}

/// The other radio buttons of the button's group unchecked.
fn uncheck_group(window: usize) {
    let parent = parent_of(window);
    if parent == 0 {
        return;
    }
    // Round the group once: no more steps than the parent has children (a BM_SETCHECK handler
    // that reorders or destroys them cannot keep the walk going).
    let steps = crate::window::children(parent).count();
    let mut current = window;
    for _ in 0..steps {
        let next = dialog::next_group_item_any(parent, current);
        if next == window || next == current || next == 0 {
            break;
        }
        current = next;
        if dialog::dialog_code(current, 0) & DLGC_RADIOBUTTON != 0 {
            let _ = message::send(current, BM_SETCHECK, 0, 0);
        }
    }
}

/// The button's parent, 0 for a top-level button.
fn parent_of(window: usize) -> usize {
    if style(window) & WS_CHILD == 0 {
        return 0;
    }
    window::links(window).map_or(0, |links: WindowLinks| links.parent as usize)
}

/// The notification `code` sent to the button's parent (WM_COMMAND: its id and the code, the
/// button's handle).
fn notify(window: usize, code: u32) {
    let parent = parent_of(window);
    if parent == 0 {
        return;
    }
    let id = window::window_data(window).map_or(0, |data| data.id);
    let _ = message::send(
        parent,
        WM_COMMAND,
        code << 16 | (id & 0xFFFF),
        window as i32,
    );
}

/// BM_CLICK: pushed, the focus taken, let go, clicked.
fn click(window: usize) {
    change(window, BST_PUSHED | CLICKING, 0);
    focus::set_focus(window);
    change(window, 0, BST_PUSHED | CLICKING);
    activate(window);
}

/// The button's procedure, for a message of the narrow (`ansi`) or wide form.
fn button(window: usize, message: u32, wparam: u32, lparam: i32, ansi: bool) -> i32 {
    match message {
        // A group box lets the mouse through to the window under it (controls `edges`:
        // WindowFromPoint finds a radio below a group box listed before it in a dialog
        // template); the other kinds get the default procedure's answer.
        WM_NCHITTEST if kind(window) == BS_GROUPBOX => HTTRANSPARENT as i32,
        WM_GETDLGCODE => {
            (match kind(window) {
                BS_PUSHBUTTON => DLGC_BUTTON | DLGC_UNDEFPUSHBUTTON,
                BS_DEFPUSHBUTTON => DLGC_BUTTON | DLGC_DEFPUSHBUTTON,
                BS_RADIOBUTTON | BS_AUTORADIOBUTTON => DLGC_BUTTON | DLGC_RADIOBUTTON,
                BS_GROUPBOX => DLGC_STATIC,
                _ => DLGC_BUTTON,
            }) as i32
        }
        BM_GETCHECK => {
            if checkable(kind(window)) {
                (state_of(window) & BST_CHECKMASK) as i32
            } else {
                0
            }
        }
        BM_SETCHECK => {
            set_checked(window, wparam);
            0
        }
        BM_GETSTATE => (state_of(window) & (BST_CHECKMASK | BST_PUSHED | BST_FOCUS)) as i32,
        BM_SETSTATE => {
            if wparam != 0 {
                change(window, BST_PUSHED, 0);
            } else {
                change(window, 0, BST_PUSHED);
            }
            0
        }
        BM_SETSTYLE => {
            let style = style(window);
            let changed = (style & 0xFFFF_0000) | (wparam & 0xFFFF);
            if changed != style {
                window::set_window_long_w(window, GWL_STYLE, changed as i32);
            }
            if lparam != 0 {
                let _ = imports::invalidate_rect(window, 0, false);
            }
            0
        }
        BM_CLICK => {
            click(window);
            0
        }
        BM_GETIMAGE | BM_SETIMAGE => {
            crate::stub::message_once(
                &LOGGED,
                message,
                &crate::stub::BUTTON_PROC,
                "a button's image (BM_SETIMAGE, BM_GETIMAGE) is not yet kept",
                (window, message, wparam, lparam),
            );
            message::default_procedure(window, message, wparam, lparam, ansi)
        }
        WM_SETFOCUS => {
            change(window, BST_FOCUS, 0);
            if style(window) & BS_NOTIFY != 0 {
                notify(window, BN_SETFOCUS);
            }
            let state = state_of(window);
            // An unchecked radio the focus reaches notifies BN_CLICKED where it lands, without
            // checking; only the keyboard's focus clicks it (the dialog `radiotab` capture's
            // arrows), the dialog's initial focus leaves it unchecked (the dialog2 `radioclick`
            // capture).
            if radio(kind(window)) && state & (BST_CHECKMASK | CLICKING) == 0 {
                if dialog::focus_by_keyboard() {
                    activate(window);
                } else {
                    notify(window, BN_CLICKED);
                }
            }
            0
        }
        WM_KILLFOCUS => {
            change(window, 0, BST_FOCUS | BST_PUSHED | CLICKING);
            if kind(window) == BS_OWNERDRAW {
                let _ = imports::invalidate_rect(window, 0, false);
            }
            if style(window) & BS_NOTIFY != 0 {
                notify(window, BN_KILLFOCUS);
            }
            0
        }
        WM_LBUTTONDOWN | WM_LBUTTONUP | WM_LBUTTONDBLCLK if kind(window) == BS_GROUPBOX => {
            message::default_procedure(window, message, wparam, lparam, ansi)
        }
        WM_LBUTTONDBLCLK
            if radio(kind(window))
                || kind(window) == BS_OWNERDRAW
                || style(window) & BS_NOTIFY != 0 =>
        {
            notify(window, BN_DBLCLK);
            0
        }
        WM_LBUTTONDOWN | WM_LBUTTONDBLCLK => {
            press(window);
            0
        }
        WM_LBUTTONUP => {
            release(window);
            0
        }
        WM_MOUSEMOVE if state_of(window) & CAPTURED != 0 => {
            follow(window, lparam);
            0
        }
        WM_CAPTURECHANGED if state_of(window) & CAPTURED != 0 => {
            // The capture taken away mid-press: the button let go, unclicked.
            change(window, 0, BST_PUSHED | CLICKING | CAPTURED);
            0
        }
        WM_KEYDOWN if wparam == VK_SPACE => {
            change(window, BST_PUSHED | CLICKING, 0);
            0
        }
        WM_KEYUP if wparam == VK_SPACE => {
            if state_of(window) & BST_PUSHED != 0 {
                change(window, 0, BST_PUSHED | CLICKING);
                activate(window);
            }
            0
        }
        WM_SETFONT => {
            set_font(window, wparam);
            if lparam != 0 {
                let _ = imports::invalidate_rect(window, 0, false);
            }
            0
        }
        WM_GETFONT => font_of(window) as i32,
        WM_NCDESTROY => {
            if let Some(at) = kept::forget(window) {
                imports::local_free(at);
            }
            message::default_procedure(window, message, wparam, lparam, ansi)
        }
        WM_SETTEXT => {
            let answer = message::default_procedure(window, message, wparam, lparam, ansi);
            let _ = imports::invalidate_rect(window, 0, false);
            answer
        }
        WM_ENABLE => {
            let _ = imports::invalidate_rect(window, 0, false);
            0
        }
        WM_ERASEBKGND => 1,
        WM_PAINT => {
            if kind(window) == BS_OWNERDRAW && parent_of(window) != 0 {
                // An owner-drawn button's paint is the parent's WM_DRAWITEM, as Windows 2000's.
                if let Some(painting) = paint::Painting::begin(window) {
                    drawing::draw_item(window, painting.dc(), drawing::ODA_DRAWENTIRE);
                }
            } else {
                log_undrawn(window, (window, message, wparam, lparam));
                if let Some(painting) = paint::Painting::begin(window) {
                    drawing::draw_button(window, painting.dc());
                }
            }
            0
        }
        _ => message::default_procedure(window, message, wparam, lparam, ansi),
    }
}

/// ButtonWndProcW: the Button class's procedure for a wide message.
pub extern "system" fn button_proc_w(window: usize, message: u32, wparam: u32, lparam: i32) -> i32 {
    button(window, message, wparam, lparam, false)
}

/// ButtonWndProcA: the Button class's procedure for a narrow message.
pub extern "system" fn button_proc_a(window: usize, message: u32, wparam: u32, lparam: i32) -> i32 {
    button(window, message, wparam, lparam, true)
}

#[cfg(test)]
mod tests {
    use core::cell::RefCell;

    use rtl::user::{WS_POPUP, WS_VISIBLE};

    use super::*;
    use crate::class::SYSTEM_CLASSES_WANTED;
    use crate::imports::host::procedure;

    std::thread_local! {
        /// The WM_COMMANDs the radio dialog's procedure received: (id, code, lParam).
        static COMMANDS: RefCell<std::vec::Vec<(u32, u32, i32)>> =
            const { RefCell::new(std::vec::Vec::new()) };
    }

    /// A dialog procedure recording the WM_COMMANDs and answering FALSE, as the fixture's
    /// recorder does: the dialog manager's default then handles the message.
    fn rc_recorder(_window: u32, message: u32, wparam: u32, lparam: i32) -> i32 {
        if message == WM_COMMAND {
            COMMANDS.with(|commands| {
                commands
                    .borrow_mut()
                    .push((wparam & 0xFFFF, wparam >> 16, lparam))
            });
        }
        0
    }

    /// The radio dialog of the radioclick pattern: auto radios 301-303 (WS_GROUP on 301), plain
    /// radios 311-312 (WS_GROUP on 311), a disabled auto radio 321 and a push button 330.
    fn radio_dialog() -> usize {
        SYSTEM_CLASSES_WANTED.with(|wanted| wanted.set(true));
        let mut words: std::vec::Vec<u16> = std::vec::Vec::new();
        let dword = |words: &mut std::vec::Vec<u16>, value: u32| {
            words.push(value as u16);
            words.push((value >> 16) as u16);
        };
        dword(&mut words, WS_POPUP);
        dword(&mut words, 0);
        words.extend([7, 10, 20, 200, 100, 0, 0xFFFF, 0x8002, 0]);
        let items: [(u32, u16); 7] = [
            (
                WS_CHILD | WS_VISIBLE | WS_TABSTOP | WS_GROUP | BS_AUTORADIOBUTTON,
                301,
            ),
            (WS_CHILD | WS_VISIBLE | BS_AUTORADIOBUTTON, 302),
            (WS_CHILD | WS_VISIBLE | BS_AUTORADIOBUTTON, 303),
            (WS_CHILD | WS_VISIBLE | WS_GROUP | BS_RADIOBUTTON, 311),
            (WS_CHILD | WS_VISIBLE | BS_RADIOBUTTON, 312),
            (
                WS_CHILD | WS_VISIBLE | WS_DISABLED | BS_AUTORADIOBUTTON,
                321,
            ),
            (WS_CHILD | WS_VISIBLE | WS_TABSTOP | BS_DEFPUSHBUTTON, 330),
        ];
        for (at, (style, id)) in items.iter().enumerate() {
            if words.len() % 2 != 0 {
                words.push(0);
            }
            dword(&mut words, *style);
            dword(&mut words, 0);
            words.extend([5, 5 + 10 * at as u16, 60, 8, *id, 0xFFFF, 0x80, 0, 0]);
        }
        if words.len() % 2 != 0 {
            words.push(0);
        }
        let template: std::vec::Vec<u32> = words
            .chunks(2)
            .map(|pair| u32::from(pair[0]) | u32::from(*pair.get(1).unwrap_or(&0)) << 16)
            .collect();
        // SAFETY: the template above, whole.
        let dialog = unsafe {
            dialog::create_dialog_indirect_param_w(
                0x40_0000,
                template.as_ptr().cast(),
                0,
                procedure(rc_recorder) as usize,
                0,
            )
        };
        assert_ne!(dialog, 0);
        dialog
    }

    /// A mouse click on `control`: a press and a release posted to it, then the queue pumped as
    /// the fixture's loop dispatches what it reads.
    fn click(control: usize) {
        assert_ne!(message::post_message_w(control, WM_LBUTTONDOWN, 0, 0), 0);
        assert_ne!(message::post_message_w(control, WM_LBUTTONUP, 0, 0), 0);
        let mut msg = Msg::default();
        // SAFETY: the test's own MSG.
        while unsafe { message::peek_message_w(&mut msg, 0, 0, 0, PM_REMOVE) } != 0 {
            message::dispatch(&msg, false);
        }
    }

    fn commands() -> std::vec::Vec<(u32, u32, i32)> {
        COMMANDS.with(|commands| commands.take())
    }

    fn checks(dialog: usize, ids: &[u16]) -> std::vec::Vec<i32> {
        ids.iter()
            .map(|&id| {
                let control = dialog::child_by_id(dialog, id as u32);
                assert_ne!(control, 0);
                button_proc_w(control, BM_GETCHECK, 0, 0)
            })
            .collect()
    }

    /// The radioclick pattern's clicks: each radio of the auto group checks itself and unchecks
    /// the others of its WS_GROUP group; a plain radio's click notifies without unchecking its
    /// group; a push button clicks; each click's BN_CLICKED reaches the dialog with the control
    /// as lParam, and the focus follows the click.
    ///
    /// Pins: user32.SendInput's clicks on a dialog's radios, user32.CreateDialogIndirectParamW
    #[test]
    fn radio_buttons_take_mouse_clicks() {
        let dialog = radio_dialog();
        let ids = [301, 302, 303, 311, 312, 321];
        commands();
        assert_eq!(checks(dialog, &ids), [0, 0, 0, 0, 0, 0]);
        for &id in &[301u16, 303, 302, 311, 312, 330] {
            commands();
            click(dialog::child_by_id(dialog, id as u32));
            let clicked = commands();
            assert_eq!(
                clicked,
                [(
                    id as u32,
                    BN_CLICKED,
                    dialog::child_by_id(dialog, id as u32) as i32
                )],
                "click {id}: BN_CLICKED to the dialog, lParam the control"
            );
            assert_eq!(
                focus::get_focus(),
                dialog::child_by_id(dialog, id as u32) as usize
            );
        }
        assert_eq!(
            checks(dialog, &ids),
            [0, 1, 0, 0, 0, 0],
            "the last auto radio clicked stays checked"
        );
        // The auto group: clicking 303 unchecks 301 and 302.
        commands();
        click(dialog::child_by_id(dialog, 303));
        assert_eq!(checks(dialog, &ids), [0, 0, 1, 0, 0, 0]);
        // A plain radio's click checks nothing and unchecks nothing (the controls capture's
        // BS_RADIOBUTTON), but still notifies.
        click(dialog::child_by_id(dialog, 311));
        assert_eq!(checks(dialog, &ids), [0, 0, 1, 0, 0, 0]);
        click(dialog::child_by_id(dialog, 312));
        assert_eq!(checks(dialog, &ids), [0, 0, 1, 0, 0, 0]);
    }

    /// WM_NCHITTEST: a group box answers HTTRANSPARENT, letting the point through to the windows
    /// under it in z-order — a radio below a group box (as in a dialog template that lists the
    /// group box before its radios, each child stacking at the bottom of the z-order) still
    /// receives the mouse click; the other kinds get the default procedure's answer, HTCLIENT in
    /// the client area.
    ///
    /// Pins: user32.CreateWindowExA
    #[test]
    fn a_group_box_lets_the_point_through_its_hit_test() {
        use rtl::nonclient::{HTCLIENT, HTTRANSPARENT};
        use rtl::user::WM_NCHITTEST;

        SYSTEM_CLASSES_WANTED.with(|wanted| wanted.set(true));
        let make = |style: u32| {
            // SAFETY: a class name of the test's own and no name.
            unsafe {
                crate::window::create_window_ex_a(
                    0,
                    c"Button".as_ptr().cast(),
                    core::ptr::null(),
                    rtl::user::WS_POPUP | WS_VISIBLE | style,
                    10,
                    10,
                    100,
                    40,
                    0,
                    0,
                    0,
                    0,
                )
            }
        };
        let group_box = make(BS_GROUPBOX);
        let radio = make(BS_RADIOBUTTON);
        assert_ne!(group_box, 0);
        assert_ne!(radio, 0);
        let at = 15 | 15 << 16;
        assert_eq!(
            button_proc_w(group_box, WM_NCHITTEST, 0, at),
            HTTRANSPARENT as i32,
            "a group box lets the point through to the windows under it"
        );
        assert_eq!(
            button_proc_w(radio, WM_NCHITTEST, 0, at),
            HTCLIENT as i32,
            "a radio's hit test is the default one"
        );
    }

    /// The focus alone does not check an unchecked radio: the dialog's initial focus leaves it
    /// unchecked (the dialog2 `radioclick` capture's line before any click), while the keyboard's
    /// focus (IsDialogMessage's Tab or arrows) clicks it (the dialog `radiotab` capture).
    ///
    /// Pins: user32.CreateDialogIndirectParamW, user32.SetFocus
    #[test]
    fn the_focus_alone_leaves_a_radio_unchecked_the_keyboards_clicks_it() {
        let dialog = radio_dialog();
        let radio = dialog::child_by_id(dialog, 301);
        assert_eq!(button_proc_w(radio, BM_GETCHECK, 0, 0), 0);
        // The dialog's initial focus: the focus set without the keyboard's hand.
        let _ = focus::set_focus(radio);
        assert_eq!(
            button_proc_w(radio, BM_GETCHECK, 0, 0),
            0,
            "the plain focus left the radio unchecked"
        );
        // The keyboard's focus (IsDialogMessage's Tab or arrows set FOCUS_BY_KEYBOARD).
        let _ = focus::set_focus(dialog::child_by_id(dialog, 330));
        dialog::FOCUS_BY_KEYBOARD.store(true, core::sync::atomic::Ordering::Release);
        let _ = focus::set_focus(radio);
        dialog::FOCUS_BY_KEYBOARD.store(false, core::sync::atomic::Ordering::Release);
        assert_eq!(
            button_proc_w(radio, BM_GETCHECK, 0, 0),
            1,
            "the keyboard's focus clicked the radio"
        );
    }
}
