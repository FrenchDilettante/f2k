//! The display settings, through user32: the display's current mode read (EnumDisplaySettingsA)
//! and a mode set (ChangeDisplaySettingsA), as a Windows 2000 program asks them.

/// DEVMODEA, Windows 2000's (156 bytes): the fields ChangeDisplaySettingsA reads for a display
/// mode and EnumDisplaySettingsA writes, and the printer ones they ignore.
#[repr(C)]
#[derive(Clone, Copy, Default)]
struct DevModeA {
    device_name: [u8; 32],
    spec_version: u16,
    driver_version: u16,
    size: u16,
    driver_extra: u16,
    fields: u32,
    printer: [i16; 13],
    form_name: [u8; 32],
    log_pixels: u16,
    bits_per_pel: u32,
    pels_width: u32,
    pels_height: u32,
    display_flags: u32,
    display_frequency: u32,
    icm_and_panning: [u32; 8],
}

const _: () = {
    assert!(core::mem::size_of::<DevModeA>() == 156);
    assert!(core::mem::offset_of!(DevModeA, bits_per_pel) == 104);
};

/// dmFields' bits for the display fields asked.
const DM_BITSPERPEL: u32 = 0x0004_0000;
const DM_PELSWIDTH: u32 = 0x0008_0000;
const DM_PELSHEIGHT: u32 = 0x0010_0000;

#[link(name = "user32", kind = "raw-dylib", import_name_type = "undecorated")]
unsafe extern "system" {
    /// Change the display's mode to the one the DEVMODEA asks: a DISP_CHANGE code.
    fn ChangeDisplaySettingsA(dev_mode: *const DevModeA, flags: u32) -> i32;
    /// Describe a display's mode `mode` (ENUM_CURRENT_SETTINGS: the current one) into the
    /// DEVMODEA, as far as its dmSize says: FALSE when there is no such mode.
    fn EnumDisplaySettingsA(device: *const u8, mode: u32, dev_mode: *mut DevModeA) -> i32;
}

/// EnumDisplaySettings' number for the current mode.
const ENUM_CURRENT_SETTINGS: u32 = u32::MAX;

/// Set the display's mode to `width` by `height` at `bits_per_pixel`, dynamically (no flags): as a
/// Windows 2000 program asks it, through user32's ChangeDisplaySettingsA. The failure's
/// DISP_CHANGE code (negative).
pub fn change_display_mode(width: u32, height: u32, bits_per_pixel: u32) -> Result<(), i32> {
    let mode = DevModeA {
        device_name: [0; 32],
        spec_version: 0x0401, // DM_SPECVERSION, Windows 2000's
        driver_version: 0,
        size: core::mem::size_of::<DevModeA>() as u16,
        driver_extra: 0,
        fields: DM_BITSPERPEL | DM_PELSWIDTH | DM_PELSHEIGHT,
        printer: [0; 13],
        form_name: [0; 32],
        log_pixels: 0,
        bits_per_pel: bits_per_pixel,
        pels_width: width,
        pels_height: height,
        display_flags: 0,
        display_frequency: 0,
        icm_and_panning: [0; 8],
    };
    // SAFETY: the call reads the DEVMODEA, as long as its dmSize says.
    match unsafe { ChangeDisplaySettingsA(&raw const mode, 0) } {
        0 => Ok(()),
        code => Err(code),
    }
}

/// The primary display's current mode, as EnumDisplaySettingsA(ENUM_CURRENT_SETTINGS) describes
/// it: width, height, bits per pixel; none when the call fails.
pub fn current_display_mode() -> Option<(u32, u32, u32)> {
    let mut mode = DevModeA {
        size: core::mem::size_of::<DevModeA>() as u16,
        ..DevModeA::default()
    };
    // SAFETY: the call writes the DEVMODEA, as long as its dmSize says; the device is the primary
    // display (null).
    let found =
        unsafe { EnumDisplaySettingsA(core::ptr::null(), ENUM_CURRENT_SETTINGS, &raw mut mode) };
    (found != 0).then_some((mode.pels_width, mode.pels_height, mode.bits_per_pel))
}
