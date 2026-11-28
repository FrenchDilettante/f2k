//! kernel32's stub routine: where a stubbed export's generated body goes (`spec`'s entries and the
//! bodies are generated from exports.toml), and where an implemented export's code goes on a path
//! it does not handle yet, with its own reason:
//!
//! ```ignore
//! if flags & FILE_FLAG_OVERLAPPED != 0 {
//!     return unsafe { stub::stubbed(&spec::CreateFileW, "K32-9: overlapped I/O", &[name as u64, ...]) };
//! }
//! ```
//!
//! Either way the call is logged through ntdll's DbgPrint (the kernel writes it to COM1: `F2K:
//! debug: stub kernel32.<Export>(<every argument>): <reason>`, see `rtl::stub`), then fails as the
//! export fails: its failure value, the last error ERROR_CALL_NOT_IMPLEMENTED, as Windows 95's
//! kernel32 answered the NT-only calls it exported. An export that returns nothing (`void`) has no
//! failure to report: it returns, its last error untouched. An export that cannot fail (`never`)
//! raises STATUS_NOT_IMPLEMENTED instead.

use core::ffi::CStr;

use rtl::pod::Pod;
// STATUS_NOT_IMPLEMENTED: what a stub that cannot fail raises.
use rtl::status::STATUS_NOT_IMPLEMENTED;
use rtl::stub::{Entry, Memory};

use crate::base::CURRENT_PROCESS;
use crate::nt;
use crate::ntcall::{self, Destination};

/// The calling process's memory, as NtQueryVirtualMemory describes it: a page can be read when it
/// is committed and accessible. The lowest 64 KiB are never mapped.
struct Mapped;

// SAFETY: true only for a committed, accessible page, as NtQueryVirtualMemory describes it.
unsafe impl Memory for Mapped {
    fn readable(&self, address: usize) -> bool {
        if address < rtl::stub::LOWEST_MAPPED {
            return false;
        }
        // MEMORY_BASIC_INFORMATION's seven dwords: State and Protect are the fifth and sixth.
        let mut info = [0u32; 7];
        let queried = ntcall::query_virtual_memory(
            CURRENT_PROCESS,
            address,
            Destination::of(info.as_bytes_mut()),
        );
        queried.is_ok() && rtl::stub::readable(info[4], info[5])
    }
}

/// kernel32's own calls, as the stub routine (`rtl::stub`'s) reaches them.
struct Imports;

impl rtl::stub::Imports for Imports {
    type Memory = Mapped;

    const MEMORY: Mapped = Mapped;

    fn debug_print(line: &CStr) {
        // SAFETY: ntdll's export; the format and the line are NUL-terminated.
        unsafe { nt::DbgPrint(c"%s".as_ptr().cast(), line.as_ptr().cast::<u8>()) };
    }

    fn set_last_error(code: u32) {
        crate::base::set_last_error(code);
    }

    fn cannot_fail(_: &Entry) -> ! {
        ntcall::raise_status(STATUS_NOT_IMPLEMENTED)
    }
}

/// Log the call to `entry` with `args` (one value per argument, in order) and `reason`, then fail
/// as `entry` fails.
///
/// # Safety
///
/// `args` are the caller's arguments, read as `entry`'s kinds say (a string's pointer is read
/// where its pages can be read).
pub unsafe fn stubbed(entry: &Entry, reason: &str, args: &[u64]) -> u32 {
    rtl::stub::stubbed::<Imports>(entry, reason, args)
}
