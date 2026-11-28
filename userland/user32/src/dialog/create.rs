//! A dialog made from its template: the window, its state and its controls.

use rtl::gdi::{LogFontW, Rect};
use rtl::user::*;
use rtl::window::{FNID_DIALOG, SW_SHOWNORMAL};
use rtl::winerror::{ERROR_INVALID_DATA, ERROR_NOT_ENOUGH_MEMORY};

use super::state::{
    change_flags,
    read_word,
    write_long,
    write_word,
    ANSI_PROC,
    DEFAULT_ID,
    ENDED,
    FLAGS,
    FONT,
    HAS_DEFAULT,
    UNITS,
};
use super::template::predefined_class;
use super::units::{font_units, system_units};
use super::*;
use crate::imports::{self, Creation};
use crate::procedure::Procedure;
use crate::{failed, message, window};

/// The resolution dialog fonts' point sizes become pixels at: F2K's display's, and the captures'
/// (96 DPI, the Small Fonts setting).
const LOGPIXELSY: i32 = 96;

/// What a dialog is made for: the module of its template, class and menu, the owner, the dialog
/// procedure, WM_INITDIALOG's lParam, and whether the creator called the narrow form (the window
/// and controls then the narrow caller's).
#[derive(Clone, Copy)]
pub struct Request {
    pub instance: usize,
    pub owner: usize,
    pub proc: Procedure,
    pub param: i32,
    pub ansi: bool,
    /// The call the dialog is made for, as a log line names it.
    pub call: Call,
}

/// The export a dialog is made through and its arguments (at most five, in order), for the line
/// that logs a case F2K does not handle yet.
#[derive(Clone, Copy)]
pub struct Call {
    pub entry: &'static rtl::stub::Entry,
    pub args: [u64; 5],
}

impl Call {
    /// The dialog export `entry`'s call: its five arguments (a name or template, an address).
    pub fn of(
        entry: &'static rtl::stub::Entry,
        instance: usize,
        name: usize,
        owner: usize,
        proc: usize,
        param: i32,
    ) -> Self {
        Call {
            entry,
            args: [
                instance as u64,
                name as u64,
                owner as u64,
                proc as u64,
                param as u32 as u64,
            ],
        }
    }

    /// The call's line, `reason` the case F2K does not handle yet.
    pub fn unhandled(&self, reason: impl core::fmt::Display) {
        // SAFETY: the dialog exports' arguments, no string among their kinds (a template's name
        // is a pointer's); or MessageBox's, whose strings are the caller's, which the call has
        // read, and which the line reads only where their pages can be read.
        unsafe { crate::stub::unhandled(self.entry, reason, &self.args) };
    }
}

/// The dialog styles not handled yet, each with what it does on Windows 2000.
const UNHANDLED_DIALOG_STYLES: [(u32, &str); 3] = [
    (DS_SYSMODAL, "DS_SYSMODAL (a system-modal, topmost dialog)"),
    (
        DS_CENTERMOUSE,
        "DS_CENTERMOUSE (the dialog centred on the mouse)",
    ),
    (DS_CONTEXTHELP, "DS_CONTEXTHELP (the caption's help button)"),
];

/// The dialog styles' cases logged in this process.
static DIALOG_STYLES_LOGGED: rtl::stub::Logged<8> = rtl::stub::Logged::new();

/// The dialog a template describes, made: the window and its controls, WM_SETFONT and
/// WM_INITDIALOG sent, the focus to WM_INITDIALOG's wParam control when it answered TRUE, shown
/// for WS_VISIBLE when `show` lets it; its handle, or none with the last error (ERROR_INVALID_DATA
/// for a template cut short, the creation's error for a window refused; the part made destroyed).
pub fn create(reader: &mut Reader, request: Request, show: bool) -> Option<usize> {
    let mut face: Face = [0; rtl::gdi::LF_FACESIZE];
    let Some(header) = read_header(reader, &mut face) else {
        return failed(ERROR_INVALID_DATA);
    };
    log_unhandled_styles(&header, &request.call);

    // The font, and the units it gives (the system font's when there is none).
    let font = header.font.and_then(|spec| {
        let mut font = LogFontW {
            height: -mul_div(i32::from(spec.points), LOGPIXELSY, 72),
            width: 0,
            escapement: 0,
            orientation: 0,
            weight: i32::from(spec.weight),
            italic: spec.italic,
            underline: 0,
            strike_out: 0,
            char_set: spec.charset,
            out_precision: 0,
            clip_precision: 0,
            quality: 0,
            pitch_and_family: 0,
            face_name: [0; rtl::gdi::LF_FACESIZE],
        };
        font.face_name = face;
        imports::create_font(&font)
    });
    let (ux, uy) = match font {
        Some(font) => font_units(Some(font)).unwrap_or_else(system_units),
        None => system_units(),
    };

    // The dialog's styles: 4.0's 3D look, a modal frame's extended style, the control parent.
    let mut style = (header.style | DS_3DLOOK) & !WS_VISIBLE;
    let mut ex_style = header.ex_style | WS_EX_CONTROLPARENT;
    if style & DS_MODALFRAME != 0 {
        ex_style |= WS_EX_DLGMODALFRAME;
    }
    if style & DS_CONTROL != 0 {
        style &= !(WS_CAPTION | WS_SYSMENU);
    }

    // Its place: dialog units from the owner's client area (the screen's with DS_ABSALIGN or no
    // owner), centered with DS_CENTER. The template's rectangle is the client area, the window the
    // frame around it (AdjustWindowRectEx's, a menu bar included), so the window starts its
    // frame's width up and left of the template's place (an assumption: the documentation does
    // not say which rectangle it places). A template coordinate of 0x8000 is CW_USEDEFAULT and
    // goes to the creation unconverted (the kernel places a tiled window at the cascade, or the
    // startup info's place).
    const TEMPLATE_USEDEFAULT: i32 = -32768; // 0x8000
    let default_x = header.x == TEMPLATE_USEDEFAULT;
    let default_y = header.y == TEMPLATE_USEDEFAULT;
    let client = Rect {
        left: if default_x {
            0
        } else {
            mul_div(header.x, ux, 4)
        },
        top: if default_y {
            0
        } else {
            mul_div(header.y, uy, 8)
        },
        right: if default_x {
            0
        } else {
            mul_div(header.x, ux, 4)
        } + mul_div(header.cx, ux, 4),
        bottom: if default_y {
            0
        } else {
            mul_div(header.y, uy, 8)
        } + mul_div(header.cy, uy, 8),
    };
    let has_menu = !matches!(header.menu, Field::None);
    let outer = rtl::nonclient::Frame::of(style, ex_style, has_menu).window(client);
    let cx = outer.right - outer.left;
    let cy = outer.bottom - outer.top;
    let (mut x, mut y) = (outer.left, outer.top);
    if style & DS_CENTER != 0 {
        x = (crate::display::get_system_metrics(0) - cx) / 2;
        y = (crate::display::get_system_metrics(1) - cy) / 2;
    } else if request.owner != 0 && style & (WS_CHILD | DS_ABSALIGN) == 0 {
        if let Some(origin) = client_origin(request.owner) {
            x += origin.0;
            y += origin.1;
        }
    }
    if default_x && style & DS_CENTER == 0 {
        x = 0x8000_0000u32 as i32; // CW_USEDEFAULT
        if default_y {
            y = 0x8000; // the kernel's second marker: both default, shown at the cascade
        }
    }

    let class = match header.class {
        Field::None => usize::from(crate::class::DIALOG_CLASS_ATOM),
        Field::Ordinal(atom) => usize::from(atom),
        Field::Text(at) => at,
    };
    let menu = match header.menu {
        Field::None => 0,
        // SAFETY: a number in a pointer's place, or the template's NUL-terminated string.
        Field::Ordinal(id) => unsafe {
            crate::menu::load_menu_w(request.instance, id as usize as *const u16)
        },
        // SAFETY: as above.
        Field::Text(at) => unsafe { crate::menu::load_menu_w(request.instance, at as *const u16) },
    };
    let title = match header.title {
        Field::Text(at) => at,
        _ => 0,
    };
    let created = window::create_or_missing(&Creation {
        ex_style: ex_style
            | if request.ansi {
                window::ANSI_CREATOR
            } else {
                0
            },
        class,
        name: title,
        style,
        x,
        y,
        cx,
        cy,
        parent: request.owner,
        menu,
        instance: request.instance,
        param: 0,
        version: window::EXPECTED_VERSION,
    });
    let dialog = match created {
        Ok(dialog) => dialog,
        Err(missing) => {
            if let Some((_, what)) = missing {
                request.call.unhandled(format_args!(
                    "the dialog's own class could not be made: {what} is not yet implemented"
                ));
            }
            if let Some(font) = font {
                imports::delete_object(font);
            }
            return None;
        }
    };

    // The dialog's state: the mark, the procedure, the font and its units.
    let _ = imports::set_window_fnid(dialog, FNID_DIALOG);
    write_long(dialog, DWL_DLGPROC, request.proc.address);
    let mut flags = 0;
    if request.proc.ansi {
        flags |= ANSI_PROC;
    }
    if let Some(font) = font {
        write_long(dialog, FONT, font as u32);
        write_word(dialog, UNITS, (ux as u16 & 0xFF) | (uy as u16) << 8);
    }
    write_word(dialog, FLAGS, flags);
    let kept = kept::keep(
        dialog,
        request.proc.address,
        request.proc.ansi,
        font.map_or(0, |font| font as u32),
    );
    if !kept {
        // No room for the record: without it the destruction could reach neither the procedure
        // nor the font.
        window::destroy_window(dialog);
        if let Some(font) = font {
            imports::delete_object(font);
        }
        return failed(ERROR_NOT_ENOUGH_MEMORY);
    }
    if let Some(font) = font {
        let _ = message::send(dialog, WM_SETFONT, font as u32, 0);
    }

    // The controls, in the template's order (each made at the bottom of the z-order).
    for _ in 0..header.count {
        let Some(item) = read_item(reader, header.extended) else {
            window::destroy_window(dialog);
            return failed(ERROR_INVALID_DATA);
        };
        let control = match create_control(dialog, &item, request, (ux, uy)) {
            Ok(control) => control,
            Err(missing) => {
                // Windows 2000 makes a DS_NOFAILCREATE dialog without the control (the creation's
                // last error kept); without the flag the dialog fails.
                let no_fail = header.style & DS_NOFAILCREATE != 0;
                if let Some((name, what)) = missing {
                    let outcome = if no_fail {
                        "the dialog is made without it (DS_NOFAILCREATE)"
                    } else {
                        "the dialog fails"
                    };
                    request.call.unhandled(format_args!(
                        "the dialog's control {} of class {name} could not be made, so {outcome}: \
                         {what} is not yet implemented",
                        item.id
                    ));
                }
                if no_fail {
                    continue;
                }
                window::destroy_window(dialog);
                return None;
            }
        };
        if let Some(font) = font {
            let _ = message::send(control, WM_SETFONT, font as u32, 0);
        }
        if read_word(dialog, FLAGS) & HAS_DEFAULT == 0
            && dialog_code(control, 0) & DLGC_DEFPUSHBUTTON != 0
        {
            write_word(dialog, DEFAULT_ID, item.id as u16);
            change_flags(dialog, HAS_DEFAULT, 0);
        }
    }

    // WM_INITDIALOG, wParam the first control the focus may go to.
    let first = next_tab_item(dialog, 0, false);
    let answer = message::send(dialog, WM_INITDIALOG, first as u32, request.param).unwrap_or(0);
    if !window::is_window_alive(dialog) {
        return None;
    }
    if answer != 0 && first != 0 && read_word(dialog, FLAGS) & ENDED == 0 {
        set_dialog_focus(dialog, first);
    }
    if show && header.style & WS_VISIBLE != 0 && read_word(dialog, FLAGS) & ENDED == 0 {
        window::show_window(dialog, SW_SHOWNORMAL);
    }
    Some(dialog)
}

/// The unhandled dialog styles of `header` logged for `call`, each once per process: the
/// [`UNHANDLED_DIALOG_STYLES`], and DS_FIXEDSYS without the template's own font (the fixed system
/// font in the system font's place).
fn log_unhandled_styles(header: &Header, call: &Call) {
    for &(style, what) in &UNHANDLED_DIALOG_STYLES {
        if header.style & style != 0 && DIALOG_STYLES_LOGGED.first(style) {
            call.unhandled(format_args!("{what} is not yet implemented"));
        }
    }
    if header.style & (DS_FIXEDSYS | DS_SETFONT) == DS_FIXEDSYS
        && DIALOG_STYLES_LOGGED.first(DS_FIXEDSYS)
    {
        call.unhandled("DS_FIXEDSYS (the fixed system font) is not yet implemented");
    }
}

/// The screen coordinates of `window`'s client area's origin.
fn client_origin(window: usize) -> Option<(i32, i32)> {
    let mut point = Point { x: 0, y: 0 };
    // SAFETY: a POINT of this function's own.
    (unsafe { window::client_to_screen(window, &raw mut point) } != 0).then_some((point.x, point.y))
}

/// A dialog control made from its template item: its handle; or, with the creation's error, the
/// unregistered system class the control named, if any (see [`window::create_or_missing`]).
fn create_control(
    dialog: usize,
    item: &Item,
    request: Request,
    (ux, uy): (i32, i32),
) -> Result<usize, Option<(&'static str, &'static str)>> {
    let class = match item.class {
        Field::Ordinal(ordinal) => match predefined_class(ordinal) {
            Some(name) => name.as_ptr() as usize,
            None => usize::from(ordinal),
        },
        Field::Text(at) => at,
        Field::None => return failed(ERROR_INVALID_DATA).ok_or(None),
    };
    let title = match item.title {
        Field::Text(at) => at,
        _ => 0,
    };
    let control = window::create_or_missing(&Creation {
        ex_style: item.ex_style
            | WS_EX_NOPARENTNOTIFY
            | if request.ansi {
                window::ANSI_CREATOR
            } else {
                0
            },
        class,
        name: title,
        style: item.style,
        x: mul_div(item.x, ux, 4),
        y: mul_div(item.y, uy, 8),
        cx: mul_div(item.cx, ux, 4),
        cy: mul_div(item.cy, uy, 8),
        parent: dialog,
        menu: item.id as usize,
        instance: request.instance,
        param: item.data,
        version: window::EXPECTED_VERSION,
    })?;
    // A Static icon's title is the number of its icon resource.
    let static_class = matches!(item.class, Field::Ordinal(0x82));
    match item.title {
        Field::Ordinal(id) if item.style & SS_TYPEMASK == SS_ICON => {
            // SAFETY: a number in a pointer's place.
            let icon =
                unsafe { crate::icon::load_icon_w(request.instance, id as usize as *const u16) };
            if icon != 0 {
                let _ = message::send(control, STM_SETICON, icon as u32, 0);
            }
        }
        Field::Ordinal(id) if static_class && item.style & SS_TYPEMASK == SS_BITMAP => {
            request.call.unhandled(format_args!(
                "the dialog's control {} names bitmap resource {id}: SS_BITMAP statics' bitmaps \
                 are not yet loaded",
                item.id
            ));
        }
        Field::Text(_) if static_class && item.style & SS_TYPEMASK == SS_ICON => {
            request.call.unhandled(format_args!(
                "the dialog's control {} names its icon by name: icons named by a string are not \
                 yet loaded for an SS_ICON static",
                item.id
            ));
        }
        _ => {}
    }
    Ok(control)
}

#[cfg(test)]
mod tests {

    use super::*;
    use crate::dialog::testkit::*;

    /// A control of a system class F2K does not register yet fails the dialog, and the call's line
    /// says which control, of which class, and why.
    #[test]
    fn a_missing_control_class_fails_the_dialog_with_its_line() {
        use crate::imports::host::DEBUG_PRINTS;
        // The test's own dialog class (the system classes are registered once per process, in
        // another test thread's host window manager).
        let class_name = register_plain_class("F2KDlgTest", DLGWINDOWEXTRA);
        let mut words: std::vec::Vec<u16> = std::vec::Vec::new();
        // DIALOG: WS_POPUP, no font, menu or title, the class above; one MDIClient control (a
        // class F2K lacks, by name), id 7.
        dword(&mut words, WS_POPUP);
        dword(&mut words, 0);
        words.extend([1, 0, 0, 100, 50, 0]);
        words.extend_from_slice(&class_name);
        words.push(0);
        if words.len() % 2 != 0 {
            words.push(0);
        }
        dword(&mut words, WS_CHILD | WS_VISIBLE);
        dword(&mut words, 0);
        words.extend([0, 0, 50, 14, 7]);
        words.extend("MDIClient\0".encode_utf16());
        words.extend([0, 0]);
        // DWORD-aligned, as a template is.
        let template: std::vec::Vec<u32> = words
            .chunks(2)
            .map(|pair| u32::from(pair[0]) | u32::from(*pair.get(1).unwrap_or(&0)) << 16)
            .collect();
        DEBUG_PRINTS.with(|prints| prints.borrow_mut().clear());
        // SAFETY: the template above, whole.
        let dialog =
            unsafe { create_dialog_indirect_param_w(0x40_0000, template.as_ptr().cast(), 0, 0, 0) };
        assert_eq!(dialog, 0);
        let printed = DEBUG_PRINTS.with(|prints| prints.borrow().clone());
        let expected = std::format!(
            "stub user32.CreateDialogIndirectParamW(hInstance=0x400000, lpTemplate=0x{:08X}, \
             hWndParent=0, lpDialogFunc=NULL, dwInitParam=0): the dialog's control 7 of class \
             MDIClient could not be made, so the dialog fails: the MDIClient class is not yet \
             implemented\n",
            template.as_ptr() as usize
        );
        assert_eq!(printed, [expected]);
    }

    /// A template coordinate of 0x8000 is CW_USEDEFAULT and goes to the creation unconverted
    /// (converted, the dialog would land tens of thousands of pixels out). With both default, y
    /// keeps the second marker word.
    #[test]
    fn a_template_default_place_goes_to_the_creation_as_cw_usedefault() {
        use crate::class::SYSTEM_CLASSES_WANTED;
        use crate::imports::host::wm;
        SYSTEM_CLASSES_WANTED.with(|wanted| wanted.set(true));
        let mut words: std::vec::Vec<u16> = std::vec::Vec::new();
        // DIALOG: WS_POPUP, no menu, the dialog class (#32770), no title, no controls; placed at
        // 0x8000, 0x8000 (both CW_USEDEFAULT), 100x50 dialog units.
        dword(&mut words, WS_POPUP);
        dword(&mut words, 0);
        words.extend([0, 0x8000, 0x8000, 100, 50, 0, 0xFFFF, 0x8002, 0]);
        // DWORD-aligned, as a template is.
        let template: std::vec::Vec<u32> = words
            .chunks(2)
            .map(|pair| u32::from(pair[0]) | u32::from(*pair.get(1).unwrap_or(&0)) << 16)
            .collect();
        // SAFETY: the template above, whole.
        let dialog =
            unsafe { create_dialog_indirect_param_w(0x40_0000, template.as_ptr().cast(), 0, 0, 0) };
        assert_ne!(dialog, 0);
        let rect = wm(|wm| {
            wm.windows
                .iter()
                .find(|w| w.handle as usize == dialog)
                .unwrap()
                .rect
        });
        // CW_USEDEFAULT's x reaches the creation as i32::MIN, which the host places at the origin
        // (as the kernel does, at the cascade); converted from dialog units it would be
        // 0x8000 * 8 / 4 = 65536 pixels out.
        assert_eq!((rect.left, rect.top), (0, 0));
    }

    /// With DS_NOFAILCREATE, a control whose class F2K lacks is left out (its line says so) and
    /// the dialog is made with the others.
    #[test]
    fn a_no_fail_dialog_is_made_without_its_missing_control() {
        use crate::imports::host::DEBUG_PRINTS;
        crate::class::SYSTEM_CLASSES_WANTED.with(|wanted| wanted.set(true));
        // An MDIClient (a class F2K lacks, by name: the class 0 below), then a Button (0x80).
        let template = button_template(
            WS_POPUP | DS_NOFAILCREATE,
            &[
                (WS_CHILD | WS_VISIBLE, 1, 0),
                (WS_CHILD | WS_VISIBLE, 2, 0x80),
            ],
        );
        DEBUG_PRINTS.with(|prints| prints.borrow_mut().clear());
        // SAFETY: the template above, whole.
        let dialog =
            unsafe { create_dialog_indirect_param_w(0x40_0000, template.as_ptr().cast(), 0, 0, 0) };
        assert_ne!(dialog, 0);
        assert_eq!(child_by_id(dialog, 1), 0);
        assert_ne!(child_by_id(dialog, 2), 0);
        let printed = DEBUG_PRINTS.with(|prints| prints.borrow().clone());
        assert!(
            printed.iter().any(|line| {
                line.contains(
                "the dialog's control 1 of class MDIClient could not be made, so the dialog is made \
                 without it (DS_NOFAILCREATE)"
            )
            }),
            "{printed:?}"
        );
    }

    /// More dialogs than the old fixed table held (64): each one's WM_DESTROY and WM_NCDESTROY
    /// reach its procedure after the window is gone (as another thread's window's do), the record
    /// found by handle, and none left after.
    #[test]
    fn more_dialogs_than_a_fixed_table_held() {
        use std::cell::RefCell;
        std::thread_local! {
            static HEARD: RefCell<std::vec::Vec<(usize, u32)>> =
                const { RefCell::new(std::vec::Vec::new()) };
        }
        fn heard(window: u32, message: u32, _wparam: u32, _lparam: i32) -> i32 {
            if matches!(message, WM_DESTROY | WM_NCDESTROY) {
                HEARD.with(|heard| heard.borrow_mut().push((window as usize, message)));
            }
            0
        }
        crate::class::SYSTEM_CLASSES_WANTED.with(|wanted| wanted.set(true));
        let proc = crate::imports::host::procedure(heard) as usize;
        let template = button_template(WS_POPUP, &[]);
        let make = || {
            // SAFETY: the template above, whole.
            unsafe {
                create_dialog_indirect_param_w(0x40_0000, template.as_ptr().cast(), 0, proc, 0)
            }
        };
        let records = kept::count();
        let dialogs: std::vec::Vec<usize> = (0..100).map(|_| make()).collect();
        assert!(dialogs.iter().all(|&dialog| dialog != 0));
        assert_eq!(kept::count(), records + 100);
        assert_eq!(kept::procedure(dialogs[99]), Some((proc as u32, false)));
        for &dialog in &dialogs {
            assert_eq!(window::destroy_window(dialog), 1);
        }
        let expected: std::vec::Vec<(usize, u32)> = dialogs
            .iter()
            .flat_map(|&dialog| [(dialog, WM_DESTROY), (dialog, WM_NCDESTROY)])
            .collect();
        assert_eq!(HEARD.with(|heard| heard.borrow().clone()), expected);
        assert_eq!(kept::count(), records);
        assert_eq!(kept::procedure(dialogs[99]), None);
        // The emptied table takes as many again.
        let again: std::vec::Vec<usize> = (0..100).map(|_| make()).collect();
        assert_eq!(kept::count(), records + 100);
        for &dialog in &again {
            window::destroy_window(dialog);
        }
        assert_eq!(kept::count(), records);
    }
}
