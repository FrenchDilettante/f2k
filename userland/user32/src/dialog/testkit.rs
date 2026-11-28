//! The dialog tests' shared helpers: templates written word by word, and the dialogs they make.

use rtl::user::*;

use super::*;
use crate::message;

/// `value` as the two words of a template's DWORD, low first.
pub(super) fn dword(words: &mut std::vec::Vec<u16>, value: u32) {
    words.extend([value as u16, (value >> 16) as u16]);
}

/// Registers the test's own class `name`, whose procedure is the default window procedure's,
/// with `cb_wnd_extra` bytes of window extra: the name's units, terminated.
pub(super) fn register_plain_class(name: &str, cb_wnd_extra: i32) -> std::vec::Vec<u16> {
    use crate::class::{register_class_w, WndClass};
    fn plain(window: u32, message: u32, wparam: u32, lparam: i32) -> i32 {
        message::default_procedure(window as usize, message, wparam, lparam, false)
    }
    let class_name: std::vec::Vec<u16> = name.encode_utf16().chain([0]).collect();
    let class = WndClass {
        wnd_proc: crate::imports::host::procedure(plain) as usize,
        cb_wnd_extra,
        instance: 0x40_0000,
        class_name: class_name.as_ptr() as usize,
        ..WndClass::default()
    };
    // SAFETY: a WNDCLASSW of the test's own.
    assert_ne!(unsafe { register_class_w(&class) }, 0);
    class_name
}

/// A template of `style` with no font, menu or title, the dialog class, and the controls
/// (each its style, id and class ordinal, 0 for MDIClient by name), DWORD-aligned as a template
/// is.
pub(super) fn button_template(style: u32, controls: &[(u32, u16, u16)]) -> std::vec::Vec<u32> {
    let mut words: std::vec::Vec<u16> = std::vec::Vec::new();
    dword(&mut words, style);
    dword(&mut words, 0);
    words.extend([controls.len() as u16, 0, 0, 100, 60, 0, 0xFFFF, 0x8002, 0]);
    for &(style, id, class) in controls {
        if words.len() % 2 != 0 {
            words.push(0);
        }
        dword(&mut words, style);
        dword(&mut words, 0);
        words.extend([4, 4, 40, 14, id]);
        if class == 0 {
            // The class 0: MDIClient by name, a class F2K lacks.
            words.extend("MDIClient\0".encode_utf16());
        } else {
            words.extend([0xFFFF, class]);
        }
        words.extend([0, 0]);
    }
    words
        .chunks(2)
        .map(|pair| u32::from(pair[0]) | u32::from(*pair.get(1).unwrap_or(&0)) << 16)
        .collect()
}

/// The dialog capture's nested pair: an outer dialog (OK 1 and Gamma 3, each starting a group)
/// and a DS_CONTROL child dialog in it (Alpha 201 starting a group, Beta 202 in it), made
/// last, so at the bottom of the outer one's z-order.
pub(super) fn nested_dialogs() -> (usize, usize) {
    crate::class::SYSTEM_CLASSES_WANTED.with(|wanted| wanted.set(true));
    let control = WS_CHILD | WS_VISIBLE | WS_TABSTOP;
    let outer = button_template(
        WS_POPUP | WS_VISIBLE,
        &[(control | WS_GROUP, 1, 0x80), (control | WS_GROUP, 3, 0x80)],
    );
    let inner = button_template(
        WS_CHILD | WS_VISIBLE | DS_CONTROL,
        &[(control | WS_GROUP, 201, 0x80), (control, 202, 0x80)],
    );
    // SAFETY: the templates above, whole.
    let outer =
        unsafe { create_dialog_indirect_param_w(0x40_0000, outer.as_ptr().cast(), 0, 0, 0) };
    assert_ne!(outer, 0);
    // SAFETY: as above.
    let inner =
        unsafe { create_dialog_indirect_param_w(0x40_0000, inner.as_ptr().cast(), outer, 0, 0) };
    assert_ne!(inner, 0);
    (outer, inner)
}

/// A dialog of `count` controls of the dialog class's button kind `style`, the first starting
/// a group: its handle and its controls, in z-order.
pub(super) fn crowded_dialog(count: u16, style: u32) -> (usize, std::vec::Vec<usize>) {
    crate::class::SYSTEM_CLASSES_WANTED.with(|wanted| wanted.set(true));
    let control = WS_CHILD | WS_VISIBLE | style;
    let controls: std::vec::Vec<(u32, u16, u16)> = (1..=count)
        .map(|id| (if id == 1 { control | WS_GROUP } else { control }, id, 0x80))
        .collect();
    let template = button_template(WS_POPUP | WS_VISIBLE, &controls);
    fn nothing(_window: u32, _message: u32, _wparam: u32, _lparam: i32) -> i32 {
        0
    }
    let proc = crate::imports::host::procedure(nothing) as usize;
    // SAFETY: the template above, whole.
    let dialog =
        unsafe { create_dialog_indirect_param_w(0x40_0000, template.as_ptr().cast(), 0, proc, 0) };
    assert_ne!(dialog, 0);
    let controls: std::vec::Vec<usize> = (1..=u32::from(count))
        .map(|id| child_by_id(dialog, id))
        .collect();
    assert!(controls.iter().all(|&control| control != 0));
    (dialog, controls)
}
