//! win32k's display services, and the monitor callbacks they answer.

use rtl::display::DevModeW;
use rtl::gdi::Rect;
use rtl::status::{checked, written, NtStatus};

use super::raw;

/// NtUserChangeDisplaySettings: the display change ChangeDisplaySettingsExW asks for (the
/// display's NUL-terminated name, null for the primary one; the DEVMODEW, null for the default
/// mode; the reserved window and parameter; the CDS_ flags), answered with its DISP_CHANGE code.
/// The two addresses (zero for none) go to the kernel unread (a bad one fails the change).
pub fn change_display_settings(
    device: usize,
    dev_mode: usize,
    window: usize,
    flags: u32,
    param: usize,
) -> i32 {
    // SAFETY: the kernel only reads the name and the DEVMODEW, through its fault-tolerant copies,
    // before the call returns; it writes no memory.
    unsafe {
        raw::NtUserChangeDisplaySettings(
            device as *const u16,
            dev_mode as *const DevModeW,
            window,
            flags,
            param,
        )
    }
}

// --- win32k: the display

/// NtUserEnumDisplaySettings: mode `mode` of the display named at `device` (zero: the primary
/// one), described into the DEVMODEW at `dev_mode` in win32k's own version (dmSize 188, whatever
/// the caller's; a dmSize short of that refused).
pub fn enum_display_settings(
    device: usize,
    mode: u32,
    dev_mode: usize,
    flags: u32,
) -> Result<(), NtStatus> {
    // SAFETY: the kernel reads the name and reads and writes the structure through its
    // fault-tolerant copies.
    checked(unsafe { raw::NtUserEnumDisplaySettings(device, mode, dev_mode, flags) })
}

/// NtUserEnumDisplayDevices: device `number` under the one named at `device` (zero: the
/// adapters), into the DISPLAY_DEVICEW at `out` as far as its cb goes.
pub fn enum_display_devices(
    device: usize,
    number: u32,
    out: usize,
    flags: u32,
) -> Result<(), NtStatus> {
    // SAFETY: the kernel reads the name and reads and writes the structure through its
    // fault-tolerant copies.
    checked(unsafe { raw::NtUserEnumDisplayDevices(device, number, out, flags) })
}

/// NtUserEnumDisplayMonitors: the monitors the DC `dc` (zero: none) and the RECT at `clip` (zero:
/// none) meet, their handles and rectangles into the arrays (as many as both hold): how many there
/// are.
pub fn enum_display_monitors(
    dc: usize,
    clip: usize,
    monitors: &mut [u32],
    rects: &mut [Rect],
) -> Result<u32, NtStatus> {
    let count = monitors.len().min(rects.len()) as u32;
    // SAFETY: the kernel reads the clipping rectangle through its fault-tolerant copies, and
    // writes at most `count` entries of the local arrays and the count into the local.
    written(|found| unsafe {
        raw::NtUserEnumDisplayMonitors(
            dc,
            clip,
            monitors.as_mut_ptr(),
            rects.as_mut_ptr(),
            count,
            found,
        )
    })
}

/// The MonitorEnumProc `proc` the program handed EnumDisplayMonitors, called with a monitor: its
/// answer (zero stops the enumeration).
pub fn call_monitor_procedure(proc: u32, monitor: u32, dc: usize, rect: &Rect, data: usize) -> u32 {
    // SAFETY: `proc` is the program's own callback, handed to EnumDisplayMonitors for this; the
    // rectangle lives for the call.
    unsafe { raw::call_monitor_procedure(proc, monitor, dc, rect, data) }
}

/// NtUserSetSysColors: `count` system colors set, their indexes and COLORREFs in the arrays at
/// `indexes` and `colors`.
pub fn set_sys_colors(count: u32, indexes: usize, colors: usize) -> Result<(), NtStatus> {
    // SAFETY: the kernel reads the arrays through its fault-tolerant copies.
    checked(unsafe { raw::NtUserSetSysColors(count, indexes, colors, 0) })
}

/// NtUserSystemParametersInfo: SystemParametersInfoW's action, its answer at `param`.
pub fn system_parameters_info(
    action: u32,
    ui_param: u32,
    param: usize,
    win_ini: u32,
) -> Result<(), NtStatus> {
    // SAFETY: the kernel reads and writes the parameter through its fault-tolerant copies.
    checked(unsafe { raw::NtUserSystemParametersInfo(action, ui_param, param, win_ini) })
}
