//! The Button control's painting: a push button's raised face, a check box's sunken box and its
//! check mark, a radio button's sunken round box and its dot, a group box's etched frame under its
//! text, and the focus as a dotted rectangle, in the system colors Windows 2000's classic look
//! draws with. Windows 2000 draws the check and radio marks from bitmaps; F2K draws them pixel run
//! by pixel run (a deviation in look only).

use rtl::display::{
    COLOR_3DDKSHADOW,
    COLOR_3DFACE,
    COLOR_3DHILIGHT,
    COLOR_3DLIGHT,
    COLOR_3DSHADOW,
    COLOR_BTNTEXT,
    COLOR_GRAYTEXT,
    COLOR_WINDOW,
    COLOR_WINDOWFRAME,
    COLOR_WINDOWTEXT,
};
use rtl::gdi::{Rect, TRANSPARENT};
use rtl::user::*;

use super::{
    font_of,
    kind,
    parent_of,
    radio,
    state_of,
    style,
    BST_CHECKMASK,
    BST_FOCUS,
    BST_PUSHED,
};

/// DRAWITEMSTRUCT's fields' values for a button drawn whole (winuser.h's).
pub(super) const ODT_BUTTON: u32 = 4;
pub(super) const ODA_DRAWENTIRE: u32 = 0x0001;
pub(super) const ODA_SELECT: u32 = 0x0002;
pub(super) const ODA_FOCUS: u32 = 0x0004;
pub(super) const ODS_SELECTED: u32 = 0x0001;
pub(super) const ODS_DISABLED: u32 = 0x0004;
pub(super) const ODS_FOCUS: u32 = 0x0010;

/// DRAWITEMSTRUCT (winuser.h's), as WM_DRAWITEM's lParam names it.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub(super) struct DrawItemStruct {
    ctl_type: u32,
    ctl_id: u32,
    item_id: u32,
    item_action: u32,
    item_state: u32,
    hwnd_item: u32,
    hdc: u32,
    rc_item: Rect,
    item_data: u32,
}

// The tests build dialogs to draw their buttons in.
#[cfg(test)]
use crate::dialog;
use crate::draw::{self, BF_RECT, BF_SOFT, DT_CENTER, DT_LEFT, DT_SINGLELINE, DT_VCENTER};
use crate::{imports, message, window};

/// COLOR_* + 1: a system color as a fill's brush.
pub(super) fn color(index: u32) -> usize {
    index as usize + 1
}

/// A BS_OWNERDRAW button drawn: WM_DRAWITEM to its parent, the DRAWITEMSTRUCT on this frame (the
/// send is the procedure's own call, so the address lives as long as the parent's handling).
///
/// The DC is prepared first, as controls `drawdc` captured Windows 2000's: the font WM_SETFONT gave
/// the button selected (the DC's own, SYSTEM_FONT, for none), and two WM_CTLCOLORBTN sent to the
/// parent, which set the DC's colors (the default procedure's: BTNFACE behind black text), the
/// brush the second answers selected.
pub(super) fn draw_item(window: usize, dc: usize, action: u32) {
    let parent = parent_of(window);
    let font = font_of(window);
    if font != 0 {
        let _ = imports::select_object(dc, font as usize);
    }
    let mut brush = 0;
    for _ in 0..2 {
        brush =
            message::send(parent, WM_CTLCOLORBTN, dc as u32, window as i32).unwrap_or(0) as usize;
    }
    if brush != 0 {
        let _ = imports::select_object(dc, brush);
    }
    let item = item_struct(window, dc, action);
    // WM_DRAWITEM's wParam is the control's id (the dialog manager's convention): the parent
    // indexes its per-control tables with it.
    let _ = message::send(
        parent_of(window),
        WM_DRAWITEM,
        item.ctl_id,
        &raw const item as i32,
    );
}

/// The DRAWITEMSTRUCT a BS_OWNERDRAW button's WM_DRAWITEM carries: the button drawn for `action`,
/// in its own client rectangle, with its state.
pub(super) fn item_struct(window: usize, dc: usize, action: u32) -> DrawItemStruct {
    let client = window::client_rect(window).unwrap_or_default();
    let state = state_of(window);
    let mut item_state = 0;
    if state & BST_PUSHED != 0 {
        item_state |= ODS_SELECTED;
    }
    if state & BST_FOCUS != 0 {
        item_state |= ODS_FOCUS;
    }
    if style(window) & WS_DISABLED != 0 {
        item_state |= ODS_DISABLED;
    }
    let id = window::window_data(window).map_or(0, |data| data.id);
    DrawItemStruct {
        ctl_type: ODT_BUTTON,
        ctl_id: id,
        // Windows 2000 fills itemID with the control's handle for a button (the capture shows
        // a handle where the id would be); only wParam carries the id.
        item_id: window as u32,
        item_action: action,
        item_state,
        hwnd_item: window as u32,
        hdc: dc as u32,
        rc_item: Rect {
            left: 0,
            top: 0,
            right: client.right - client.left,
            bottom: client.bottom - client.top,
        },
        item_data: 0,
    }
}

/// The button drawn into `dc`, its font selected for the text.
pub(super) fn draw_button(window: usize, dc: usize) {
    let Some(client) = window::client_rect(window) else {
        return;
    };
    let font = font_of(window);
    let previous = (font != 0)
        .then(|| imports::select_object(dc, font as usize))
        .flatten();
    let parent = parent_of(window);
    let brush = if parent != 0 {
        message::send(parent, WM_CTLCOLORBTN, dc as u32, window as i32).unwrap_or(0) as usize
    } else {
        0
    };
    let brush = if brush == 0 {
        color(COLOR_3DFACE)
    } else {
        brush
    };
    imports::set_bk_mode(dc, TRANSPARENT);
    let state = state_of(window);
    let disabled = style(window) & WS_DISABLED != 0;
    let text = message::window_text(window).unwrap_or_default();
    let text = text.as_slice();
    let text_color = crate::display::get_sys_color(if disabled {
        COLOR_GRAYTEXT
    } else {
        COLOR_BTNTEXT
    } as i32);
    imports::set_text_color(dc, text_color);
    match kind(window) {
        BS_PUSHBUTTON | BS_DEFPUSHBUTTON => {
            draw::fill(dc, client, color(COLOR_3DFACE));
            let mut face = client;
            if kind(window) == BS_DEFPUSHBUTTON {
                draw::frame_in(dc, face, color(COLOR_WINDOWFRAME));
                face = face.inflate(-1, -1);
            }
            let mut label = face;
            if state & BST_PUSHED != 0 {
                draw::frame_in(dc, face, color(COLOR_3DSHADOW));
                label.left += 1;
                label.top += 1;
            } else {
                draw::draw_edge_in(dc, face, draw::EDGE_RAISED, BF_RECT | BF_SOFT);
            }
            draw::draw_text_in(dc, text, label, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
            if state & BST_FOCUS != 0 {
                draw::focus_rect_in(dc, face.inflate(-3, -3));
            }
        }
        BS_GROUPBOX => {
            // No background fill: the group box paints its frame under its label only, so a
            // repaint dispatched after a sibling above it in the z-order (its dialog's check
            // boxes and radio buttons, which the template creates first) cannot erase their
            // marks and labels.
            let height = imports::text_metrics(dc).map_or(16, |metrics| metrics.height);
            let frame = Rect {
                top: client.top + height / 2,
                ..client
            };
            draw::draw_edge_in(dc, frame, draw::EDGE_ETCHED, BF_RECT);
            if !text.is_empty() {
                let width = imports::text_width(dc, text).unwrap_or(0);
                let label = Rect {
                    left: client.left + 8,
                    top: client.top,
                    right: (client.left + 8 + width + 4).min(client.right),
                    bottom: client.top + height,
                };
                draw::fill(dc, label, brush);
                let label = Rect {
                    left: label.left + 2,
                    ..label
                };
                draw::draw_text_in(dc, text, label, DT_LEFT | DT_SINGLELINE);
            }
        }
        kind => {
            draw::fill(dc, client, brush);
            let size = 13;
            let top = client.top + (client.bottom - client.top - size) / 2;
            let mark = Rect {
                left: client.left,
                top,
                right: client.left + size,
                bottom: top + size,
            };
            let pushed_or_disabled = state & BST_PUSHED != 0 || disabled;
            let check = state & BST_CHECKMASK;
            if radio(kind) {
                draw_radio(dc, mark, check != 0, pushed_or_disabled);
            } else {
                draw_check_box(dc, mark, check, pushed_or_disabled);
            }
            let label = Rect {
                left: client.left + size + 4,
                ..client
            };
            let (_, used) = draw::draw_text_in(
                dc,
                text,
                label,
                DT_LEFT | DT_VCENTER | DT_SINGLELINE | draw::DT_CALCRECT,
            );
            draw::draw_text_in(dc, text, label, DT_LEFT | DT_VCENTER | DT_SINGLELINE);
            if state & BST_FOCUS != 0 && !text.is_empty() {
                let height = used.bottom - used.top;
                let top = label.top + (label.bottom - label.top - height) / 2;
                let around = Rect {
                    left: label.left - 1,
                    top: top - 1,
                    right: (label.left + used.right - used.left + 1).min(client.right),
                    bottom: (top + height + 1).min(client.bottom),
                };
                draw::focus_rect_in(dc, around);
            }
        }
    }
    if let Some(previous) = previous {
        imports::select_object(dc, previous);
    }
}

/// A row of `width` pixels at (`x`, `y`) in the system color `index`.
pub(super) fn run(dc: usize, x: i32, y: i32, width: i32, index: u32) {
    let rect = Rect {
        left: x,
        top: y,
        right: x + width,
        bottom: y + 1,
    };
    draw::fill(dc, rect, color(index));
}

/// A check box's box in `mark` (13 by 13): sunken, white inside (the face's color when pushed or
/// disabled), its check mark for a checked state, a gray one for an indeterminate one.
pub(super) fn draw_check_box(dc: usize, mark: Rect, check: u32, dimmed: bool) {
    let (inner, _) = draw::draw_edge_in(dc, mark, draw::EDGE_SUNKEN, BF_RECT);
    draw::fill(
        dc,
        inner,
        color(if dimmed || check == 2 {
            COLOR_3DFACE
        } else {
            COLOR_WINDOW
        }),
    );
    if check == 0 {
        return;
    }
    let ink = if check == 2 || dimmed {
        COLOR_3DSHADOW
    } else {
        COLOR_WINDOWTEXT
    };
    // The check mark: seven columns, each three pixels high, down to the third and up again.
    let (x, y) = (inner.left + 1, inner.top + 1);
    for (column, top) in [2, 3, 4, 3, 2, 1, 0].into_iter().enumerate() {
        for row in 0..3 {
            run(dc, x + column as i32, y + top + row, 1, ink);
        }
    }
}

/// A radio button's round box in the top left of `mark` (12 by 12), as Windows 2000's classic
/// look colors it: its outer ring 3D shadow above and highlight below, its inner ring dark shadow
/// and light, white inside (the face's color when pushed or disabled), and its dot when checked.
pub(super) fn draw_radio(dc: usize, mark: Rect, checked: bool, dimmed: bool) {
    const SHAPE: [&[u8; 12]; 12] = [
        b"....SSSS....",
        b"..SSDDDDSS..",
        b".SDDWWWWDDH.",
        b".SDWWWWWWLH.",
        b"SDWWWWWWWWLH",
        b"SDWWWWWWWWLH",
        b"SDWWWWWWWWLH",
        b"SDWWWWWWWWLH",
        b".SDWWWWWWLH.",
        b".HLLWWWWLLH.",
        b"..HHLLLLHH..",
        b"....HHHH....",
    ];
    let inside = if dimmed { COLOR_3DFACE } else { COLOR_WINDOW };
    for (y, row) in SHAPE.iter().enumerate() {
        let mut x = 0;
        while x < 12 {
            let pixel = row[x];
            let mut end = x + 1;
            while end < 12 && row[end] == pixel {
                end += 1;
            }
            let index = match pixel {
                b'S' => Some(COLOR_3DSHADOW),
                b'D' => Some(COLOR_3DDKSHADOW),
                b'H' => Some(COLOR_3DHILIGHT),
                b'L' => Some(COLOR_3DLIGHT),
                b'W' => Some(inside),
                _ => None,
            };
            if let Some(index) = index {
                run(
                    dc,
                    mark.left + x as i32,
                    mark.top + y as i32,
                    (end - x) as i32,
                    index,
                );
            }
            x = end;
        }
    }
    if checked {
        let ink = if dimmed {
            COLOR_3DSHADOW
        } else {
            COLOR_WINDOWTEXT
        };
        for (row, (from, width)) in [(5, 2), (4, 4), (4, 4), (5, 2)].into_iter().enumerate() {
            run(dc, mark.left + from, mark.top + 4 + row as i32, width, ink);
        }
    }
}

#[cfg(test)]
mod tests {
    use core::cell::RefCell;

    use rtl::user::{WS_POPUP, WS_VISIBLE};

    use super::*;
    use crate::button::button_proc_w;
    use crate::class::SYSTEM_CLASSES_WANTED;
    use crate::imports::host::procedure;

    std::thread_local! {
        /// The WM_DRAWITEMs the dialog procedure received, as wParam (the lParam is a pointer,
        /// which a 64-bit host cannot carry in a message, as its CREATESTRUCT comment notes).
        static DRAWN: RefCell<std::vec::Vec<u32>> =
            const { RefCell::new(std::vec::Vec::new()) };
        /// The WM_CTLCOLORBTNs and WM_DRAWITEMs the dialog procedure received, in order.
        static SEQUENCE: RefCell<std::vec::Vec<u32>> =
            const { RefCell::new(std::vec::Vec::new()) };
    }

    /// A dialog procedure recording the WM_DRAWITEMs' wParams; every other message to the default.
    fn recorder(window: u32, message: u32, wparam: u32, lparam: i32) -> i32 {
        if matches!(message, WM_DRAWITEM | WM_CTLCOLORBTN) {
            SEQUENCE.with(|sequence| sequence.borrow_mut().push(message));
        }
        if message == WM_DRAWITEM {
            DRAWN.with(|drawn| drawn.borrow_mut().push(wparam));
            return 1;
        }
        message::default_procedure(window as usize, message, wparam, lparam, false)
    }

    /// A dialog template's words begun: the DIALOG header (WS_POPUP, no menu, the dialog class
    /// #32770, no title) with `count` controls, DWORD-aligned.
    fn template_words(count: u16) -> std::vec::Vec<u16> {
        let mut words: std::vec::Vec<u16> = std::vec::Vec::new();
        let dword = |words: &mut std::vec::Vec<u16>, value: u32| {
            words.push(value as u16);
            words.push((value >> 16) as u16);
        };
        dword(&mut words, WS_POPUP);
        dword(&mut words, 0);
        words.extend([count, 10, 20, 200, 100, 0, 0xFFFF, 0x8002, 0]);
        if words.len() % 2 != 0 {
            words.push(0);
        }
        words
    }

    /// A template's control appended to `words`: a button (class ordinal 0x80) of `style`, id
    /// `id`, the rectangle, the NUL-terminated title, no creation data, DWORD-aligned.
    fn template_control(
        words: &mut std::vec::Vec<u16>,
        style: u32,
        rect: [u16; 4],
        id: u16,
        title: &[u16],
    ) {
        let dword = |words: &mut std::vec::Vec<u16>, value: u32| {
            words.push(value as u16);
            words.push((value >> 16) as u16);
        };
        if words.len() % 2 != 0 {
            words.push(0);
        }
        dword(words, WS_CHILD | WS_VISIBLE | style);
        dword(words, 0);
        words.extend([rect[0], rect[1], rect[2], rect[3], id, 0xFFFF, 0x80]);
        words.extend_from_slice(title);
        words.extend([0]);
        if words.len() % 2 != 0 {
            words.push(0);
        }
    }

    /// The words of `words` as a DWORD-aligned template.
    fn template_of(words: std::vec::Vec<u16>) -> std::vec::Vec<u32> {
        words
            .chunks(2)
            .map(|pair| u32::from(pair[0]) | u32::from(*pair.get(1).unwrap_or(&0)) << 16)
            .collect()
    }

    /// A dialog holding one shown button of id 7 and the BS_* `kind`: the dialog and the button.
    fn dialog_with_button(kind: u32) -> (usize, usize) {
        SYSTEM_CLASSES_WANTED.with(|wanted| wanted.set(true));
        // DIALOG: one control, a button of the kind, id 7.
        let mut words = template_words(1);
        template_control(&mut words, kind, [5, 5, 60, 20], 7, &[0]);
        let template = template_of(words);
        // SAFETY: the template above, whole.
        let dialog = unsafe {
            dialog::create_dialog_indirect_param_w(
                0x40_0000,
                template.as_ptr().cast(),
                0,
                procedure(recorder) as usize,
                0,
            )
        };
        assert_ne!(dialog, 0);
        let button = dialog::child_by_id(dialog, 7);
        assert_ne!(button, 0);
        (dialog, button)
    }

    /// A BS_OWNERDRAW button's WM_PAINT goes to the parent as WM_DRAWITEM, wParam the control's id
    /// (the dialog manager indexes its per-control tables by it); the DRAWITEMSTRUCT it carries
    /// names a button drawn whole, in the button's client rectangle. Two WM_CTLCOLORBTN to the
    /// parent prepare the DC before it (controls `drawdc`).
    #[test]
    fn an_owner_drawn_buttons_paint_is_the_parents_draw_item() {
        let (_dialog, button) = dialog_with_button(BS_OWNERDRAW);
        DRAWN.with(|drawn| drawn.borrow_mut().clear());
        SEQUENCE.with(|sequence| sequence.borrow_mut().clear());
        assert_eq!(button_proc_w(button, WM_PAINT, 0, 0), 0);
        assert_eq!(DRAWN.with(|drawn| drawn.borrow().clone()), [7]);
        assert_eq!(
            SEQUENCE.with(|sequence| sequence.borrow().clone()),
            [WM_CTLCOLORBTN, WM_CTLCOLORBTN, WM_DRAWITEM]
        );
        let item = item_struct(button, 0x1234, ODA_DRAWENTIRE);
        let client = window::client_rect(button).unwrap();
        assert_eq!(item.ctl_type, ODT_BUTTON);
        assert_eq!(item.ctl_id, 7);
        assert_eq!(item.item_id, button as u32);
        assert_eq!(item.item_action, ODA_DRAWENTIRE);
        assert_eq!(item.item_state, 0);
        assert_eq!(item.hwnd_item, button as u32);
        assert_eq!(item.hdc, 0x1234);
        assert_eq!(
            item.rc_item,
            Rect {
                left: 0,
                top: 0,
                right: client.right - client.left,
                bottom: client.bottom - client.top,
            }
        );
    }

    /// calc.exe's scientific view pins this: a BS_GROUPBOX created after the check boxes and
    /// radio buttons of its dialog is below them in the z-order, but when its WM_PAINT is
    /// dispatched after theirs, its paint fills its whole client with the face brush over their
    /// marks and labels, and the check boxes render as empty rectangles. This paints a check box
    /// and then the overlapping group box into one DC, as the paint DC the kernel hands out
    /// uncut by the sibling above, and pins what of the check box survives.
    #[test]
    fn a_group_box_painted_after_a_check_box_covers_it() {
        use rtl::testing::wide_z;

        use crate::imports::host::canvas::{canvas, reset_canvas, CANVAS_DC};
        SYSTEM_CLASSES_WANTED.with(|wanted| wanted.set(true));
        // The check box first, the group box after it (so the box is below it in the z-order).
        let mut words = template_words(2);
        template_control(
            &mut words,
            BS_AUTOCHECKBOX,
            [4, 4, 40, 20],
            140,
            &wide_z("Inv"),
        );
        template_control(&mut words, BS_GROUPBOX, [0, 0, 40, 30], 0xFFFF, &[0]);
        let template = template_of(words);
        // SAFETY: the template above, whole.
        let dialog = unsafe {
            dialog::create_dialog_indirect_param_w(
                0x40_0000,
                template.as_ptr().cast(),
                0,
                procedure(recorder) as usize,
                0,
            )
        };
        assert_ne!(dialog, 0);
        let check_box = dialog::child_by_id(dialog, 140);
        let group_box = dialog::child_by_id(dialog, 0xFFFF);
        assert_ne!(check_box, 0);
        assert_ne!(group_box, 0);
        let text = wide_z("Inv");
        // SAFETY: the test's own NUL-terminated text.
        let _ = imports::def_set_text(check_box, text.as_ptr() as usize);
        reset_canvas();
        draw_button(check_box, CANVAS_DC);
        draw_button(group_box, CANVAS_DC);
        // The check box's sunken inner edge at (2, 14): COLOR_3DDKSHADOW, unless the group box's
        // fill covered it.
        assert_eq!(
            canvas(|canvas| canvas.at(2, 14)),
            0x0040_4040,
            "the check box's box survives the group box's repaint over it"
        );
    }

    /// A button of another kind paints itself and sends no WM_DRAWITEM.
    #[test]
    fn a_plain_buttons_paint_sends_no_draw_item() {
        let (_dialog, button) = dialog_with_button(BS_PUSHBUTTON);
        DRAWN.with(|drawn| drawn.borrow_mut().clear());
        assert_eq!(button_proc_w(button, WM_PAINT, 0, 0), 0);
        assert!(DRAWN.with(|drawn| drawn.borrow().is_empty()));
    }
}
