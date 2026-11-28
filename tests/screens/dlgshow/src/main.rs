//! dlgshow.exe: a dialog of user32's dialog manager, made from a template in memory
//! (CreateDialogIndirectParamW) and driven by the keyboard through its own message loop and
//! IsDialogMessageW. It prints a line once the dialog shows, one for each key-down the dialog
//! takes (the key and the focus after it), one for each command its procedure receives, and its
//! end (src/lib.rs lays the lines out); OK and Cancel end it.

#![no_std]
#![no_main]

use dlgshow::*;
use exe::winuser::{PM_NOREMOVE, WM_CLOSE, WM_COMMAND, WM_INITDIALOG, WM_KEYDOWN};

exe::entry!(main);

/// The calls dlgshow makes, as user32 exports them: the shared ones, and its own.
mod ffi {
    pub use common::ffi::*;

    // The `safe` calls take handles and numbers only (see common::ffi).
    #[link(name = "user32", kind = "raw-dylib", import_name_type = "undecorated")]
    unsafe extern "system" {
        pub fn CreateDialogIndirectParamW(
            instance: usize,
            template: *const u16,
            owner: usize,
            proc: extern "system" fn(usize, u32, usize, isize) -> isize,
            param: isize,
        ) -> usize;
        pub fn IsDialogMessageW(dialog: usize, msg: *const Msg) -> i32;
        pub safe fn GetFocus() -> usize;
        pub safe fn GetDlgCtrlID(window: usize) -> i32;
        pub safe fn CheckRadioButton(dialog: usize, first: i32, last: i32, check: i32) -> i32;
        pub safe fn IsDlgButtonChecked(dialog: usize, id: i32) -> u32;
    }
}

/// The control with the focus.
fn focus() -> Focus {
    let window = ffi::GetFocus();
    Focus((window != 0).then(|| ffi::GetDlgCtrlID(window)))
}

/// The dialog's procedure: Standard checked at WM_INITDIALOG (the focus to the first tab stop,
/// OK); each command printed; OK and Cancel print the end and end the loop (the window is
/// destroyed after it).
extern "system" fn procedure(dialog: usize, message: u32, wparam: usize, _lparam: isize) -> isize {
    match message {
        WM_INITDIALOG => {
            ffi::CheckRadioButton(
                dialog,
                ID_STANDARD.into(),
                ID_SCIENTIFIC.into(),
                ID_STANDARD.into(),
            );
            1
        }
        WM_COMMAND => {
            let (id, code) = (wparam as u32 & 0xFFFF, wparam as u32 >> 16);
            let _ = exe::stdout().print(format_args!("{}\r\n", CommandLine { id, code }));
            if id == u32::from(ID_OK) || id == u32::from(ID_CANCEL) {
                let keep = ffi::IsDlgButtonChecked(dialog, ID_KEEP.into());
                let scientific = ffi::IsDlgButtonChecked(dialog, ID_SCIENTIFIC.into());
                let end = EndLine {
                    ok: id == u32::from(ID_OK),
                    keep,
                    scientific,
                };
                let _ = exe::stdout().print(format_args!("{end}\r\n"));
                ffi::PostQuitMessage(0);
            }
            1
        }
        WM_CLOSE => {
            ffi::PostQuitMessage(0);
            1
        }
        _ => 0,
    }
}

/// The template's words, DWORD-aligned as a template must be.
#[repr(C, align(4))]
struct Template([u16; 512]);

fn main() -> u32 {
    let mut words = Template([0; 512]);
    if template(&mut words.0).is_none() {
        return NO_DIALOG;
    }
    let instance = common::module();
    // SAFETY: the template, DWORD-aligned, which lives for the call.
    let dialog =
        unsafe { ffi::CreateDialogIndirectParamW(instance, words.0.as_ptr(), 0, procedure, 0) };
    if dialog == 0 {
        let _ = exe::stderr().print(format_args!("dlgshow: the dialog cannot be made\r\n"));
        return NO_DIALOG;
    }
    ffi::SetForegroundWindow(dialog);
    let mut ready = false;
    let mut msg = ffi::Msg::default();
    loop {
        if !ready && ffi::PeekMessageW(&mut msg, 0, 0, 0, PM_NOREMOVE) == 0 {
            ready = true;
            let _ = exe::stdout().print(format_args!("{READY}, {}\r\n", focus()));
        }
        if ffi::GetMessageW(&mut msg, 0, 0, 0) <= 0 {
            break;
        }
        // SAFETY: the message GetMessageW handed over.
        if unsafe { ffi::IsDialogMessageW(dialog, &raw const msg) } == 0 {
            ffi::TranslateMessage(&msg);
            // SAFETY: as above.
            unsafe { ffi::DispatchMessageW(&raw const msg) };
        } else if msg.message == WM_KEYDOWN {
            let line = KeyLine {
                key: msg.wparam as u32,
                focus: focus(),
            };
            let _ = exe::stdout().print(format_args!("{line}\r\n"));
        }
    }
    ffi::DestroyWindow(dialog);
    0
}
