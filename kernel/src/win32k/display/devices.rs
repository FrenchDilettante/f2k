//! The display devices and monitors: NtUserEnumDisplayDevices (behind user32's
//! EnumDisplayDevices family) and NtUserEnumDisplayMonitors (behind EnumDisplayMonitors). See the
//! module notes ([`super`]) for what the subset serves.

use core::mem::{offset_of, size_of};

use rtl::display::*;
use rtl::gdi::Rect;

use super::{is_primary_display, read_device_name, screen_rect, write_text, PRIMARY_DISPLAY};
use crate::nt::call::{Handle, NtCall, NtResult, UserAddr, UserPtr};
use crate::status::*;

/// A display device as EnumDisplayDevices answers it: its name, its string, its device interface
/// id and its registry key, and its state flags.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Device {
    name: &'static str,
    string: &'static str,
    id: &'static str,
    key: &'static str,
    state: u32,
}

/// The display adapters: the VBE adapter, the primary display, on the desktop; and the VGA text
/// display F2K's console draws on before the graphics mode is set, which no desktop is on. Each
/// carries a device interface id and a registry key, as a display driver's device reports them.
const ADAPTERS: [Device; 2] = [
    Device {
        name: PRIMARY_DISPLAY,
        string: "VBE Display Adapter",
        id: "PCI\\VEN_1234&DEV_1111&SUBSYS_00000000&REV_02\\3&13C0B0C5&0&10",
        key: "\\Registry\\Machine\\System\\CurrentControlSet\\Services\\VBE\\Device0",
        state: DISPLAY_DEVICE_ATTACHED_TO_DESKTOP | DISPLAY_DEVICE_PRIMARY_DEVICE,
    },
    Device {
        name: "\\\\.\\DISPLAY2",
        string: "VGA Text Display",
        id: "PCI\\VEN_1234&DEV_1111&SUBSYS_00000000&REV_02\\3&13C0B0C5&0&18",
        key: "\\Registry\\Machine\\System\\CurrentControlSet\\Services\\VGA\\Device0",
        state: DISPLAY_DEVICE_VGA_COMPATIBLE,
    },
];

/// The primary display's monitors: the one it drives.
const MONITORS: [Device; 1] = [Device {
    name: "\\\\.\\DISPLAY1\\Monitor0",
    string: "Default Monitor",
    id: "MONITOR\\DEFAULT_MONITOR\\5&2E5C7B10&0&UID0",
    key: "\\Registry\\Machine\\System\\CurrentControlSet\\Services\\Monitor\\Device0",
    state: DISPLAY_DEVICE_ACTIVE | DISPLAY_DEVICE_ATTACHED,
}];

/// The devices EnumDisplayDevices numbers under `parent`: the adapters for none, an adapter's
/// monitors for the adapter's name; none for another name.
fn devices(parent: Option<&[u16]>) -> Option<&'static [Device]> {
    match parent {
        None => Some(&ADAPTERS),
        Some(name) if is_primary_display(name) => Some(&MONITORS),
        Some(_) => None,
    }
}

/// NtUserEnumDisplayDevices(DeviceName, DevNum, DisplayDevice, Flags): EnumDisplayDevicesW's
/// arguments: the device numbered `number` among the adapters (a null name) or among the named
/// adapter's monitors, into the caller's DISPLAY_DEVICEW as far as its cb goes (at least to
/// StateFlags: STATUS_INVALID_PARAMETER otherwise), its cb kept. Each device's interface id and
/// registry key are written as far as the cb reaches them. A name naming no adapter is
/// STATUS_INVALID_PARAMETER, a number past the devices STATUS_NO_MORE_ENTRIES. The flags change
/// nothing (Windows 2000 defines none).
pub fn enum_display_devices(
    _call: &mut NtCall,
    parent: UserAddr,
    number: u32,
    out: UserAddr,
    _flags: u32,
) -> NtResult {
    let mut units = [0u16; CCHDEVICENAME];
    let parent = if parent.is_null() {
        None
    } else {
        Some(read_device_name(parent, &mut units)?)
    };
    let list = devices(parent).ok_or(STATUS_INVALID_PARAMETER)?;
    let cb = out.cast::<u32>().read()? as usize;
    if cb < DISPLAY_DEVICE_STATE_END_W {
        return Err(STATUS_INVALID_PARAMETER);
    }
    let device = list.get(number as usize).ok_or(STATUS_NO_MORE_ENTRIES)?;
    let field = |offset: usize| out.offset(offset as u32);
    write_text(
        field(offset_of!(DisplayDeviceW, device_name)),
        CCHDEVICENAME,
        device.name,
    )?;
    write_text(
        field(offset_of!(DisplayDeviceW, device_string)),
        DEVICE_STRING_CHARS,
        device.string,
    )?;
    field(offset_of!(DisplayDeviceW, state_flags))
        .cast::<u32>()
        .write(device.state)?;
    for (offset, text) in [
        (offset_of!(DisplayDeviceW, device_id), device.id),
        (offset_of!(DisplayDeviceW, device_key), device.key),
    ] {
        if cb >= offset + 2 * DEVICE_STRING_CHARS {
            write_text(field(offset), DEVICE_STRING_CHARS, text)?;
        }
    }
    Ok(STATUS_SUCCESS)
}

/// The monitors EnumDisplayMonitors visits for the clipping rectangle `clip` (none: everywhere),
/// into `out`: each monitor's handle and the part of its rectangle inside the clip, skipping a
/// monitor the clip misses. The answer is how many there are, `out` holding the first of them.
/// The one monitor is the primary, the whole screen (`screen`).
fn monitors_in(clip: Option<Rect>, screen: Rect, out: &mut [(u32, Rect)]) -> usize {
    let mut found = 0;
    for (index, bounds) in [screen].into_iter().enumerate() {
        let part = clip.map_or(bounds, |clip| bounds.intersect(clip));
        if part.is_empty() {
            continue;
        }
        if let Some(slot) = out.get_mut(found) {
            *slot = (PRIMARY_MONITOR_HANDLE + index as u32, part);
        }
        found += 1;
    }
    found
}

/// How many monitors the display has.
const MONITOR_COUNT: usize = 1;

/// NtUserEnumDisplayMonitors(Dc, Clip, Monitors, Rects, Count, Found): EnumDisplayMonitors'
/// selection, its callback left to user32 (the kernel calls nothing back in user mode): the
/// monitors the DC's area and the clipping rectangle (each optional; a screen DC's coordinates
/// are the screen's) cross, at most `count` of them, their handles into `monitors` and their
/// rectangles inside the clip into `rects`; how many there are into `found`. A DC handle naming no
/// DC is STATUS_INVALID_HANDLE.
#[allow(clippy::too_many_arguments)]
pub fn enum_display_monitors(
    call: &mut NtCall,
    dc: Handle,
    clip: UserAddr,
    monitors: UserAddr,
    rects: UserAddr,
    count: u32,
    found: UserPtr<u32>,
) -> NtResult {
    if dc.raw() != 0 && !super::names_dc(call, dc) {
        return Err(STATUS_INVALID_HANDLE);
    }
    let clip = if clip.is_null() {
        None
    } else {
        Some(clip.cast::<Rect>().read()?)
    };
    let mut visited = [(0, Rect::default()); MONITOR_COUNT];
    let total = monitors_in(clip, screen_rect(), &mut visited);
    for (index, (monitor, rect)) in visited.iter().take(total.min(count as usize)).enumerate() {
        monitors
            .offset(4 * index as u32)
            .cast::<u32>()
            .write(*monitor)?;
        rects
            .offset((size_of::<Rect>() * index) as u32)
            .cast::<Rect>()
            .write(*rect)?;
    }
    found.write(total as u32)?;
    Ok(STATUS_SUCCESS)
}

#[cfg(test)]
mod tests {
    use rtl::pod::Pod;
    use rtl::testing::utf16_bytes_z;

    use super::super::testkit::{page, with_call};
    use super::*;

    /// The devices: two adapters, the primary first (\\.\DISPLAY1, on the desktop and the primary
    /// device, its string, id and key nonempty), and the primary display's one monitor;
    /// DISPLAY_DEVICEW written as far as its cb goes, cb kept; a cb short of StateFlags, or a name
    /// naming no adapter, STATUS_INVALID_PARAMETER; a number past the devices
    /// STATUS_NO_MORE_ENTRIES.
    #[test]
    fn the_devices() {
        let (page, _installed) = page();
        let out = UserAddr(0x1000);
        let set_cb = |cb: u32| out.cast::<u32>().write(cb).unwrap();
        set_cb(840);
        assert_eq!(
            with_call(|call| enum_display_devices(call, UserAddr(0), 0, out, 0)),
            Ok(STATUS_SUCCESS)
        );
        {
            let bytes = &page.borrow().bytes;
            let device = DisplayDeviceW::from_bytes(&bytes[..840]).unwrap();
            assert_eq!(device.cb, 840);
            assert_eq!(
                &device.device_name.as_bytes()[..26],
                &utf16_bytes_z("\\\\.\\DISPLAY1")[..]
            );
            assert_ne!(device.device_string[0], 0);
            assert_eq!(
                device.state_flags,
                DISPLAY_DEVICE_ATTACHED_TO_DESKTOP | DISPLAY_DEVICE_PRIMARY_DEVICE
            );
            assert_ne!(device.device_id, [0; DEVICE_STRING_CHARS]);
            assert_ne!(device.device_key, [0; DEVICE_STRING_CHARS]);
            assert_eq!(bytes[840], 0xCC);
        }
        assert_eq!(
            with_call(|call| enum_display_devices(call, UserAddr(0), 1, out, 0)),
            Ok(STATUS_SUCCESS)
        );
        {
            let device = DisplayDeviceW::from_bytes(&page.borrow().bytes[..840]).unwrap();
            assert_ne!(device.device_id, [0; DEVICE_STRING_CHARS]);
            assert_ne!(device.device_key, [0; DEVICE_STRING_CHARS]);
        }
        assert_eq!(
            with_call(|call| enum_display_devices(call, UserAddr(0), 2, out, 0)),
            Err(STATUS_NO_MORE_ENTRIES)
        );

        // The older structure ends at StateFlags: nothing past it is written.
        page.borrow_mut().bytes.fill(0xCC);
        set_cb(DISPLAY_DEVICE_STATE_END_W as u32);
        assert_eq!(
            with_call(|call| enum_display_devices(call, UserAddr(0), 0, out, 0)),
            Ok(STATUS_SUCCESS)
        );
        assert_eq!(page.borrow().bytes[DISPLAY_DEVICE_STATE_END_W], 0xCC);
        set_cb(DISPLAY_DEVICE_STATE_END_W as u32 - 1);
        assert_eq!(
            with_call(|call| enum_display_devices(call, UserAddr(0), 0, out, 0)),
            Err(STATUS_INVALID_PARAMETER)
        );

        // The primary display's monitors.
        set_cb(840);
        page.borrow_mut().bytes[0x800..0x800 + 26]
            .copy_from_slice(&utf16_bytes_z("\\\\.\\display1"));
        assert_eq!(
            with_call(|call| enum_display_devices(call, UserAddr(0x1800), 0, out, 0)),
            Ok(STATUS_SUCCESS)
        );
        let device = DisplayDeviceW::from_bytes(&page.borrow().bytes[..840]).unwrap();
        assert_eq!(
            &device.device_name.as_bytes()[..44],
            &utf16_bytes_z("\\\\.\\DISPLAY1\\Monitor0")[..]
        );
        assert_eq!(
            with_call(|call| enum_display_devices(call, UserAddr(0x1800), 1, out, 0)),
            Err(STATUS_NO_MORE_ENTRIES)
        );
        page.borrow_mut().bytes[0x800..0x800 + 26]
            .copy_from_slice(&utf16_bytes_z("\\\\.\\DISPLAY9"));
        assert_eq!(
            with_call(|call| enum_display_devices(call, UserAddr(0x1800), 0, out, 0)),
            Err(STATUS_INVALID_PARAMETER)
        );
    }

    /// The monitors: the one, the whole screen, cut by the clip; a clip that misses it visits none.
    #[test]
    fn the_monitors_are_the_screen() {
        let screen = Rect {
            left: 0,
            top: 0,
            right: 1024,
            bottom: 768,
        };
        let mut out = [(0, Rect::default()); 2];
        assert_eq!(monitors_in(None, screen, &mut out), 1);
        assert_eq!(out[0], (PRIMARY_MONITOR_HANDLE, screen));
        let clip = Rect {
            left: -50,
            top: 10,
            right: 100,
            bottom: 100,
        };
        assert_eq!(monitors_in(Some(clip), screen, &mut out), 1);
        assert_eq!(
            out[0].1,
            Rect {
                left: 0,
                top: 10,
                right: 100,
                bottom: 100
            }
        );
        let far = Rect {
            left: -10000,
            top: -10000,
            right: -9999,
            bottom: -9999,
        };
        assert_eq!(monitors_in(Some(far), screen, &mut out), 0);
        assert_eq!(
            monitors_in(None, screen, &mut []),
            1,
            "counted, not written"
        );

        // The service: the handle and the rectangle into the arrays, the count through the last
        // pointer; a DC handle naming no DC is refused.
        let (page, _installed) = page();
        let found = UserPtr::<u32>::at(0x1000);
        assert_eq!(
            with_call(|call| enum_display_monitors(
                call,
                Handle(0),
                UserAddr(0),
                UserAddr(0x1100),
                UserAddr(0x1200),
                4,
                found
            )),
            Ok(STATUS_SUCCESS)
        );
        assert_eq!(found.read(), Ok(1));
        assert_eq!(
            UserPtr::<u32>::at(0x1100).read(),
            Ok(PRIMARY_MONITOR_HANDLE)
        );
        assert_eq!(UserPtr::<Rect>::at(0x1200).read(), Ok(screen_rect()));
        assert_eq!(page.borrow().bytes[0x104], 0xCC, "one monitor");
        assert_eq!(
            with_call(|call| enum_display_monitors(
                call,
                Handle(0x44),
                UserAddr(0),
                UserAddr(0x1100),
                UserAddr(0x1200),
                4,
                found
            )),
            Err(STATUS_INVALID_HANDLE)
        );
    }
}
