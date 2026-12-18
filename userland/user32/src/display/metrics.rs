//! The system metrics (GetSystemMetrics) and parameters (SystemParametersInfo): the screen and the
//! work area from win32k's display services, the mouse's metrics from the window manager (which
//! knows whether a mouse is present, and whether its buttons are swapped), Windows 2000's standard
//! scheme's constants for the rest; and SystemParametersInfo's SPI_GETWORKAREA and SPI_SETWORKAREA,
//! SPI_GETKEYBOARDCUES, SPI_GETDRAGFULLWINDOWS, SPI_GETGRADIENTCAPTIONS and the mouse's hover
//! (SPI_GETMOUSEHOVERTIME, SPI_GETMOUSEHOVERWIDTH, SPI_GETMOUSEHOVERHEIGHT).

use rtl::display::{
    SM_CMONITORS,
    SM_CMOUSEBUTTONS,
    SM_CXFULLSCREEN,
    SM_CXMAXTRACK,
    SM_CXSCREEN,
    SM_CXVIRTUALSCREEN,
    SM_CYFULLSCREEN,
    SM_CYMAXTRACK,
    SM_CYSCREEN,
    SM_CYVIRTUALSCREEN,
    SM_MOUSEPRESENT,
    SM_MOUSEWHEELPRESENT,
    SM_SWAPBUTTON,
    SPI_GETWORKAREA,
    SPI_SETWORKAREA,
};
use rtl::gdi::Rect;
use rtl::nonclient;
use rtl::user::ONE_PARAM_GET_SYSTEM_METRICS;

use super::{monitors, primary};
use crate::imports;

/// SM_CXMAXTRACK and SM_CYMAXTRACK past the virtual screen's extent: a sizing border and an edge on
/// each side (Windows 2000's at 1024x768 is 1036 by 780 by this reckoning; win32k seeds
/// WM_GETMINMAXINFO's ptMaxTrackSize the same).
const MAX_TRACK_SLACK: i32 = 2 * (nonclient::FRAME + nonclient::EDGE);

/// The caption's height, SM_CYCAPTION (the guidisp capture's).
const CAPTION: i32 = nonclient::CAPTION;

/// The metrics that are constants of Windows 2000's standard scheme at 96 dpi, by index:
/// SM_CXVSCROLL to SM_CYMENU, SM_CYVSCROLL to SM_DEBUG, the frame and the caption buttons, the
/// edge, the smallest window, the small icon and caption, the menu buttons, the check mark, the
/// double-click and drag rectangles, the virtual screen's origin and SM_SAMEDISPLAYFORMAT. The
/// non-client ones are rtl::nonclient's, the frame win32k and the default window procedure draw.
const METRICS: [(i32, i32); 46] = [
    (2, nonclient::SCROLL),      // SM_CXVSCROLL
    (3, nonclient::SCROLL),      // SM_CYHSCROLL
    (4, CAPTION),                // SM_CYCAPTION
    (5, nonclient::BORDER),      // SM_CXBORDER
    (6, nonclient::BORDER),      // SM_CYBORDER
    (7, nonclient::DLG_FRAME),   // SM_CXDLGFRAME
    (8, nonclient::DLG_FRAME),   // SM_CYDLGFRAME
    (28, nonclient::MIN_X),      // SM_CXMIN
    (29, nonclient::MIN_Y),      // SM_CYMIN
    (30, nonclient::SIZE),       // SM_CXSIZE
    (31, nonclient::SIZE),       // SM_CYSIZE
    (34, nonclient::MIN_X),      // SM_CXMINTRACK
    (35, nonclient::MIN_Y),      // SM_CYMINTRACK
    (49, nonclient::SM_ICON),    // SM_CXSMICON
    (50, nonclient::SM_ICON),    // SM_CYSMICON
    (51, nonclient::SM_CAPTION), // SM_CYSMCAPTION
    (52, nonclient::SM_SIZE_X),  // SM_CXSMSIZE
    (53, nonclient::SM_SIZE_Y),  // SM_CYSMSIZE
    (54, nonclient::MENU_SIZE),  // SM_CXMENUSIZE
    (55, nonclient::MENU_SIZE),  // SM_CYMENUSIZE
    (71, nonclient::MENU_CHECK), // SM_CXMENUCHECK
    (72, nonclient::MENU_CHECK), // SM_CYMENUCHECK
    (9, 16),                     // SM_CYVTHUMB
    (10, 16),                    // SM_CXHTHUMB
    (11, 32),                    // SM_CXICON
    (12, 32),                    // SM_CYICON
    (13, 32),                    // SM_CXCURSOR
    (14, 32),                    // SM_CYCURSOR
    (15, nonclient::MENU),       // SM_CYMENU
    (18, 0),                     // SM_CYKANJIWINDOW
    (20, 16),                    // SM_CYVSCROLL
    (21, 16),                    // SM_CXHSCROLL
    (22, 0),                     // SM_DEBUG
    (36, 4),                     // SM_CXDOUBLECLK
    (37, 4),                     // SM_CYDOUBLECLK
    (68, 4),                     // SM_CXDRAG
    (69, 4),                     // SM_CYDRAG
    (32, nonclient::FRAME),      // SM_CXFRAME
    (33, nonclient::FRAME),      // SM_CYFRAME
    (45, nonclient::EDGE),       // SM_CXEDGE
    (46, nonclient::EDGE),       // SM_CYEDGE
    (67, 0),                     // SM_CLEANBOOT
    (76, 0),                     // SM_XVIRTUALSCREEN
    (77, 0),                     // SM_YVIRTUALSCREEN
    (81, 1),                     // SM_SAMEDISPLAYFORMAT
    (42, 0),                     // SM_DBCSENABLED
];

/// The primary monitor's work area, SPI_GETWORKAREA's (the screen's should the kernel not answer).
pub fn work_area() -> Rect {
    let mut work = Rect::default();
    imports::system_parameters_info(SPI_GETWORKAREA, 0, &raw mut work as usize, 0).map_or_else(
        |_| primary().map_or(Rect::default(), |(_, rect)| rect),
        |()| work,
    )
}

/// The metric `index`: the screen's (the primary monitor's rectangle), the work area's, the
/// monitors' count, the largest tracking size (the screen's, [`MAX_TRACK_SLACK`] wider and
/// taller), the mouse's ([`mouse_metric`]), or a constant ([`METRICS`]); none for an index outside
/// the served set.
fn metric(index: i32) -> Option<i32> {
    let screen = || primary().map_or(Rect::default(), |(_, rect)| rect);
    let work = work_area;
    let width = |rect: Rect| rect.right - rect.left;
    let height = |rect: Rect| rect.bottom - rect.top;
    Some(match index {
        SM_CXSCREEN | SM_CXVIRTUALSCREEN => width(screen()),
        SM_CYSCREEN | SM_CYVIRTUALSCREEN => height(screen()),
        SM_CXFULLSCREEN => width(work()),
        SM_CYFULLSCREEN => height(work()) - CAPTION,
        SM_CMONITORS => monitors(0).1 as i32,
        SM_CXMAXTRACK => width(screen()) + MAX_TRACK_SLACK,
        SM_CYMAXTRACK => height(screen()) + MAX_TRACK_SLACK,
        SM_MOUSEPRESENT | SM_CMOUSEBUTTONS | SM_MOUSEWHEELPRESENT | SM_SWAPBUTTON => {
            mouse_metric(index)
        }
        _ => METRICS.iter().find(|(i, _)| *i == index)?.1,
    })
}

/// The mouse's metric `index`, as the window manager answers it (Windows 2000's win32k keeps them
/// in the shared server information user32 reads): SM_MOUSEPRESENT 1, SM_CMOUSEBUTTONS the mouse's
/// buttons and SM_MOUSEWHEELPRESENT 1 for a wheel mouse when the system has a mouse, 0 each
/// without one; SM_SWAPBUTTON 1 while SwapMouseButton has swapped the buttons; 0 should the kernel
/// not answer.
fn mouse_metric(index: i32) -> i32 {
    imports::call_one_param(index as u32, ONE_PARAM_GET_SYSTEM_METRICS)
        .map_or(0, |metric| metric as i32)
}

/// The metric `index` as GetSystemMetrics answers it, 0 for one outside the served set (user32's
/// own reads: DragDetect's rectangle).
pub fn system_metric(index: i32) -> i32 {
    metric(index).unwrap_or(0)
}

/// GetSystemMetrics: the metric; an index outside the served set goes to the stub routine (0).
#[unsafe(export_name = "f2k_export_GetSystemMetrics")]
pub extern "system" fn get_system_metrics(index: i32) -> i32 {
    metric(index).unwrap_or_else(|| {
        // SAFETY: the argument as GetSystemMetrics' kind reads it: no memory.
        unsafe {
            crate::stub::stubbed(
                &crate::spec::GetSystemMetrics,
                "the metric is not served yet",
                &[index as u32 as u64],
            ) as i32
        }
    })
}

/// SPI_GETKEYBOARDCUES (SPI_GETMENUUNDERLINES): whether the menus' access keys are underlined
/// before the keyboard is used, a BOOL into pvParam.
pub const SPI_GETKEYBOARDCUES: u32 = 0x100A;

/// SPI_GETKEYBOARDCUES's answer: FALSE, Windows 2000's default (menus `cues`); F2K keeps no setting
/// of it.
pub fn keyboard_cues() -> bool {
    false
}

/// SPI_GETGRADIENTCAPTIONS: whether captions are drawn as gradients, a BOOL into pvParam.
pub const SPI_GETGRADIENTCAPTIONS: u32 = 0x1008;

/// SPI_GETGRADIENTCAPTIONS's answer: TRUE, Windows 2000's default (the drawhelp capture's caption
/// block), as the frame draws its captions ([`crate::nonclient`]); F2K keeps no setting of it.
pub fn gradient_captions() -> bool {
    true
}

/// SPI_GETDRAGFULLWINDOWS: whether a window moved or sized by the mouse shows its contents as it
/// goes, a BOOL into pvParam.
pub const SPI_GETDRAGFULLWINDOWS: u32 = 0x0026;

/// SPI_GETDRAGFULLWINDOWS's answer: TRUE, predicted as Windows 2000's default (the mouse plan's
/// decision 6; the ncmouse fixture's capture settles it); the move and size loop
/// ([`crate::movesize`]) always shows the contents, F2K keeping no setting of it.
pub fn drag_full_windows() -> bool {
    true
}

/// SPI_GETMOUSEHOVERWIDTH, SPI_GETMOUSEHOVERHEIGHT and SPI_GETMOUSEHOVERTIME: the hover
/// rectangle's sides and the hover time (TrackMouseEvent's HOVER_DEFAULT), each a UINT into
/// pvParam; Windows 2000's defaults, 4, 4 and 400 ms, which F2K keeps no setting of (win32k's
/// tracking uses the same: kernel/src/win32k/mouse/track.rs).
pub const SPI_GETMOUSEHOVERWIDTH: u32 = 0x0062;
pub const SPI_GETMOUSEHOVERHEIGHT: u32 = 0x0064;
pub const SPI_GETMOUSEHOVERTIME: u32 = 0x0066;

/// The hover's parameter `action`'s value: see [`SPI_GETMOUSEHOVERTIME`].
fn hover_parameter(action: u32) -> Option<u32> {
    match action {
        SPI_GETMOUSEHOVERWIDTH | SPI_GETMOUSEHOVERHEIGHT => Some(4),
        SPI_GETMOUSEHOVERTIME => Some(400),
        _ => None,
    }
}

/// SystemParametersInfo's core: SPI_GETWORKAREA from the kernel (TRUE, or FALSE with the last
/// error); SPI_SETWORKAREA ([`set_work_area`]); SPI_GETKEYBOARDCUES [`keyboard_cues`],
/// SPI_GETDRAGFULLWINDOWS [`drag_full_windows`] and SPI_GETGRADIENTCAPTIONS
/// [`gradient_captions`] into pvParam's BOOL, the hover's parameters ([`hover_parameter`]) into
/// its UINT (TRUE); another action to the stub routine.
///
/// # Safety
///
/// `param` is the action's pvParam, as for the platform's: for SPI_GETKEYBOARDCUES,
/// SPI_GETDRAGFULLWINDOWS, SPI_GETGRADIENTCAPTIONS and the hover's, the caller's BOOL or UINT, or
/// null.
unsafe fn parameters(
    entry: &rtl::stub::Entry,
    action: u32,
    ui_param: u32,
    param: usize,
    win_ini: u32,
) -> u32 {
    let value = match action {
        SPI_GETKEYBOARDCUES => Some(keyboard_cues() as u32),
        SPI_GETDRAGFULLWINDOWS => Some(drag_full_windows() as u32),
        SPI_GETGRADIENTCAPTIONS => Some(gradient_captions() as u32),
        _ => hover_parameter(action),
    };
    if let (Some(value), true) = (value, param != 0) {
        // SAFETY: SPI_GETKEYBOARDCUES's, SPI_GETDRAGFULLWINDOWS's, SPI_GETGRADIENTCAPTIONS's and
        // the hover's pvParam: the caller's BOOL or UINT.
        unsafe { crate::Out::new(param as *mut u32) }.set(value);
        return 1;
    }
    match action {
        SPI_GETWORKAREA => crate::failed_with(
            imports::system_parameters_info(action, ui_param, param, win_ini),
            imports::dos_error,
        )
        .is_some() as u32,
        SPI_SETWORKAREA => set_work_area(action, ui_param, param, win_ini),
        _ => {
            let args = [
                u64::from(action),
                u64::from(ui_param),
                param as u64,
                u64::from(win_ini),
            ];
            // SAFETY: the arguments as the export's kinds read them: the parameter is an address,
            // not read.
            unsafe {
                crate::stub::stubbed(
                    entry,
                    "SPI_GETWORKAREA and SPI_SETWORKAREA alone are served",
                    &args,
                )
            }
        }
    }
}

/// SPI_SETWORKAREA's body: the kernel's answer mapped to the call's return and last error — the
/// set made, TRUE; a rect empty or not fully inside its monitor, FALSE with
/// ERROR_INVALID_PARAMETER; a null or unreadable rect pointer, FALSE with ERROR_NOACCESS (the
/// kernel's probe of it); a reversed rect, FALSE with the last error left as it was — the refusal
/// carries no error of its own (STATUS_UNSUCCESSFUL).
fn set_work_area(action: u32, ui_param: u32, param: usize, win_ini: u32) -> u32 {
    match imports::system_parameters_info(action, ui_param, param, win_ini) {
        Ok(()) => 1,
        Err(status) if status.0 == rtl::status::STATUS_UNSUCCESSFUL => 0,
        Err(status) => {
            imports::set_last_error(imports::dos_error(status));
            0
        }
    }
}

/// SystemParametersInfoW: SPI_GETWORKAREA, the primary monitor's work area into pvParam's RECT.
///
/// # Safety
///
/// `param` is the action's pvParam, as for the platform's.
#[unsafe(export_name = "f2k_export_SystemParametersInfoW")]
pub unsafe extern "system" fn system_parameters_info_w(
    action: u32,
    ui_param: u32,
    param: usize,
    win_ini: u32,
) -> u32 {
    let entry = &crate::spec::SystemParametersInfoW;
    // SAFETY: the caller's contract.
    unsafe { parameters(entry, action, ui_param, param, win_ini) }
}

/// SystemParametersInfoA: SystemParametersInfoW's (SPI_GETWORKAREA carries no text).
///
/// # Safety
///
/// As [`system_parameters_info_w`].
#[unsafe(export_name = "f2k_export_SystemParametersInfoA")]
pub unsafe extern "system" fn system_parameters_info_a(
    action: u32,
    ui_param: u32,
    param: usize,
    win_ini: u32,
) -> u32 {
    let entry = &crate::spec::SystemParametersInfoA;
    // SAFETY: the caller's contract.
    unsafe { parameters(entry, action, ui_param, param, win_ini) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::imports::host::LAST_ERROR;

    /// SPI_SETWORKAREA through A and W: a valid inset rect set and read back; a reversed rect
    /// refused with the last error untouched; an outside rect refused with ERROR_INVALID_PARAMETER;
    /// a null rect with ERROR_NOACCESS; the uiParam and fWinIni variants accepted; the refusals
    /// leaving the work area unchanged and the original restored.
    ///
    /// Pins: user32.SystemParametersInfoA, user32.SystemParametersInfoW
    #[test]
    fn the_work_area_set() {
        let inset = Rect {
            left: 0,
            top: 0,
            right: 640,
            bottom: 440,
        };
        let original = crate::imports::host::SCREEN;
        let mut work = Rect::default();
        let address = &raw mut work as usize;
        // A and W set the inset rect and read it back equal.
        unsafe {
            assert_eq!(
                system_parameters_info_a(SPI_SETWORKAREA, 0, &raw const inset as usize, 0),
                1
            );
            assert_eq!(system_parameters_info_w(SPI_GETWORKAREA, 0, address, 0), 1);
        }
        assert_eq!(work, inset);
        // A reversed rect: refused, the last error untouched.
        LAST_ERROR.with(|error| error.set(0xF2F2_F2F2));
        let reversed = Rect {
            left: 100,
            top: 0,
            right: 50,
            bottom: 480,
        };
        unsafe {
            assert_eq!(
                system_parameters_info_a(SPI_SETWORKAREA, 0, &raw const reversed as usize, 0),
                0
            );
        }
        assert_eq!(LAST_ERROR.with(|error| error.get()), 0xF2F2_F2F2);
        // A rect partly outside the screen: ERROR_INVALID_PARAMETER.
        let outside = Rect {
            left: -10,
            top: 0,
            right: 640,
            bottom: 480,
        };
        unsafe {
            assert_eq!(
                system_parameters_info_a(SPI_SETWORKAREA, 0, &raw const outside as usize, 0),
                0
            );
        }
        assert_eq!(
            LAST_ERROR.with(|error| error.get()),
            rtl::winerror::ERROR_INVALID_PARAMETER
        );
        // A null rect: ERROR_NOACCESS.
        unsafe {
            assert_eq!(system_parameters_info_a(SPI_SETWORKAREA, 0, 0, 0), 0);
        }
        assert_eq!(
            LAST_ERROR.with(|error| error.get()),
            rtl::winerror::ERROR_NOACCESS
        );
        // The uiParam and fWinIni variants accepted, each read back equal.
        unsafe {
            assert_eq!(
                system_parameters_info_a(SPI_SETWORKAREA, 1, &raw const inset as usize, 0),
                1
            );
            assert_eq!(
                system_parameters_info_a(SPI_SETWORKAREA, 0, &raw const inset as usize, 0x2),
                1
            );
            assert_eq!(system_parameters_info_w(SPI_GETWORKAREA, 0, address, 0), 1);
        }
        assert_eq!(work, inset, "the refusals left the work area unchanged");
        // The original restored and read back equal.
        unsafe {
            assert_eq!(
                system_parameters_info_a(SPI_SETWORKAREA, 0, &raw const original as usize, 0),
                1
            );
            assert_eq!(system_parameters_info_w(SPI_GETWORKAREA, 0, address, 0), 1);
        }
        assert_eq!(work, original);
    }

    /// The metrics: the screen's and the work area's from the services, the scheme's constants;
    /// an index outside the served set is the stub routine's 0.
    ///
    /// Pins: user32.GetSystemMetrics, user32.SystemParametersInfoA, user32.SystemParametersInfoW
    #[test]
    fn metrics_and_parameters() {
        assert_eq!(get_system_metrics(0), 640);
        assert_eq!(get_system_metrics(1), 480);
        assert_eq!(get_system_metrics(4), 19);
        assert_eq!(get_system_metrics(32), 4);
        // No mouse on the host: SM_MOUSEPRESENT, SM_CMOUSEBUTTONS, SM_MOUSEWHEELPRESENT.
        assert_eq!(get_system_metrics(19), 0);
        assert_eq!(get_system_metrics(43), 0);
        assert_eq!(get_system_metrics(75), 0);
        assert_eq!(get_system_metrics(17), 480 - 19);
        assert_eq!(get_system_metrics(80), 1);
        // SM_CXMAXTRACK and SM_CYMAXTRACK: the screen with a border and an edge each side.
        assert_eq!(get_system_metrics(59), 652);
        assert_eq!(get_system_metrics(60), 492);
        assert_eq!(get_system_metrics(1000), 0);
        assert_eq!(
            LAST_ERROR.with(|error| error.get()),
            rtl::winerror::ERROR_CALL_NOT_IMPLEMENTED
        );
        let mut work = Rect::default();
        let address = &raw mut work as usize;
        // SAFETY: the exports, on a local RECT, then a local BOOL.
        let parameters =
            |action, address| unsafe { system_parameters_info_w(action, 0, address, 0) };
        // SAFETY: as above.
        assert_eq!(
            unsafe { system_parameters_info_a(SPI_GETWORKAREA, 0, address, 0) },
            1
        );
        assert_eq!(work, crate::imports::host::SCREEN);
        assert_eq!(parameters(SPI_GETWORKAREA, address), 1);
        assert_eq!(parameters(0x1234, address), 0);
        // SPI_GETKEYBOARDCUES: FALSE, the call TRUE (menus `cues`).
        let mut cues = 7u32;
        assert_eq!(parameters(SPI_GETKEYBOARDCUES, &raw mut cues as usize), 1);
        assert_eq!(cues, 0);
        // SPI_GETDRAGFULLWINDOWS: TRUE (predicted: ncmouse `params`).
        let mut full = 7u32;
        assert_eq!(
            parameters(SPI_GETDRAGFULLWINDOWS, &raw mut full as usize),
            1
        );
        assert_eq!(full, 1);
    }
}
