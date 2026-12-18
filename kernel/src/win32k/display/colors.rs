//! The system colors and the SystemParametersInfo actions the subset serves:
//! NtUserSetSysColors (behind user32's SetSysColors) and NtUserSystemParametersInfo (behind
//! SystemParametersInfo). See the module notes ([`super`]).

use core::sync::atomic::{AtomicU32, Ordering};

use rtl::display::*;
use rtl::gdi::Rect;
use rtl::pod::Pod;

use crate::nt::call::{NtCall, NtResult, UserAddr};
use crate::status::*;

/// The system colors, by index (Windows 2000 keeps them for every desktop at once): its default
/// scheme's until SetSysColors changes them.
static SYSTEM_COLOR_TABLE: [AtomicU32; SYSTEM_COLORS] = {
    let mut colors = [const { AtomicU32::new(0) }; SYSTEM_COLORS];
    let mut index = 0;
    while index < SYSTEM_COLORS {
        colors[index] = AtomicU32::new(DEFAULT_SYSTEM_COLORS[index]);
        index += 1;
    }
    colors
};

/// The system color `index` (GetSysColor's answer); none past the table.
pub fn sys_color(index: u32) -> Option<u32> {
    SYSTEM_COLOR_TABLE
        .get(index as usize)
        .map(|color| color.load(Ordering::Relaxed))
}

/// Set the system color `index` (one [`sys_color`] has) to `color`'s RGB.
fn set_sys_color(index: u32, color: u32) {
    SYSTEM_COLOR_TABLE[index as usize].store(color & rtl::gdi::RGB_MASK, Ordering::Relaxed);
}

/// The entries SetSysColors reads from the caller at a time.
const COLOR_CHUNK: usize = 64;

/// NtUserSetSysColors(Count, Indexes, Colors, Flags): SetSysColors' arguments, `count` system
/// color indexes and as many COLORREFs. Every index is read and checked before any color changes:
/// an index past the table is STATUS_INVALID_PARAMETER, nothing changed. The flags change nothing
/// (the notification that would follow, WM_SYSCOLORCHANGE to every top-level window, comes with
/// the message queue).
pub fn set_sys_colors(
    _call: &mut NtCall,
    count: u32,
    indexes: UserAddr,
    colors: UserAddr,
    _flags: u32,
) -> NtResult {
    let mut index_chunk = [0u32; COLOR_CHUNK];
    let mut color_chunk = [0u32; COLOR_CHUNK];
    let chunks = || (0..count as usize).step_by(COLOR_CHUNK);
    for first in chunks() {
        let length = COLOR_CHUNK.min(count as usize - first);
        indexes
            .offset(4 * first as u32)
            .read(&mut index_chunk.as_bytes_mut()[..4 * length])?;
        if index_chunk[..length]
            .iter()
            .any(|&index| sys_color(index).is_none())
        {
            return Err(STATUS_INVALID_PARAMETER);
        }
    }
    for first in chunks() {
        let length = COLOR_CHUNK.min(count as usize - first);
        indexes
            .offset(4 * first as u32)
            .read(&mut index_chunk.as_bytes_mut()[..4 * length])?;
        colors
            .offset(4 * first as u32)
            .read(&mut color_chunk.as_bytes_mut()[..4 * length])?;
        for (&index, &color) in index_chunk[..length].iter().zip(&color_chunk[..length]) {
            // Checked above; the caller may have changed its array since.
            if sys_color(index).is_some() {
                set_sys_color(index, color);
            }
        }
    }
    Ok(STATUS_SUCCESS)
}

/// NtUserSystemParametersInfo(Action, UiParam, Param, WinIni): SystemParametersInfoW's
/// arguments. SPI_GETWORKAREA answers the primary monitor's work area into `param`, a RECT;
/// SPI_SETWORKAREA sets it from the RECT at `param` ([`set_work_area`]); any other action is
/// STATUS_INVALID_PARAMETER, as no other is served yet. uiParam and fWinIni change nothing
/// either way (the window repositioning and the setting-change broadcast come with later
/// slices).
pub fn system_parameters_info(
    call: &mut NtCall,
    action: u32,
    _ui_param: u32,
    param: UserAddr,
    _win_ini: u32,
) -> NtResult {
    match action {
        SPI_GETWORKAREA => {
            let area = work_area(call);
            param.cast::<Rect>().write(area)?;
            Ok(STATUS_SUCCESS)
        }
        SPI_SETWORKAREA => {
            // The rect probed from the caller first: a null or unreadable pointer faults the
            // copy (STATUS_ACCESS_VIOLATION), before any validation, as the platform's probe
            // refuses it.
            let rect = param.cast::<Rect>().read()?;
            set_work_area(call, rect)
        }
        _ => Err(STATUS_INVALID_PARAMETER),
    }
}

/// The work-area set's decision, on the monitor whose own rectangle is `screen`: the work area
/// `rect` asks for. A reversed rect (right < left or bottom < top) is refused carrying no error
/// of its own — STATUS_UNSUCCESSFUL, which user32 answers FALSE with the last error left as it
/// was; any other rect that is empty or not fully inside the monitor is STATUS_INVALID_PARAMETER;
/// otherwise the new work area.
fn work_area_set(screen: Rect, rect: Rect) -> Result<Rect, NtStatus> {
    if rect.right < rect.left || rect.bottom < rect.top {
        return Err(STATUS_UNSUCCESSFUL);
    }
    if rect.is_empty() || screen.intersect(rect) != rect {
        return Err(STATUS_INVALID_PARAMETER);
    }
    Ok(rect)
}

/// SPI_SETWORKAREA's store: the decision against the primary monitor's own rectangle, the new
/// work area stored per-monitor under the window manager's lock. What reads it — user32's
/// GetSystemMetrics, the window placement — follows it live, as the platform refreshes the
/// system metrics on the primary monitor's change.
#[cfg(target_arch = "x86")]
fn set_work_area(call: &mut NtCall, rect: Rect) -> NtResult {
    let mut manager = crate::win32k::window::lock(call.passive());
    let windows = &mut manager.windows;
    let screen = windows.monitor_rect(crate::win32k::window::PRIMARY_MONITOR);
    let area = work_area_set(screen, rect)?;
    windows.set_work_area(crate::win32k::window::PRIMARY_MONITOR, area);
    Ok(STATUS_SUCCESS)
}

// The host builds have no window manager behind a lock: the decision is pinned by the tests
// ([`work_area_set`]); the service answers it against the screen's own rectangle.

#[cfg(not(target_arch = "x86"))]
fn set_work_area(_: &mut NtCall, rect: Rect) -> NtResult {
    work_area_set(super::screen_rect(), rect).map(|_| STATUS_SUCCESS)
}

/// The primary monitor's work area, read under the window manager's lock (the caller's memory is
/// written after it).
#[cfg(target_arch = "x86")]
fn work_area(call: &mut NtCall) -> Rect {
    let area = crate::win32k::window::lock(call.passive())
        .windows
        .work_area(crate::win32k::window::PRIMARY_MONITOR);
    Rect {
        left: area.left,
        top: area.top,
        right: area.right,
        bottom: area.bottom,
    }
}

// The host builds have no window manager behind a lock and no processes: the work area is the
// screen's (the host tests drive the decisions themselves).

#[cfg(not(target_arch = "x86"))]
fn work_area(_: &mut NtCall) -> Rect {
    super::screen_rect()
}

#[cfg(test)]
mod tests {
    use super::super::testkit::{page, with_call};
    use super::*;

    /// The system colors: Windows 2000's default scheme (the guidisp capture's COLOR_WINDOW,
    /// COLOR_DESKTOP and COLOR_BTNTEXT); SetSysColors' round trip; an index past the table refuses
    /// the whole call, nothing changed.
    #[test]
    fn the_system_colors() {
        assert_eq!(sys_color(COLOR_WINDOW), Some(0xFF_FFFF));
        assert_eq!(sys_color(COLOR_DESKTOP), Some(0xA5_6E3A));
        assert_eq!(sys_color(COLOR_BTNTEXT), Some(0));
        assert_eq!(sys_color(SYSTEM_COLORS as u32), None);

        let (_page, _installed) = page();
        let indexes = UserAddr(0x1000);
        let colors = UserAddr(0x1800);
        let set = |index: u32, color: u32| {
            indexes.cast::<u32>().write(index).unwrap();
            colors.cast::<u32>().write(color).unwrap();
            with_call(|call| set_sys_colors(call, 1, indexes, colors, 0))
        };
        // COLOR_BTNTEXT, which no other test reads, round-trips.
        assert_eq!(set(COLOR_BTNTEXT, 0x0003_0201), Ok(STATUS_SUCCESS));
        assert_eq!(sys_color(COLOR_BTNTEXT), Some(0x03_0201));
        assert_eq!(set(COLOR_BTNTEXT, 0x0100_0000), Ok(STATUS_SUCCESS));
        assert_eq!(sys_color(COLOR_BTNTEXT), Some(0), "the RGB alone");
        // Two entries, the second past the table: neither applies.
        indexes.offset(4).cast::<u32>().write(99).unwrap();
        colors.offset(4).cast::<u32>().write(0x00AB_CDEF).unwrap();
        indexes.cast::<u32>().write(COLOR_BTNTEXT).unwrap();
        colors.cast::<u32>().write(0x00FF_0000).unwrap();
        assert_eq!(
            with_call(|call| set_sys_colors(call, 2, indexes, colors, 0)),
            Err(STATUS_INVALID_PARAMETER)
        );
        assert_eq!(sys_color(COLOR_BTNTEXT), Some(0));
        assert_eq!(
            with_call(|call| set_sys_colors(call, 0, indexes, colors, 0)),
            Ok(STATUS_SUCCESS)
        );
    }

    /// SystemParametersInfo: SPI_GETWORKAREA's RECT (the host's work area: the default screen);
    /// another action STATUS_INVALID_PARAMETER.
    #[test]
    fn the_work_area() {
        let (_page, _installed) = page();
        let rect = UserAddr(0x1000);
        assert_eq!(
            with_call(|call| system_parameters_info(call, SPI_GETWORKAREA, 0, rect, 0)),
            Ok(STATUS_SUCCESS)
        );
        assert_eq!(
            rect.cast::<Rect>().read(),
            Ok(Rect {
                left: 0,
                top: 0,
                right: 640,
                bottom: 480
            })
        );
        assert_eq!(
            with_call(|call| system_parameters_info(call, 0x0029, 0, rect, 0)),
            Err(STATUS_INVALID_PARAMETER)
        );
    }

    /// SPI_SETWORKAREA: the decision table — a valid rect set (the screen's own, an inset one); a
    /// reversed rect refused carrying no error (STATUS_UNSUCCESSFUL); an empty, partly outside or
    /// wholly outside rect STATUS_INVALID_PARAMETER; a null rect pointer the probe's
    /// STATUS_ACCESS_VIOLATION, before any validation; uiParam and fWinIni changing nothing.
    #[test]
    fn the_work_area_set() {
        let screen = Rect {
            left: 0,
            top: 0,
            right: 640,
            bottom: 480,
        };
        let inset = Rect {
            left: 0,
            top: 0,
            right: 640,
            bottom: 440,
        };
        assert_eq!(work_area_set(screen, inset), Ok(inset));
        assert_eq!(work_area_set(screen, screen), Ok(screen));
        // Reversed: right < left, then bottom < top — refused carrying no error.
        let right_left = Rect {
            left: 100,
            top: 0,
            right: 50,
            bottom: 480,
        };
        assert_eq!(work_area_set(screen, right_left), Err(STATUS_UNSUCCESSFUL));
        let bottom_top = Rect {
            left: 0,
            top: 100,
            right: 640,
            bottom: 50,
        };
        assert_eq!(work_area_set(screen, bottom_top), Err(STATUS_UNSUCCESSFUL));
        // Empty (right == left), partly outside (left = -10), wholly outside.
        let empty = Rect {
            left: 0,
            top: 0,
            right: 0,
            bottom: 480,
        };
        assert_eq!(work_area_set(screen, empty), Err(STATUS_INVALID_PARAMETER));
        let partly = Rect {
            left: -10,
            top: 0,
            right: 640,
            bottom: 480,
        };
        assert_eq!(work_area_set(screen, partly), Err(STATUS_INVALID_PARAMETER));
        let wholly = Rect {
            left: 740,
            top: 0,
            right: 840,
            bottom: 480,
        };
        assert_eq!(work_area_set(screen, wholly), Err(STATUS_INVALID_PARAMETER));

        // Through the service: the probe first (a null pointer faults), then the decision.
        let (_page, _installed) = page();
        let rect = UserAddr(0x1000);
        assert_eq!(
            with_call(|call| system_parameters_info(call, SPI_SETWORKAREA, 0, UserAddr(0), 0)),
            Err(STATUS_ACCESS_VIOLATION)
        );
        rect.cast::<Rect>().write(inset).unwrap();
        assert_eq!(
            with_call(|call| system_parameters_info(call, SPI_SETWORKAREA, 0, rect, 0)),
            Ok(STATUS_SUCCESS)
        );
        rect.cast::<Rect>().write(right_left).unwrap();
        assert_eq!(
            with_call(|call| system_parameters_info(call, SPI_SETWORKAREA, 1, rect, 0x2)),
            Err(STATUS_UNSUCCESSFUL)
        );
        rect.cast::<Rect>().write(partly).unwrap();
        assert_eq!(
            with_call(|call| system_parameters_info(call, SPI_SETWORKAREA, 0, rect, 0)),
            Err(STATUS_INVALID_PARAMETER)
        );
    }
}
