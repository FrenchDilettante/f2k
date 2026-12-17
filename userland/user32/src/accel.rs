//! Keyboard accelerators: LoadAcceleratorsW and LoadAcceleratorsA, CreateAcceleratorTableW and
//! CreateAcceleratorTableA, CopyAcceleratorTableW and CopyAcceleratorTableA,
//! DestroyAcceleratorTable, TranslateAcceleratorW and TranslateAcceleratorA, over win32k's
//! accelerator services ([`imports`]).
//!
//! A table is a win32k object. LoadAccelerators reads an ACCELERATORS resource here, as Windows
//! 2000's user32 does (rtl::accel's ACCELTABLEENTRY: a character entry's key an ANSI character,
//! which becomes the table's UTF-16 unit), and has the kernel make the table, naming the resource
//! (its data's address): a resource loaded before answers the same table, until
//! DestroyAcceleratorTable has been called as often (the accel fixture's capture, and Windows'
//! documentation of DestroyAcceleratorTable's answer).
//!
//! TranslateAccelerator hands the message to win32k, which matches it against the table and sends
//! the window its WM_COMMAND (and WM_INITMENU and WM_INITMENUPOPUP when the window's menu holds the
//! command), queued for the window's thread: user32 receives them before it returns, so the window
//! procedure sees them during the call, as on Windows 2000. The A form converts a character
//! message's character from the ANSI code page first; CreateAcceleratorTableA converts a character
//! entry's key from it (rewriting the caller's array as it goes), and CopyAcceleratorTableA
//! converts one back, into the key's low byte.
//!
//! CreateAcceleratorTable makes a table of the caller's `count` entries as given and answers NULL
//! for no entries, a negative count or a null array, the last error left alone. A table's entries
//! keep their fVirt, the last-entry flag (0x80) included: the copy reads them back with the flag
//! dropped, and the translation walks them only up to the first flag.

use rtl::accel::{Accel, AccelTableEntry, ACCEL_LAST, FVIRTKEY};
use rtl::edge::{InBuf, OutBuf};
use rtl::user::{Msg, WM_CHAR, WM_SYSCHAR};

use crate::imports::{self, HeapBlock, ResourceName};
use crate::{failed, failed_with, window_error, ERROR_NOT_ENOUGH_MEMORY};

/// RT_ACCELERATOR: an accelerator table's resource type.
const RT_ACCELERATOR: u16 = 9;

/// A table's entries in a buffer of this DLL's, on the process heap and as long as the table:
/// user32 sets no bound of its own on a table's length, as Windows 2000's sets none (its tables
/// are as long as their resources or their callers' arrays; the window manager's own bound is the
/// only one).
struct Entries {
    block: HeapBlock,
    count: usize,
}

impl Entries {
    /// Room for `count` entries, zeroed; none, ERROR_NOT_ENOUGH_MEMORY the last error, when the
    /// heap has none or their bytes overflow the allocation's size (a count near i32::MAX wraps
    /// the byte count on a 32-bit target).
    fn new(count: usize) -> Option<Self> {
        let Some(bytes) = count.checked_mul(core::mem::size_of::<Accel>()) else {
            return failed(ERROR_NOT_ENOUGH_MEMORY);
        };
        let Some(block) = HeapBlock::new(bytes) else {
            return failed(ERROR_NOT_ENOUGH_MEMORY);
        };
        Some(Entries { block, count })
    }

    /// The entries.
    fn as_mut_slice(&mut self) -> &mut [Accel] {
        &mut self.block.values_mut()[..self.count]
    }
}

/// The UTF-16 unit of an ANSI character (the ANSI code page's, through ntdll).
fn wide_of(byte: u8) -> u16 {
    let mut unit = [0u16; 1];
    imports::multi_byte_to_unicode(&mut unit, &[byte]);
    unit[0]
}

/// The ANSI character of a UTF-16 unit (the ANSI code page's, through ntdll).
fn narrow_of(unit: u16) -> u16 {
    let mut byte = [0u8; 1];
    imports::unicode_to_multi_byte(&mut byte, &[unit]);
    u16::from(byte[0])
}

/// CopyAcceleratorTableA's character key: the UTF-16 unit's ANSI character in the key's low byte,
/// its high byte kept (the euro sign 0x20AC reads back as 0x2080).
fn narrow_key(key: u16) -> u16 {
    (key & 0xFF00) | narrow_of(key)
}

// --- LoadAccelerators
// ------------------------------------------------------------------------------

/// LoadAcceleratorsW: the table the module's ACCELERATORS resource `name` describes (NULL: the
/// program's module), the same one for every load until destroyed as often; NULL with the last
/// error when the module has no such resource.
///
/// # Safety
///
/// `name` is a resource number (its high word zero) or the address of a NUL-terminated UTF-16
/// string, as for the platform's.
#[unsafe(export_name = "f2k_export_LoadAcceleratorsW")]
pub unsafe extern "system" fn load_accelerators_w(instance: usize, name: *const u16) -> usize {
    // SAFETY: the caller's contract.
    unsafe { load_accelerators(instance, ResourceName::Wide(name as usize)) }
}

/// LoadAcceleratorsA: LoadAcceleratorsW's, the name an ANSI string or a number.
///
/// # Safety
///
/// As LoadAcceleratorsW's, the string ANSI.
#[unsafe(export_name = "f2k_export_LoadAcceleratorsA")]
pub unsafe extern "system" fn load_accelerators_a(instance: usize, name: *const u8) -> usize {
    // SAFETY: the caller's contract.
    unsafe { load_accelerators(instance, ResourceName::Narrow(name as usize)) }
}

/// LoadAccelerators's core: the resource found and read, its entries converted, the table made
/// (or the one loaded before answered).
///
/// # Safety
///
/// A string `name` is the caller's NUL-terminated string.
unsafe fn load_accelerators(instance: usize, name: ResourceName) -> usize {
    // SAFETY: the caller's contract.
    let Some(found) = (unsafe { imports::find_named_resource(instance, RT_ACCELERATOR, name) })
    else {
        return 0;
    };
    let Some(data) = imports::resource_data(instance, found) else {
        return 0;
    };
    let Some(mut entries) = Entries::new(AccelTableEntry::entries(data).count()) else {
        return 0;
    };
    let entries = entries.as_mut_slice();
    for (slot, entry) in entries.iter_mut().zip(AccelTableEntry::entries(data)) {
        let virt = (entry.flags & 0x7F) as u8;
        let key = if virt & FVIRTKEY == 0 && entry.ansi < 0x100 {
            wide_of(entry.ansi as u8)
        } else {
            entry.ansi
        };
        *slot = Accel {
            virt,
            pad: 0,
            key,
            cmd: entry.id,
        };
    }
    failed_with(
        imports::create_accelerator_table(entries, instance, data.as_ptr() as usize),
        window_error,
    )
    .unwrap_or(0)
}

// --- The table
// -------------------------------------------------------------------------------------

/// CreateAcceleratorTableW: a table of the caller's `count` entries as given, the process's own;
/// NULL for no entries, a negative count or a null array, the last error left alone.
///
/// # Safety
///
/// `entries` is the caller's array of `count` ACCELs, as for the platform's.
#[unsafe(export_name = "f2k_export_CreateAcceleratorTableW")]
pub unsafe extern "system" fn create_accelerator_table_w(
    entries: *const Accel,
    count: i32,
) -> usize {
    // SAFETY: the caller's contract.
    unsafe { create_table(entries, count, false) }
}

/// CreateAcceleratorTableA: CreateAcceleratorTableW's, a character entry's key an ANSI character:
/// the caller's array is rewritten with the widened keys, and the table holds them.
///
/// # Safety
///
/// As CreateAcceleratorTableW's.
#[unsafe(export_name = "f2k_export_CreateAcceleratorTableA")]
pub unsafe extern "system" fn create_accelerator_table_a(
    entries: *const Accel,
    count: i32,
) -> usize {
    // SAFETY: the caller's contract; the A form rewrites the caller's character keys in place.
    unsafe { create_table(entries, count, true) }
}

/// CreateAcceleratorTable's core: with `ansi`, the caller's character entries' keys widened in
/// place first (the low byte of the key through the ANSI code page); then the entries copied into
/// a buffer of this DLL's, as they stand, and the table made of them.
///
/// # Safety
///
/// As CreateAcceleratorTableW's.
unsafe fn create_table(entries: *const Accel, count: i32, ansi: bool) -> usize {
    if count <= 0 || entries.is_null() {
        return 0;
    }
    // SAFETY: the caller's contract.
    let given = unsafe { InBuf::new(entries, count as usize) };
    if ansi {
        for index in 0..given.len() {
            // SAFETY: the caller's entry `index`, read and written once.
            let entry = unsafe { entries.cast_mut().add(index) };
            // SAFETY: as above.
            let mut value = unsafe { entry.read_unaligned() };
            if value.virt & FVIRTKEY == 0 {
                value.key = wide_of(value.key as u8);
                // SAFETY: as above.
                unsafe { entry.write_unaligned(value) };
            }
        }
    }
    let Some(mut local) = Entries::new(given.len()) else {
        return 0;
    };
    let local = local.as_mut_slice();
    for (slot, entry) in local.iter_mut().zip(given.iter()) {
        *slot = entry;
    }
    failed_with(imports::create_accelerator_table(local, 0, 0), window_error).unwrap_or(0)
}

/// CopyAcceleratorTableW: with no buffer the table's entry count; else as many of its entries as
/// the buffer's `count` takes, their number. 0 with ERROR_INVALID_ACCEL_HANDLE for a handle naming
/// no table.
///
/// # Safety
///
/// `entries` is null or the caller's buffer of `count` ACCELs, as for the platform's.
#[unsafe(export_name = "f2k_export_CopyAcceleratorTableW")]
pub unsafe extern "system" fn copy_accelerator_table_w(
    table: usize,
    entries: *mut Accel,
    count: i32,
) -> i32 {
    // SAFETY: the caller's contract.
    let buffer = unsafe { OutBuf::optional(entries, count.max(0) as usize) };
    copy_table(table, buffer, |key| key)
}

/// CopyAcceleratorTableA: CopyAcceleratorTableW's, a character entry's key converted to the ANSI
/// code page.
///
/// # Safety
///
/// As CopyAcceleratorTableW's.
#[unsafe(export_name = "f2k_export_CopyAcceleratorTableA")]
pub unsafe extern "system" fn copy_accelerator_table_a(
    table: usize,
    entries: *mut Accel,
    count: i32,
) -> i32 {
    // SAFETY: the caller's contract.
    let buffer = unsafe { OutBuf::optional(entries, count.max(0) as usize) };
    copy_table(table, buffer, narrow_key)
}

/// CopyAcceleratorTable's core: the entries copied into a buffer of this DLL's (as long as the
/// table or the caller's buffer, the shorter), the last-entry flag dropped and a character
/// entry's key through `key`, then into the caller's.
fn copy_table(table: usize, buffer: Option<OutBuf<'_, Accel>>, key: impl Fn(u16) -> u16) -> i32 {
    let Some(length) = failed_with(imports::copy_accelerator_table(table, None), window_error)
    else {
        return 0;
    };
    let Some(mut buffer) = buffer else {
        return length as i32;
    };
    let Some(mut local) = Entries::new(buffer.len().min(length as usize)) else {
        return 0;
    };
    let local = local.as_mut_slice();
    let Some(copied) = failed_with(
        imports::copy_accelerator_table(table, Some(local)),
        window_error,
    ) else {
        return 0;
    };
    let copied = (copied as usize).min(local.len());
    for entry in &mut local[..copied] {
        // The last-entry flag is the table's, not the entry's: the copy drops it.
        entry.virt &= !(ACCEL_LAST as u8);
        if entry.virt & FVIRTKEY == 0 {
            entry.key = key(entry.key);
        }
    }
    buffer.put(&local[..copied]);
    copied as i32
}

/// DestroyAcceleratorTable: the table's load count down, the table destroyed with its last load;
/// TRUE then, FALSE while loads remain, or with ERROR_INVALID_ACCEL_HANDLE for a handle naming no
/// table.
#[unsafe(export_name = "f2k_export_DestroyAcceleratorTable")]
pub extern "system" fn destroy_accelerator_table(table: usize) -> i32 {
    failed_with(imports::destroy_accelerator_table(table), window_error)
        .is_some_and(|destroyed| destroyed) as i32
}

// --- TranslateAccelerator
// --------------------------------------------------------------------------

/// TranslateAcceleratorW: the message translated for the window through the table, the messages
/// it sent received; TRUE when it was an accelerator. 0 with ERROR_INVALID_ACCEL_HANDLE for a
/// handle naming no table; a null window translates nothing.
///
/// # Safety
///
/// `msg` is the caller's MSG, as for the platform's.
#[unsafe(export_name = "f2k_export_TranslateAcceleratorW")]
pub unsafe extern "system" fn translate_accelerator_w(
    window: usize,
    table: usize,
    msg: *const Msg,
) -> i32 {
    // SAFETY: the caller's contract: a MSG, read once (at any alignment).
    let msg = unsafe { msg.read_unaligned() };
    translate(window, table, &msg)
}

/// TranslateAcceleratorA: TranslateAcceleratorW's, a character message's character converted
/// from the ANSI code page first.
///
/// # Safety
///
/// As TranslateAcceleratorW's.
#[unsafe(export_name = "f2k_export_TranslateAcceleratorA")]
pub unsafe extern "system" fn translate_accelerator_a(
    window: usize,
    table: usize,
    msg: *const Msg,
) -> i32 {
    // SAFETY: the caller's contract: a MSG, read once (at any alignment).
    let mut msg = unsafe { msg.read_unaligned() };
    if matches!(msg.message, WM_CHAR | WM_SYSCHAR) && msg.wparam < 0x100 {
        msg.wparam = u32::from(wide_of(msg.wparam as u8));
    }
    translate(window, table, &msg)
}

/// TranslateAccelerator's core.
fn translate(window: usize, table: usize, msg: &Msg) -> i32 {
    match failed_with(
        imports::translate_accelerator(window, table, msg),
        window_error,
    ) {
        Some(true) => 1,
        _ => 0,
    }
}

#[cfg(test)]
mod tests {
    use rtl::user::WM_KEYDOWN;
    use rtl::winerror::ERROR_INVALID_ACCEL_HANDLE;

    use super::*;
    use crate::imports::host::{add_resource, LAST_ERROR, PROGRAM, TRANSLATED};

    /// The last-error sentinel a call that leaves the last error alone leaves behind.
    const F2KT_SENTINEL: u32 = 0x2195;

    /// The accel fixture's table 300 (accel.rc), as the resource compiler writes it.
    fn table_300() -> std::vec::Vec<u8> {
        let mut data = std::vec::Vec::new();
        let entries: [(u16, u16, u16); 7] = [
            (0x00, 65, 301),
            (0x00, 3, 302),
            (0x01, 116, 303),
            (0x09, 90, 304),
            (0x11, 88, 305),
            (0x05, 46, 306),
            (0x83, 75, 307),
        ];
        for (flags, ansi, id) in entries {
            for word in [flags, ansi, id, 0] {
                data.extend_from_slice(&word.to_le_bytes());
            }
        }
        data
    }

    /// Loads of one resource share a table until destroyed as often; the entries copy back as the
    /// load section's capture shows them.
    ///
    /// Pins: user32.LoadAcceleratorsW, user32.LoadAcceleratorsA, user32.CopyAcceleratorTableW,
    /// user32.CopyAcceleratorTableA, user32.DestroyAcceleratorTable
    #[test]
    fn loads_share_a_table_and_copy_its_entries() {
        add_resource(PROGRAM, RT_ACCELERATOR, 300, &table_300());
        // SAFETY: resource numbers.
        let (w, a) = unsafe {
            (
                load_accelerators_w(0, 300 as *const u16),
                load_accelerators_a(0, 300 as *const u8),
            )
        };
        assert_ne!(w, 0);
        assert_eq!(a, w);
        // SAFETY: no buffer.
        assert_eq!(
            unsafe { copy_accelerator_table_w(w, core::ptr::null_mut(), 0) },
            7
        );
        let mut entries = [Accel {
            virt: 0xEE,
            pad: 0xEE,
            key: 0xEEEE,
            cmd: 0xEEEE,
        }; 16];
        // SAFETY: the test's buffer of 16.
        assert_eq!(
            unsafe { copy_accelerator_table_a(w, entries.as_mut_ptr(), 3) },
            3
        );
        assert_eq!(
            (entries[1].virt, entries[1].key, entries[1].cmd),
            (0, 3, 302)
        );
        assert_eq!(entries[3].key, 0xEEEE, "past the count: untouched");
        // SAFETY: as above.
        assert_eq!(
            unsafe { copy_accelerator_table_w(w, entries.as_mut_ptr(), 16) },
            7
        );
        assert_eq!(
            (entries[6].virt, entries[6].key),
            (0x03, 75),
            "the last flag dropped"
        );
        // SAFETY: no buffer.
        assert_eq!(
            unsafe { copy_accelerator_table_w(0, core::ptr::null_mut(), 0) },
            0
        );
        assert_eq!(LAST_ERROR.with(|e| e.get()), ERROR_INVALID_ACCEL_HANDLE);
        assert_eq!(destroy_accelerator_table(w), 0);
        assert_eq!(destroy_accelerator_table(w), 1);
        assert_eq!(destroy_accelerator_table(w), 0);
    }

    /// user32 hands the window manager a table as long as its resource or its caller's array, far
    /// past the 128 entries its fixed buffers held, and copies back as many as the caller's
    /// buffer takes, the A forms' characters converted each way.
    #[test]
    fn tables_of_any_length_cross_whole() {
        let mut data = std::vec::Vec::new();
        for index in 0..200u16 {
            let flags = if index == 199 { 0x80 | 0x01 } else { 0x01 };
            for word in [flags, 0x30 + index % 40, 1000 + index, 0] {
                data.extend_from_slice(&word.to_le_bytes());
            }
        }
        add_resource(PROGRAM, RT_ACCELERATOR, 301, &data);
        // SAFETY: a resource number.
        let loaded = unsafe { load_accelerators_w(0, 301 as *const u16) };
        assert_ne!(loaded, 0);
        // SAFETY: no buffer.
        assert_eq!(
            unsafe { copy_accelerator_table_w(loaded, core::ptr::null_mut(), 0) },
            200
        );

        let given: std::vec::Vec<Accel> = (0..300u16)
            .map(|index| Accel {
                virt: 0,
                pad: 0,
                key: if index == 0 { 0x80 } else { 0x41 + index % 26 },
                cmd: index,
            })
            .collect();
        // SAFETY: the test's array of 300.
        let made = unsafe { create_accelerator_table_a(given.as_ptr(), 300) };
        assert_ne!(made, 0);
        let mut back = std::vec![Accel::default(); 400];
        // SAFETY: the test's buffer of 400.
        assert_eq!(
            unsafe { copy_accelerator_table_w(made, back.as_mut_ptr(), 400) },
            300
        );
        assert_eq!(back[0].key, 0x20AC, "cp1252's euro sign, widened");
        assert_eq!((back[299].key, back[299].cmd), (0x41 + 299 % 26, 299));
        assert_eq!(back[300], Accel::default(), "past the table: untouched");
        // SAFETY: as above, 250 of the 400.
        assert_eq!(
            unsafe { copy_accelerator_table_a(made, back.as_mut_ptr(), 250) },
            250
        );
        assert_eq!(
            back[0].key, 0x2080,
            "narrowed into the low byte, high byte kept"
        );
        assert_eq!(destroy_accelerator_table(made), 1);
        assert_eq!(destroy_accelerator_table(loaded), 1);
    }

    /// The create section's capture: no entries, a negative count or a null array answer NULL
    /// with the last error left alone; a table ends at the first entry carrying the last-entry
    /// flag; the entries keep their fVirt's bits below that flag.
    ///
    /// Pins: user32.CreateAcceleratorTableW, user32.CreateAcceleratorTableA,
    /// user32.CopyAcceleratorTableW, user32.TranslateAcceleratorW
    #[test]
    fn created_tables_end_at_the_last_flag_and_keep_their_fvirt_bits() {
        let one = [Accel {
            virt: FVIRTKEY | 0x08,
            pad: 0,
            key: 83,
            cmd: 401,
        }];
        LAST_ERROR.with(|e| e.set(F2KT_SENTINEL));
        // SAFETY: the test's array of one.
        assert_eq!(unsafe { create_accelerator_table_w(one.as_ptr(), 0) }, 0);
        // SAFETY: as above.
        assert_eq!(unsafe { create_accelerator_table_a(one.as_ptr(), 0) }, 0);
        // SAFETY: as above.
        assert_eq!(unsafe { create_accelerator_table_w(one.as_ptr(), -1) }, 0);
        // SAFETY: no array.
        assert_eq!(
            unsafe { create_accelerator_table_w(core::ptr::null(), 1) },
            0
        );
        assert_eq!(
            LAST_ERROR.with(|e| e.get()),
            F2KT_SENTINEL,
            "the last error's sentinel survived each"
        );

        // fVirt's other bits: 0x81, 0x41 and 0xFF read back as 0x01, 0x41 and 0x7F.
        let three = [
            Accel {
                virt: 0x81,
                pad: 0,
                key: 117,
                cmd: 402,
            },
            Accel {
                virt: 0x41,
                pad: 0,
                key: 118,
                cmd: 403,
            },
            Accel {
                virt: 0xFF,
                pad: 0,
                key: 119,
                cmd: 404,
            },
        ];
        // SAFETY: the test's array of three.
        let t = unsafe { create_accelerator_table_w(three.as_ptr(), 3) };
        assert_ne!(t, 0);
        let mut back = [Accel::default(); 16];
        // SAFETY: the test's buffer of 16.
        assert_eq!(
            unsafe { copy_accelerator_table_w(t, back.as_mut_ptr(), 16) },
            3
        );
        assert_eq!(
            (back[0].virt, back[1].virt, back[2].virt),
            (0x01, 0x41, 0x7F)
        );
        assert_eq!((back[0].key, back[0].cmd), (117, 402));
        assert_eq!(destroy_accelerator_table(t), 1);

        // A table whose first entry carries the flag: the copy reads both entries (the flag
        // dropped), but the translation walks only up to it, so F6 translates and F7 does not.
        let marked = [
            Accel {
                virt: 0x81,
                pad: 0,
                key: 0x75, // VK_F6
                cmd: 421,
            },
            Accel {
                virt: FVIRTKEY,
                pad: 0,
                key: 0x76, // VK_F7
                cmd: 422,
            },
        ];
        // SAFETY: the test's array of two.
        let tm = unsafe { create_accelerator_table_w(marked.as_ptr(), 2) };
        assert_ne!(tm, 0);
        // SAFETY: no buffer.
        assert_eq!(
            unsafe { copy_accelerator_table_w(tm, core::ptr::null_mut(), 0) },
            2
        );
        let mut back = [Accel::default(); 4];
        // SAFETY: the test's buffer of 4.
        assert_eq!(
            unsafe { copy_accelerator_table_w(tm, back.as_mut_ptr(), 4) },
            2
        );
        assert_eq!((back[0].virt, back[1].virt), (0x01, 0x01));
        let f6 = Msg {
            hwnd: 1,
            message: WM_KEYDOWN,
            wparam: 0x75,
            ..Msg::default()
        };
        let f7 = Msg { wparam: 0x76, ..f6 };
        // SAFETY: the test's MSGs.
        assert_eq!(unsafe { translate_accelerator_w(1, tm, &f6) }, 1);
        assert_eq!(unsafe { translate_accelerator_w(1, tm, &f7) }, 0);
        assert_eq!(destroy_accelerator_table(tm), 1);
    }

    /// The create section's capture, the A form: the caller's character keys rewritten in place
    /// (the low byte of the key widened: 0x80 to 8364, 0x1241 to 65), the virtual-key entry's
    /// left alone, the table holding the widened keys; the A copy narrows into the key's low
    /// byte (8364 reads back as 8320).
    ///
    /// Pins: user32.CreateAcceleratorTableA, user32.CopyAcceleratorTableW,
    /// user32.CopyAcceleratorTableA, user32.DestroyAcceleratorTable
    #[test]
    fn the_a_form_rewrites_the_callers_character_keys() {
        let ansi = [
            Accel {
                virt: 0,
                pad: 0,
                key: 0x80,
                cmd: 410,
            },
            Accel {
                virt: 0x08, // FCONTROL, no FVIRTKEY: a character entry
                pad: 0,
                key: 97,
                cmd: 411,
            },
            Accel {
                virt: FVIRTKEY,
                pad: 0,
                key: 0x80,
                cmd: 412,
            },
            Accel {
                virt: 0,
                pad: 0,
                key: 0x1241,
                cmd: 413,
            },
        ];
        // SAFETY: the test's array of four.
        let t = unsafe { create_accelerator_table_a(ansi.as_ptr(), 4) };
        assert_ne!(t, 0);
        assert_eq!(
            ansi.iter().map(|e| e.key).collect::<std::vec::Vec<_>>(),
            [8364, 97, 128, 65],
            "the caller's keys after"
        );
        let mut back = [Accel::default(); 16];
        // SAFETY: the test's buffer of 16.
        assert_eq!(
            unsafe { copy_accelerator_table_w(t, back.as_mut_ptr(), 16) },
            4
        );
        assert_eq!(
            back[..4]
                .iter()
                .map(|e| (e.virt, e.key, e.cmd))
                .collect::<std::vec::Vec<_>>(),
            [(0, 8364, 410), (0x08, 97, 411), (1, 128, 412), (0, 65, 413)]
        );
        // SAFETY: the test's buffer of 16.
        assert_eq!(
            unsafe { copy_accelerator_table_a(t, back.as_mut_ptr(), 16) },
            4
        );
        assert_eq!(
            back[..4]
                .iter()
                .map(|e| e.key)
                .collect::<std::vec::Vec<_>>(),
            [8320, 97, 128, 65]
        );
        assert_eq!(destroy_accelerator_table(t), 1);
    }

    /// An entry count whose bytes overflow the allocation's size refuses cleanly: none, with
    /// ERROR_NOT_ENOUGH_MEMORY the last error, where a wrapped byte count would have made a small
    /// block and panicked on the slice's bounds (a count near i32::MAX wraps it on a 32-bit
    /// target).
    ///
    /// Pins: user32.CreateAcceleratorTableW
    #[test]
    fn an_overflowing_entry_count_refuses_cleanly() {
        LAST_ERROR.with(|e| e.set(F2KT_SENTINEL));
        assert!(Entries::new(usize::MAX).is_none());
        assert_eq!(LAST_ERROR.with(|e| e.get()), ERROR_NOT_ENOUGH_MEMORY);
    }

    /// The A form converts a character message's character before the kernel sees it.
    ///
    /// Pins: user32.TranslateAcceleratorA, user32.TranslateAcceleratorW
    #[test]
    fn ansi_translations_convert_the_character() {
        add_resource(PROGRAM, RT_ACCELERATOR, 300, &table_300());
        // SAFETY: a resource number.
        let table = unsafe { load_accelerators_w(0, 300 as *const u16) };
        let msg = Msg {
            hwnd: 0,
            message: WM_CHAR,
            wparam: 0x80,
            ..Msg::default()
        };
        // SAFETY: the test's MSG.
        assert_eq!(unsafe { translate_accelerator_a(0, table, &msg) }, 0);
        let seen = TRANSLATED
            .with(|seen| seen.borrow().last().copied())
            .unwrap();
        assert_eq!(seen.wparam, 0x20AC, "cp1252's euro sign");
        // SAFETY: as above.
        assert_eq!(unsafe { translate_accelerator_w(0, 0, &msg) }, 0);
        assert_eq!(LAST_ERROR.with(|e| e.get()), ERROR_INVALID_ACCEL_HANDLE);
    }
}
