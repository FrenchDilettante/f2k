//! The display services, as far as the VBE framebuffer goes: [`settings`] holds
//! `NtUserChangeDisplaySettings`, behind user32's ChangeDisplaySettings family, which sets the
//! graphics mode through the VBE driver ([`crate::hw::vbe`]), as on Windows 2000, where a
//! display-settings change reaches the video port; [`devices`] holds the enumeration services
//! (settings, devices, monitors); [`colors`] holds the system colors and the one
//! SystemParametersInfo action the subset serves.
//!
//! NtUserChangeDisplaySettings(ptr DeviceName, ptr DevMode, handle Window, u32 Flags, ptr Param)
//! answers a DISP_CHANGE code, not an NTSTATUS: Windows 2000's service answers
//! ChangeDisplaySettingsEx's own return value, which user32 hands back as it is. Its arguments are
//! ChangeDisplaySettingsExW's: the display's name (NUL-terminated UTF-16; null for the primary
//! display), the DEVMODEW asked for (null for the default mode), the reserved window and parameter
//! (null), and the CDS_ flags.
//!
//! What the minimal subset serves: one display, `\\\\.\\DISPLAY1`; its graphics mode set once (a
//! VBE mode with a linear framebuffer, 32 bpp, 640x480 unless the DEVMODE asks another resolution
//! the BIOS lists; the window manager's work area and desktop windows follow it), after which only
//! requests that mode answers succeed; and the flags 0 (a dynamic change), CDS_FULLSCREEN (the
//! same, here) and CDS_TEST (the mode checked, nothing set). The registry holds no display
//! settings, so CDS_UPDATEREGISTRY and the rest are refused as flags the subset does not take. A
//! refusal Windows 2000 would not make (the registry's flags, a refresh rate) logs its stub line
//! on COM1 ([`crate::dbgprint::unhandled`]).
//!
//! The other services answer from the same geometry (F2K's argument lists, see [`crate::win32k`];
//! Windows 2000's numbers), each an NTSTATUS:
//!
//! - NtUserEnumDisplaySettings (0x116B): a mode described into a DEVMODEW — the current one (the
//!   mode that was set, or the default 640x480 before it), or one of the VBE driver's listed 32-bpp
//!   modes by its number;
//! - NtUserEnumDisplayDevices (0x1169): the display adapters — the VBE adapter, `\\\\.\\DISPLAY1`,
//!   and the VGA text display the console uses before the graphics mode, `\\\\.\\DISPLAY2`, on no
//!   desktop — or the primary display's monitor, into a DISPLAY_DEVICEW;
//! - NtUserEnumDisplayMonitors (0x116A): the monitors a DC and a clipping rectangle cross, the one
//!   monitor being the whole screen; the handles and rectangles into the caller's arrays, the
//!   callback left to user32 (the kernel calls nothing back in user mode);
//! - NtUserSetSysColors (0x1204): the system colors, Windows 2000's default scheme until set;
//! - NtUserSystemParametersInfo (0x121C): SPI_GETWORKAREA, the primary monitor's work area (the
//!   window manager's, the whole screen until a taskbar reserves part of it), and SPI_SETWORKAREA,
//!   that work area set from the caller's RECT.

use rtl::cstr::ascii_into;
use rtl::display::*;
use rtl::gdi::Rect;
use rtl::pod::Pod;

use crate::hw::vbe;
use crate::nt::call::{Fault, NtCall, UserAddr};

mod colors;
mod devices;
mod settings;

pub use colors::*;
pub use devices::*;
pub use settings::*;

/// The primary display's name, as EnumDisplayDevices names it.
const PRIMARY_DISPLAY: &str = "\\\\.\\DISPLAY1";

/// Whether `units` name the primary display, without regard to case.
pub(super) fn is_primary_display(units: &[u16]) -> bool {
    units.len() == PRIMARY_DISPLAY.len()
        && units
            .iter()
            .zip(PRIMARY_DISPLAY.bytes())
            .all(|(&unit, byte)| unit < 0x80 && (unit as u8).eq_ignore_ascii_case(&byte))
}

/// The resolution of the display's current mode: the mode that was set, or the default mode the
/// work area assumes before one is.
pub fn current_mode() -> (usize, usize) {
    vbe::current_geometry()
        .map(|geometry| (geometry.width, geometry.height))
        .unwrap_or((vbe::DEFAULT_WIDTH, vbe::DEFAULT_HEIGHT))
}

/// The screen's rectangle: the current mode's, from the origin.
pub fn screen_rect() -> Rect {
    let (width, height) = current_mode();
    Rect {
        left: 0,
        top: 0,
        right: width as i32,
        bottom: height as i32,
    }
}

/// Write `text` (ASCII) at `at` as a NUL-padded UTF-16 field of `room` characters.
fn write_text(at: UserAddr, room: usize, text: &str) -> Result<(), Fault> {
    let mut units = [0u16; DEVICE_STRING_CHARS];
    ascii_into(&mut units[..room - 1], text.as_bytes());
    at.write(&units.as_bytes()[..2 * room])
}

/// The NUL-terminated device name at `at`, into `units` (a name longer than a device name's room
/// names no device, and reads as empty).
fn read_device_name(at: UserAddr, units: &mut [u16; CCHDEVICENAME]) -> Result<&[u16], Fault> {
    for index in 0..CCHDEVICENAME {
        units[index] = at.offset(2 * index as u32).cast::<u16>().read()?;
        if units[index] == 0 {
            return Ok(&units[..index]);
        }
    }
    Ok(&units[..0])
}

/// Whether the NUL-terminated name at `at` is the primary display's.
fn reads_primary_display(at: UserAddr) -> Result<bool, Fault> {
    let mut units = [0u16; CCHDEVICENAME];
    Ok(is_primary_display(read_device_name(at, &mut units)?))
}

/// Whether the calling process's `handle` names a DC.
#[cfg(target_arch = "x86")]
pub(super) fn names_dc(_call: &mut NtCall, handle: crate::nt::call::Handle) -> bool {
    super::gdi::object(handle.raw(), super::gdi::DC_KIND).is_some()
}

// The host builds have no window manager behind a lock and no processes: the work area is the
// screen's, and no handle names a DC (the host tests drive the decisions themselves).

#[cfg(not(target_arch = "x86"))]
pub(super) fn names_dc(_: &mut NtCall, _: crate::nt::call::Handle) -> bool {
    false
}

#[cfg(test)]
pub(crate) mod testkit {
    use rtl::display::DevModeW;
    use rtl::pod::Pod;

    use crate::nt::call::NtCall;
    use crate::user::syscall::host::Page;

    pub type Shared = std::rc::Rc<core::cell::RefCell<Page>>;

    /// A page of the caller's memory, installed, filled with 0xCC.
    pub fn page() -> (Shared, crate::user::syscall::host::Installed) {
        let page = std::rc::Rc::new(core::cell::RefCell::new(Page::new(
            0x1000,
            std::vec![0xCC; 0x1000],
        )));
        let installed = crate::user::syscall::host::install(page.clone());
        (page, installed)
    }

    /// Run `f` with a call of the tests' own.
    pub fn with_call<R>(f: impl FnOnce(&mut NtCall) -> R) -> R {
        let mut frame = crate::user::TrapFrame::default();
        let mut passive = crate::level::passive_for_test();
        f(&mut NtCall::new(&mut frame, &mut passive))
    }

    pub fn dev_mode(fields: u32, bits: u32, width: u32, height: u32) -> DevModeW {
        let mut mode = DevModeW::zeroed();
        mode.size = core::mem::size_of::<DevModeW>() as u16;
        mode.fields = fields;
        mode.bits_per_pel = bits;
        mode.pels_width = width;
        mode.pels_height = height;
        mode
    }
}
