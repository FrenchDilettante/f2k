//! ntoskrnl.exe's exports a legacy driver calls (`kernel/exports.toml`'s natives): each one's
//! `f2k_export_<name>` body, in the export's calling convention (stdcall but where the DDK says
//! otherwise: IofCompleteRequest is fastcall, _vsnprintf cdecl), over the I/O manager
//! ([`super::io`]). The kernel's image exports them by name at Windows 2000's ordinals; the
//! `.sys` loader snaps a driver's imports to them ([`super::loader`]).

#[cfg(target_arch = "x86")]
pub use target::*;

/// The largest MaximumLength RtlInitUnicodeString gives a string: the even bytes a USHORT holds.
const MAX_USTRING: usize = 0xFFFE;

/// RtlInitUnicodeString's counts for a string of `units` units before its NUL: its Length and its
/// MaximumLength (the NUL's room too), in bytes. A string too long for a UNICODE_STRING is clamped
/// as Windows clamps it (Length 0xFFFC, MaximumLength 0xFFFE), where a 16-bit sum overflowed.
pub fn unicode_lengths(units: usize) -> (u16, u16) {
    let length = units.saturating_mul(2).min(MAX_USTRING - 2);
    (length as u16, (length + 2) as u16)
}

/// RtlCompareMemory's core: the leading bytes two buffers share — the count of equal bytes
/// before the first mismatch, the buffers' whole length when every byte matches, none when
/// there is nothing to compare.
pub fn compare_memory(source1: &[u8], source2: &[u8]) -> usize {
    source1
        .iter()
        .zip(source2.iter())
        .take_while(|(a, b)| a == b)
        .count()
}

#[cfg(target_arch = "x86")]
mod target {
    use super::super::io;
    use super::super::ntddk::UnicodeString;
    use crate::status::*;

    /// The status a body returns: its code's bits, as an NTSTATUS's.
    fn status(result: Result<(), NtStatus>) -> i32 {
        match result {
            Ok(()) => STATUS_SUCCESS.0 as i32,
            Err(status) => status.0 as i32,
        }
    }

    // --- Io ---------------------------------------------------------------------------------
    //
    // IoCreateDevice's body is the FSD contract's, in dev/exports.rs beside the other
    // file-system-slice entry points.

    /// IoDeleteDevice(DeviceObject).
    #[no_mangle]
    pub extern "stdcall" fn f2k_export_IoDeleteDevice(device: u32) {
        // SAFETY: the export's contract: a device of the driver's, unchecked, as Windows takes it:
        // a bad one faults the kernel on the driver's behalf.
        unsafe { io::delete_device(device) };
    }

    /// IoCreateSymbolicLink(SymbolicLinkName, DeviceName).
    #[no_mangle]
    pub extern "stdcall" fn f2k_export_IoCreateSymbolicLink(link: u32, target: u32) -> i32 {
        // SAFETY: the export's contract: the driver's UNICODE_STRINGs, unchecked, as Windows takes
        // it: a bad one faults the kernel on the driver's behalf.
        let link = unsafe { io::counted(link) };
        // SAFETY: as above.
        let target = unsafe { io::counted(target) };
        status(io::create_link(link, target))
    }

    /// IoDeleteSymbolicLink(SymbolicLinkName).
    #[no_mangle]
    pub extern "stdcall" fn f2k_export_IoDeleteSymbolicLink(link: u32) -> i32 {
        // SAFETY: the export's contract: the driver's UNICODE_STRING, unchecked, as Windows takes
        // it: a bad one faults the kernel on the driver's behalf.
        status(io::delete_link(unsafe { io::counted(link) }))
    }

    /// IofCompleteRequest(Irp, PriorityBoost), fastcall: the IRP completed up its stack, its
    /// waiting sender woken with the PriorityBoost as its wake's increment.
    #[no_mangle]
    pub extern "fastcall" fn f2k_export_IofCompleteRequest(irp: u32, boost: i8) {
        // SAFETY: the export's contract: an IRP the driver was sent, unchecked, as Windows takes
        // it: a bad one faults the kernel on the driver's behalf.
        unsafe { io::complete_irp(irp, boost) };
    }

    /// IoGetCurrentProcess: the current process's stand-in (PsGetCurrentProcess is the DDK's
    /// macro over it).
    #[no_mangle]
    pub extern "stdcall" fn f2k_export_IoGetCurrentProcess() -> u32 {
        io::current_process()
    }

    // --- Ps, Ke, Ex -------------------------------------------------------------------------

    /// PsGetCurrentProcessId: the current process's client id.
    #[no_mangle]
    pub extern "stdcall" fn f2k_export_PsGetCurrentProcessId() -> u32 {
        io::current_process_id()
    }

    /// PsGetCurrentThreadId: the running thread's client id.
    #[no_mangle]
    pub extern "stdcall" fn f2k_export_PsGetCurrentThreadId() -> u32 {
        io::current_thread_id()
    }

    /// KeGetCurrentThread: the running thread's stand-in (PsGetCurrentThread is the DDK's macro
    /// over it).
    #[no_mangle]
    pub extern "stdcall" fn f2k_export_KeGetCurrentThread() -> u32 {
        io::current_thread()
    }

    /// KeQueryTimeIncrement: the clock time increment in 100 ns units — the interval timer's
    /// period in effect, the same value HalSetTimeIncrement returns.
    #[no_mangle]
    pub extern "stdcall" fn f2k_export_KeQueryTimeIncrement() -> u32 {
        crate::hal::exports::query_time_increment(&*crate::hal::PLATFORM)
    }

    /// ExGetPreviousMode: the mode the current request came from.
    #[no_mangle]
    pub extern "stdcall" fn f2k_export_ExGetPreviousMode() -> u8 {
        io::previous_mode()
    }

    /// PsInitialSystemProcess, a variable: the System process's stand-in. An atomic with a
    /// plain u32's layout, so a driver reads it as the DDK's `PEPROCESS` with a plain load (an
    /// acquire load on x86); the kernel's one store publishes it with release ordering, after the
    /// stand-in it names is made, so a driver on any processor that reads the address sees the
    /// zeroed stand-in behind it.
    #[no_mangle]
    pub static f2k_export_PsInitialSystemProcess: core::sync::atomic::AtomicU32 =
        core::sync::atomic::AtomicU32::new(0);

    /// Point PsInitialSystemProcess at the System process's stand-in. Once, at boot.
    pub fn init() {
        f2k_export_PsInitialSystemProcess
            .store(io::system_process(), core::sync::atomic::Ordering::Release);
    }

    // --- Rtl --------------------------------------------------------------------------------

    /// RtlCompareMemory(Source1, Source2, Length): the leading bytes the two buffers share, up
    /// to Length — Length when all match, 0 when there is nothing to compare.
    #[no_mangle]
    pub extern "stdcall" fn f2k_export_RtlCompareMemory(
        source1: *const u8,
        source2: *const u8,
        length: u32,
    ) -> u32 {
        if length == 0 {
            return 0;
        }
        // SAFETY: the export's contract: the driver's two buffers of `length` bytes, unchecked,
        // as Windows takes it: a bad one faults the kernel on the driver's behalf.
        let first = unsafe { core::slice::from_raw_parts(source1, length as usize) };
        // SAFETY: as above.
        let second = unsafe { core::slice::from_raw_parts(source2, length as usize) };
        super::compare_memory(first, second) as u32
    }

    /// RtlInitUnicodeString(DestinationString, SourceString): the string counted up to its NUL,
    /// its room the NUL's too; NULL counts nothing.
    #[no_mangle]
    pub extern "stdcall" fn f2k_export_RtlInitUnicodeString(
        destination: *mut UnicodeString,
        source: u32,
    ) {
        // SAFETY: the export's contract: the driver's string, unchecked, as Windows takes it: a bad
        // one faults the kernel on the driver's behalf.
        let units = unsafe { io::terminated(source) };
        let (length, maximum_length) = super::unicode_lengths(units.len());
        // SAFETY: the driver's string to fill.
        unsafe {
            *destination = UnicodeString {
                length,
                maximum_length: if source == 0 { 0 } else { maximum_length },
                buffer: source,
            };
        }
    }

    /// RTL_REGISTRY_ABSOLUTE, and the flag RtlWriteRegistryValue's RelativeTo may carry.
    const RTL_REGISTRY_ABSOLUTE: u32 = 0;
    const RTL_REGISTRY_OPTIONAL: u32 = 0x8000_0000;

    /// RtlWriteRegistryValue(RelativeTo, Path, ValueName, ValueType, ValueData, ValueLength): an
    /// absolute path's key (which must exist) given the value. The other roots are the stub path.
    #[no_mangle]
    pub extern "stdcall" fn f2k_export_RtlWriteRegistryValue(
        relative_to: u32,
        path: u32,
        value_name: u32,
        value_type: u32,
        data: *const u8,
        length: u32,
    ) -> i32 {
        if relative_to & !RTL_REGISTRY_OPTIONAL != RTL_REGISTRY_ABSOLUTE {
            crate::dbgprint::unhandled(
                "ntoskrnl",
                "RtlWriteRegistryValue",
                format_args!("RelativeTo={relative_to:#x}"),
                format_args!("a path relative to another root than the registry's own"),
            );
            return STATUS_NOT_IMPLEMENTED.0 as i32;
        }
        let bytes: &[u8] = if data.is_null() || length == 0 {
            &[]
        } else {
            // SAFETY: the driver's data, `length` bytes of kernel memory.
            unsafe { core::slice::from_raw_parts(data, length as usize) }
        };
        // SAFETY: the export's contract: the driver's strings, unchecked, as Windows takes it: a
        // bad one faults the kernel on the driver's behalf.
        let path = unsafe { io::terminated(path) };
        // SAFETY: as above.
        let value_name = unsafe { io::terminated(value_name) };
        status(io::write_registry_value(
            path, value_name, value_type, bytes,
        ))
    }

    /// _vsnprintf(buffer, count, format, argptr), cdecl: the C runtime's conversions
    /// (`rtl::printf`, DbgPrint's) over the driver's va_list, placed as the C runtime places them
    /// ([`io::place`]). A conversion the formatter does not serve is the stub path (-1).
    #[no_mangle]
    pub extern "C" fn f2k_export__vsnprintf(
        buffer: *mut u8,
        count: u32,
        format: *const u8,
        arguments: *const u32,
    ) -> i32 {
        /// The text, as long as a line of the driver's could want it.
        const ROOM: usize = 1024;
        struct Text {
            bytes: [u8; ROOM],
            length: usize,
            over: bool,
        }
        impl rtl::printf::Sink for Text {
            fn put(&mut self, bytes: &[u8]) {
                let room = ROOM - self.length;
                let n = bytes.len().min(room);
                self.bytes[self.length..self.length + n].copy_from_slice(&bytes[..n]);
                self.length += n;
                self.over |= n < bytes.len();
            }
        }
        struct VaList(*const u32);
        impl rtl::printf::Args for VaList {
            fn next_u32(&mut self) -> u32 {
                // SAFETY: the driver's argument list, read as far as its format asks.
                let value = unsafe { self.0.read_unaligned() };
                self.0 = self.0.wrapping_add(1);
                value
            }

            fn next_u64(&mut self) -> u64 {
                let low = self.next_u32();
                u64::from(low) | u64::from(self.next_u32()) << 32
            }

            fn next_ptr(&mut self) -> usize {
                self.next_u32() as usize
            }
        }
        struct Kernel;
        // SAFETY: the driver's own arguments, which it vouches for: a bad pointer faults the
        // driver, as on Windows, whose _vsnprintf reads them unchecked.
        unsafe impl rtl::stub::Memory for Kernel {
            fn readable(&self, address: usize) -> bool {
                address >= rtl::stub::LOWEST_MAPPED
            }
        }
        // SAFETY: the export's contract: the driver's format string, unchecked, as Windows takes
        // it: a bad one faults the kernel on the driver's behalf.
        let format_text = unsafe { io::bytes_terminated(format as u32) };
        let mut text = Text {
            bytes: [0; ROOM],
            length: 0,
            over: false,
        };
        if rtl::printf::format(format_text, &mut VaList(arguments), &Kernel, &mut text).is_err() {
            crate::dbgprint::unhandled(
                "ntoskrnl",
                "_vsnprintf",
                format_args!(
                    "format={:?}",
                    core::str::from_utf8(format_text).unwrap_or("?")
                ),
                format_args!("a conversion the formatter does not serve"),
            );
            return -1;
        }
        if buffer.is_null() {
            return -1;
        }
        // SAFETY: the driver's buffer, `count` bytes.
        let out = unsafe { core::slice::from_raw_parts_mut(buffer, count as usize) };
        if text.over {
            io::place(out, &text.bytes[..text.length]);
            return -1;
        }
        io::place(out, &text.bytes[..text.length])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A string's counts: its bytes and its NUL's; past a UNICODE_STRING's room, the clamp
    /// (where 0x7FFF units overflowed `length + 2`, and 0x8000 `units * 2`).
    #[test]
    fn rtl_init_unicode_string_clamps_a_long_string() {
        assert_eq!(unicode_lengths(0), (0, 2));
        assert_eq!(unicode_lengths(5), (10, 12));
        assert_eq!(unicode_lengths(0x7FFD), (0xFFFA, 0xFFFC));
        assert_eq!(unicode_lengths(0x7FFE), (0xFFFC, 0xFFFE));
        assert_eq!(unicode_lengths(0x7FFF), (0xFFFC, 0xFFFE));
        assert_eq!(unicode_lengths(0x8000), (0xFFFC, 0xFFFE));
        assert_eq!(unicode_lengths(usize::MAX), (0xFFFC, 0xFFFE));
    }

    /// RtlCompareMemory: equal buffers compare their whole length; the answer is the first
    /// mismatch's position, wherever it falls; nothing to compare answers 0.
    #[test]
    fn rtl_compare_memory_counts_the_leading_equal_bytes() {
        assert_eq!(compare_memory(b"", b""), 0);
        assert_eq!(compare_memory(b"abc", b"abc"), 3);
        assert_eq!(compare_memory(b"abc", b"abd"), 2);
        assert_eq!(compare_memory(b"abc", b"xbc"), 0);
        assert_eq!(compare_memory(b"abc", b"ab"), 2);
        let buffer = [0xAA; 64];
        assert_eq!(compare_memory(&buffer, &buffer), 64);
        let mut differing = buffer;
        differing[63] = 0x55;
        assert_eq!(compare_memory(&buffer, &differing), 63);
        differing[0] = 0x55;
        assert_eq!(compare_memory(&buffer, &differing), 0);
    }
}
