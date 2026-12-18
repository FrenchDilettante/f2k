//! The display settings: NtUserChangeDisplaySettings (behind user32's ChangeDisplaySettings
//! family) and NtUserEnumDisplaySettings (behind EnumDisplaySettings). See the module notes
//! ([`super`]) for the subset both serve.

use core::mem::size_of;

use rtl::display::*;
use rtl::pod::Pod;

use super::{current_mode, reads_primary_display};
use crate::hw::vbe::{self, Geometry, ModeError, ModeList, ModeRequest};
use crate::nt::call::{Handle, NtCall, NtResult, UserAddr};
use crate::status::*;

/// The mode set, recording the calling process as the setter on target (the stopgap in csr
/// restores the text mode at that process's end); the host builds have no processes and the
/// driver's stub refuses the set anyway.
#[cfg(target_arch = "x86")]
fn enter(request: &ModeRequest) -> Result<Geometry, ModeError> {
    vbe::enter_graphics_mode_for(request, Some(crate::process::current().object()))
}

/// The host build's mode set: the driver's stub, which refuses it.
#[cfg(not(target_arch = "x86"))]
fn enter(request: &ModeRequest) -> Result<Geometry, ModeError> {
    vbe::enter_graphics_mode_for(request, None)
}

/// NtUserChangeDisplaySettings(DeviceName, DevMode, Window, Flags, Param): see the module notes.
pub fn change_display_settings(
    _call: &mut NtCall,
    device: UserAddr,
    dev_mode: UserAddr,
    window: Handle,
    flags: u32,
    param: UserAddr,
) -> NtResult {
    let code = change(device, dev_mode, window, flags, param).unwrap_or_else(|code| code);
    // The answer is the DISP_CHANGE code itself, in EAX (see the module notes).
    Ok(NtStatus(code as u32))
}

/// The change: DISP_CHANGE_SUCCESSFUL, or the failure's DISP_CHANGE code.
fn change(
    device: UserAddr,
    dev_mode: UserAddr,
    window: Handle,
    flags: u32,
    param: UserAddr,
) -> Result<i32, i32> {
    if window.raw() != 0 || !param.is_null() {
        return Err(DISP_CHANGE_BADPARAM);
    }
    if !device.is_null() && !names_primary_display(device)? {
        return Err(DISP_CHANGE_BADPARAM);
    }
    let mode = if dev_mode.is_null() {
        None
    } else {
        Some(read_dev_mode(dev_mode)?)
    };
    log_unhandled(mode.as_ref(), flags);
    let change = parse(mode.as_ref(), flags)?;
    if change.test {
        return vbe::test_graphics_mode(&change.request)
            .map(|_| DISP_CHANGE_SUCCESSFUL)
            .map_err(disp_change);
    }
    // The process that set the mode is recorded with it, for the stopgap's restore of the text
    // mode at that process's end (csr's disconnect).
    let geometry = enter(&change.request).map_err(disp_change)?;
    crate::klog!(
        File,
        "vbe",
        "vbe: {}x{}x32, LFB at {:#010x}, mapped at {:#010x}",
        geometry.width,
        geometry.height,
        geometry.lfb_phys,
        crate::mem::layout::FRAMEBUFFER.start,
    );
    // The window manager follows the screen: the primary monitor's work area and the desktop
    // windows.
    #[cfg(target_arch = "x86")]
    super::super::window::locked(|manager| {
        manager.display_changed(geometry.width as i32, geometry.height as i32)
    });
    Ok(DISP_CHANGE_SUCCESSFUL)
}

/// The CDS_ flags of the registry's display settings, which Windows 2000 takes and the subset
/// refuses (winuser.h's): the mode saved, for every user, the change left for later, the mode set
/// again, the device made the primary one.
const CDS_GLOBAL: u32 = 0x0000_0008;
const CDS_SET_PRIMARY: u32 = 0x0000_0010;
const CDS_NORESET: u32 = 0x1000_0000;
const CDS_RESET: u32 = 0x4000_0000;
const REGISTRY_FLAGS: u32 =
    CDS_UPDATEREGISTRY | CDS_GLOBAL | CDS_SET_PRIMARY | CDS_NORESET | CDS_RESET;

/// A change `mode` and `flags` ask for that Windows 2000 makes and the subset refuses, logged
/// (a program changes the display once, not in a loop): the registry's flags (CDS_GLOBAL and
/// CDS_NORESET only with CDS_UPDATEREGISTRY, as Windows 2000 takes them), and a refresh rate.
fn log_unhandled(mode: Option<&DevModeW>, flags: u32) {
    let log = |reason: core::fmt::Arguments<'_>| {
        crate::dbgprint::unhandled(
            "win32k",
            "NtUserChangeDisplaySettings",
            format_args!("Flags=0x{flags:X}"),
            reason,
        )
    };
    let taken = CDS_TEST | CDS_FULLSCREEN;
    if flags & !(taken | REGISTRY_FLAGS) == 0
        && flags & REGISTRY_FLAGS != 0
        && (flags & (CDS_GLOBAL | CDS_NORESET) == 0 || flags & CDS_UPDATEREGISTRY != 0)
    {
        log(format_args!(
            "the registry's display settings (CDS_UPDATEREGISTRY, CDS_GLOBAL, CDS_NORESET, \
             CDS_RESET, CDS_SET_PRIMARY) are not yet implemented"
        ));
    }
    if let Some(mode) = mode {
        if flags & !taken == 0
            && mode.fields & DM_DISPLAYFREQUENCY != 0
            && mode.display_frequency > 1
        {
            log(format_args!(
                "a refresh rate ({} Hz) is not yet implemented: the BIOS's mode set chooses none",
                mode.display_frequency
            ));
        }
    }
}

/// What a change asks: the mode, and whether only to test it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Change {
    request: ModeRequest,
    test: bool,
}

/// The change `mode` (none: the default mode) and `flags` ask for, or the DISP_CHANGE code that
/// refuses it.
fn parse(mode: Option<&DevModeW>, flags: u32) -> Result<Change, i32> {
    if flags & !(CDS_TEST | CDS_FULLSCREEN) != 0 {
        return Err(DISP_CHANGE_BADFLAGS);
    }
    let mut request = ModeRequest::default();
    if let Some(mode) = mode {
        if (mode.size as usize) < DISPLAY_FIELDS_END_W {
            return Err(DISP_CHANGE_BADMODE);
        }
        let asked = |field: u32| mode.fields & field != 0;
        if asked(DM_BITSPERPEL) {
            request.bits_per_pixel = Some(mode.bits_per_pel);
        }
        if asked(DM_PELSWIDTH) {
            request.width = Some(mode.pels_width as usize);
        }
        if asked(DM_PELSHEIGHT) {
            request.height = Some(mode.pels_height as usize);
        }
        // The BIOS's mode set chooses no refresh rate (0 and 1 ask for the hardware's default) and
        // no interlacing.
        if asked(DM_DISPLAYFREQUENCY) && mode.display_frequency > 1 {
            return Err(DISP_CHANGE_BADMODE);
        }
        if asked(DM_DISPLAYFLAGS) && mode.display_flags != 0 {
            return Err(DISP_CHANGE_BADMODE);
        }
    }
    Ok(Change {
        request,
        test: flags & CDS_TEST != 0,
    })
}

/// The DISP_CHANGE code for a mode set's failure.
fn disp_change(error: ModeError) -> i32 {
    match error {
        ModeError::Unsupported => DISP_CHANGE_BADMODE,
        ModeError::Refused | ModeError::Busy => DISP_CHANGE_FAILED,
    }
}

/// The caller's DEVMODEW at `at`: as much of it as its dmSize says it holds (the rest zero), or
/// DISP_CHANGE_BADPARAM for memory the caller cannot read.
fn read_dev_mode(at: UserAddr) -> Result<DevModeW, i32> {
    let size = at
        .offset(DEV_MODE_W_SIZE as u32)
        .cast::<u16>()
        .read()
        .map_err(|_| DISP_CHANGE_BADPARAM)?;
    let mut mode = DevModeW::zeroed();
    let length = (size as usize).min(size_of::<DevModeW>());
    at.read(&mut mode.as_bytes_mut()[..length])
        .map_err(|_| DISP_CHANGE_BADPARAM)?;
    // The bytes read cover dmSize itself only when it is that long; keep the caller's value.
    mode.size = size;
    Ok(mode)
}

/// Whether the NUL-terminated name at `at` is the primary display's, compared without regard to
/// case; DISP_CHANGE_BADPARAM for memory the caller cannot read.
fn names_primary_display(at: UserAddr) -> Result<bool, i32> {
    reads_primary_display(at).map_err(|_| DISP_CHANGE_BADPARAM)
}

/// dmLogPixels: the display's logical pixels per inch (GetDeviceCaps(LOGPIXELSX)'s 96).
const LOG_PIXELS: u16 = 96;

/// dmDisplayFrequency: the hardware's default refresh rate (the BIOS's mode set chooses none).
const DEFAULT_FREQUENCY: u32 = 1;

/// A mode as EnumDisplaySettings answers it: its resolution (always 32 bpp) and whether it is the
/// current one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Setting {
    width: usize,
    height: usize,
    current: bool,
}

/// The mode the number `number` names: ENUM_CURRENT_SETTINGS and ENUM_REGISTRY_SETTINGS the
/// current one (`current`: the registry keeps no display settings of its own), any other the listed
/// mode of that number (`listed`: none when the display lists none); STATUS_NO_MORE_ENTRIES past
/// the list.
fn setting(
    number: u32,
    current: (usize, usize),
    listed: Option<&ModeList>,
) -> Result<Setting, NtStatus> {
    if number == ENUM_CURRENT_SETTINGS || number == ENUM_REGISTRY_SETTINGS {
        return Ok(Setting {
            width: current.0,
            height: current.1,
            current: true,
        });
    }
    let (width, height) = listed
        .and_then(|list| list.get(number as usize))
        .ok_or(STATUS_NO_MORE_ENTRIES)?;
    Ok(Setting {
        width,
        height,
        current: false,
    })
}

/// The dmSize a mode's description answers, whatever the caller's: the DEVMODEW ending at
/// dmDisplayFrequency, the version Windows 2000 describes display modes in (the guidisp capture
/// shows 188 for a DEVMODEW, and so 124 for a DEVMODEA, where the caller's structures are longer).
/// A caller's DEVMODEW holds at least that much, or the service refuses it.
const DESCRIBED_SIZE: usize = DISPLAY_FIELDS_END_W;

/// The DEVMODEW describing `setting`: the spec version, the described version's dmSize
/// ([`DESCRIBED_SIZE`]), no driver extra; the display fields, 32 bpp at the hardware's default
/// frequency, no display flags; the current mode also with its position on the virtual screen
/// (the origin) and its logical pixels per inch — the dmFields the guidisp capture shows
/// (0x7C0000 for a listed mode, 0x7E0020 for the current one).
fn describe(setting: &Setting) -> DevModeW {
    let mut mode = DevModeW::zeroed();
    mode.spec_version = DM_SPECVERSION;
    mode.size = DESCRIBED_SIZE as u16;
    mode.fields =
        DM_BITSPERPEL | DM_PELSWIDTH | DM_PELSHEIGHT | DM_DISPLAYFLAGS | DM_DISPLAYFREQUENCY;
    if setting.current {
        mode.fields |= DM_POSITION | DM_LOGPIXELS;
    }
    mode.log_pixels = LOG_PIXELS;
    mode.bits_per_pel = 32;
    mode.pels_width = setting.width as u32;
    mode.pels_height = setting.height as u32;
    mode.display_frequency = DEFAULT_FREQUENCY;
    mode
}

/// NtUserEnumDisplaySettings(DeviceName, ModeNum, DevMode, Flags): EnumDisplaySettingsW's
/// arguments, the mode described into the caller's DEVMODEW (its dmSize covering at least the
/// display fields: STATUS_INVALID_PARAMETER otherwise) as far as the described version goes, its
/// dmSize answered as that version's ([`DESCRIBED_SIZE`]), the caller's bytes past it untouched.
/// The device is the primary display (null names it too); the mode one [`setting`] knows. The modes
/// are the VBE driver's list ([`vbe::display_modes`]); a list being made by another caller at that
/// moment is STATUS_UNSUCCESSFUL (a call that may be tried again). The flags (EDS_RAWMODE) change
/// nothing: every mode listed is one the driver sets.
pub fn enum_display_settings(
    _call: &mut NtCall,
    device: UserAddr,
    number: u32,
    dev_mode: UserAddr,
    _flags: u32,
) -> NtResult {
    if !device.is_null() && !reads_primary_display(device)? {
        return Err(STATUS_INVALID_PARAMETER);
    }
    let size = dev_mode
        .offset(DEV_MODE_W_SIZE as u32)
        .cast::<u16>()
        .read()?;
    if (size as usize) < DISPLAY_FIELDS_END_W {
        return Err(STATUS_INVALID_PARAMETER);
    }
    let listed = if number == ENUM_CURRENT_SETTINGS || number == ENUM_REGISTRY_SETTINGS {
        None
    } else {
        match vbe::display_modes() {
            Ok(list) => Some(list),
            Err(ModeError::Busy) => return Err(STATUS_UNSUCCESSFUL),
            Err(_) => None,
        }
    };
    let described = describe(&setting(number, current_mode(), listed)?);
    dev_mode.write(&described.as_bytes()[..DESCRIBED_SIZE])?;
    Ok(STATUS_SUCCESS)
}

#[cfg(test)]
mod tests {
    use rtl::testing::utf16_bytes_z;

    use super::super::is_primary_display;
    use super::super::testkit::{dev_mode, page, with_call};
    use super::*;

    /// The fields dmFields marks become the request; the others stay open.
    #[test]
    fn the_dev_mode_is_the_request() {
        let all = DM_BITSPERPEL | DM_PELSWIDTH | DM_PELSHEIGHT;
        let change = parse(Some(&dev_mode(all, 32, 640, 480)), 0).unwrap();
        assert_eq!(
            change,
            Change {
                request: ModeRequest {
                    width: Some(640),
                    height: Some(480),
                    bits_per_pixel: Some(32),
                },
                test: false,
            }
        );
        let change = parse(Some(&dev_mode(DM_PELSWIDTH, 16, 800, 600)), CDS_TEST).unwrap();
        assert_eq!(change.request.width, Some(800));
        assert_eq!(change.request.height, None);
        assert_eq!(change.request.bits_per_pixel, None);
        assert!(change.test);
        assert_eq!(
            parse(None, CDS_FULLSCREEN).unwrap().request,
            ModeRequest::default()
        );
    }

    /// Flags the subset does not take, a DEVMODE too short for the display fields, a refresh rate
    /// or interlacing are refused with their codes.
    #[test]
    fn what_the_subset_refuses() {
        assert_eq!(parse(None, CDS_UPDATEREGISTRY), Err(DISP_CHANGE_BADFLAGS));
        assert_eq!(parse(None, 0x8000_0000), Err(DISP_CHANGE_BADFLAGS));
        let mut short = dev_mode(0, 0, 0, 0);
        short.size = (DISPLAY_FIELDS_END_W - 4) as u16;
        assert_eq!(parse(Some(&short), 0), Err(DISP_CHANGE_BADMODE));
        let mut rate = dev_mode(DM_DISPLAYFREQUENCY, 0, 0, 0);
        rate.display_frequency = 60;
        assert_eq!(parse(Some(&rate), 0), Err(DISP_CHANGE_BADMODE));
        rate.display_frequency = 1;
        assert!(parse(Some(&rate), 0).is_ok(), "the hardware's default rate");
        let mut flags = dev_mode(DM_DISPLAYFLAGS, 0, 0, 0);
        flags.display_flags = 2; // DM_INTERLACED
        assert_eq!(parse(Some(&flags), 0), Err(DISP_CHANGE_BADMODE));
        assert_eq!(disp_change(ModeError::Unsupported), DISP_CHANGE_BADMODE);
        assert_eq!(disp_change(ModeError::Refused), DISP_CHANGE_FAILED);
        assert_eq!(disp_change(ModeError::Busy), DISP_CHANGE_FAILED);
    }

    /// The primary display's name, in any case; nothing else.
    #[test]
    fn the_primary_display_is_display1() {
        let units = |text: &str| text.encode_utf16().collect::<std::vec::Vec<_>>();
        assert!(is_primary_display(&units("\\\\.\\DISPLAY1")));
        assert!(is_primary_display(&units("\\\\.\\display1")));
        assert!(!is_primary_display(&units("\\\\.\\DISPLAY2")));
        assert!(!is_primary_display(&units("DISPLAY1")));
        assert!(!is_primary_display(&units("")));
    }

    /// The modes' numbers: the current and registry settings are the current mode, any other the
    /// listed mode of its number; past the list, or with no list, STATUS_NO_MORE_ENTRIES.
    #[test]
    fn the_mode_numbers() {
        let current = |width, height| Setting {
            width,
            height,
            current: true,
        };
        assert_eq!(
            setting(ENUM_CURRENT_SETTINGS, (1024, 768), None),
            Ok(current(1024, 768))
        );
        assert_eq!(
            setting(ENUM_REGISTRY_SETTINGS, (1024, 768), None),
            Ok(current(1024, 768))
        );
        assert_eq!(setting(0, (640, 480), None), Err(STATUS_NO_MORE_ENTRIES));
        assert_eq!(setting(9999, (640, 480), None), Err(STATUS_NO_MORE_ENTRIES));
    }

    /// A mode's description: dmFields as the guidisp capture shows them (0x7E0020 for the current
    /// mode, 0x7C0000 for a listed one), 32 bpp, the resolution, dmSize 188 (the capture's), the
    /// spec version, 96 logical pixels per inch.
    #[test]
    fn the_descriptions_are_the_captures() {
        let mode = describe(&Setting {
            width: 1024,
            height: 768,
            current: true,
        });
        assert_eq!(mode.fields, 0x7E_0020);
        assert_eq!(mode.size, 188);
        assert_eq!(mode.driver_extra, 0);
        assert_eq!(mode.spec_version, 0x0401);
        assert_eq!(
            (mode.pels_width, mode.pels_height, mode.bits_per_pel),
            (1024, 768, 32)
        );
        assert_eq!(mode.log_pixels, 96);
        assert_eq!(mode.display_flags, 0);
        assert!(mode.display_frequency <= 1, "the hardware's default");
        let listed = describe(&Setting {
            width: 800,
            height: 600,
            current: false,
        });
        assert_eq!((listed.fields, listed.size), (0x7C_0000, 188));
        // ChangeDisplaySettings takes the current mode's description back as it is.
        assert!(parse(Some(&mode), 0).is_ok());
    }

    /// The service: the description written as far as its own version goes (188 bytes), its
    /// dmSize that version's whatever the caller's (the guidisp capture's 188 for MSVC 6's 220-byte
    /// DEVMODEW), the caller's bytes past it untouched; the display named by its name or by none; a
    /// DEVMODE too short for the display fields, or another display's name,
    /// STATUS_INVALID_PARAMETER; a number past the list STATUS_NO_MORE_ENTRIES.
    #[test]
    fn the_settings_service_answers_its_own_dm_size() {
        let (page, _installed) = page();
        let dev_mode = UserAddr(0x1100);
        let set_size = |size: u16| {
            dev_mode
                .offset(DEV_MODE_W_SIZE as u32)
                .cast::<u16>()
                .write(size)
                .unwrap()
        };
        for size in [220, 188] {
            set_size(size);
            assert_eq!(
                with_call(|call| enum_display_settings(
                    call,
                    UserAddr(0),
                    ENUM_CURRENT_SETTINGS,
                    dev_mode,
                    0
                )),
                Ok(STATUS_SUCCESS)
            );
            let mode = DevModeW::from_bytes(&page.borrow().bytes[0x100..0x100 + 220]).unwrap();
            assert_eq!(mode.size, 188, "a caller's dmSize of {size}");
            assert_eq!(
                (mode.pels_width, mode.pels_height),
                (640, 480),
                "the default mode"
            );
            assert_eq!(mode.fields, 0x7E_0020);
            assert!(
                page.borrow().bytes[0x100 + 188..0x100 + 220]
                    .iter()
                    .all(|&byte| byte == 0xCC),
                "nothing past the described version"
            );
        }

        // The display by its name.
        page.borrow_mut().bytes[0x800..0x800 + 26]
            .copy_from_slice(&utf16_bytes_z("\\\\.\\DISPLAY1"));
        assert_eq!(
            with_call(|call| enum_display_settings(
                call,
                UserAddr(0x1800),
                ENUM_CURRENT_SETTINGS,
                dev_mode,
                0
            )),
            Ok(STATUS_SUCCESS)
        );
        page.borrow_mut().bytes[0x800..0x800 + 26]
            .copy_from_slice(&utf16_bytes_z("\\\\.\\DISPLAY2"));
        assert_eq!(
            with_call(|call| enum_display_settings(
                call,
                UserAddr(0x1800),
                ENUM_CURRENT_SETTINGS,
                dev_mode,
                0
            )),
            Err(STATUS_INVALID_PARAMETER)
        );
        set_size((DISPLAY_FIELDS_END_W - 4) as u16);
        assert_eq!(
            with_call(|call| enum_display_settings(
                call,
                UserAddr(0),
                ENUM_CURRENT_SETTINGS,
                dev_mode,
                0
            )),
            Err(STATUS_INVALID_PARAMETER)
        );
        set_size(220);
        assert_eq!(
            with_call(|call| enum_display_settings(call, UserAddr(0), 9999, dev_mode, 0)),
            Err(STATUS_NO_MORE_ENTRIES)
        );
    }
}
