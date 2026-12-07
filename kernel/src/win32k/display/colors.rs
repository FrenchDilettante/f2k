//! The system colors and the one SystemParametersInfo action the subset serves:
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
/// arguments. SPI_GETWORKAREA answers the primary monitor's work area into `param`, a RECT; any
/// other action is STATUS_INVALID_PARAMETER, as no other is served yet.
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
        _ => Err(STATUS_INVALID_PARAMETER),
    }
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
}
