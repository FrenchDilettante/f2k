//! shell32's stub routine: where a stubbed export's generated body goes (`spec`'s entries and the
//! bodies are generated from exports.toml), and where an implemented export's code will go on a
//! path it does not handle yet, with its own reason (see kernel32's `stub`, whose design this
//! shares).
//!
//! The call is logged through ntdll's DbgPrint (the kernel writes it to COM1: `F2K: debug: stub
//! shell32.<Export>(<every argument>): <reason>`, see `rtl::stub`), a string argument read where
//! the probe finds it readable, then fails as the export fails: its failure value, the last error
//! ERROR_CALL_NOT_IMPLEMENTED. An export that returns nothing (`void`) has no failure to report:
//! it returns. An export that cannot fail (`never`) raises STATUS_NOT_IMPLEMENTED instead, through
//! kernel32's RaiseException (noncontinuable).

use core::ffi::CStr;

// EXCEPTION_NONCONTINUABLE: what a stub that cannot fail raises STATUS_NOT_IMPLEMENTED as.
use rtl::seh::EXCEPTION_NONCONTINUABLE;
use rtl::status::STATUS_NOT_IMPLEMENTED;
use rtl::stub::Entry;

use crate::imports::{self, Probed};

// The binding of rtl::stub's routine to this DLL's own imports: advapi32's is the same by design.
// jscpd:ignore-start
/// shell32's imports, as the stub routine (`rtl::stub`'s) reaches them.
struct Imports;

impl rtl::stub::Imports for Imports {
    type Memory = Probed;

    const MEMORY: Probed = Probed;

    fn debug_print(line: &CStr) {
        imports::debug_print(line);
    }

    fn set_last_error(code: u32) {
        imports::set_last_error(code);
    }

    fn cannot_fail(_: &Entry) -> ! {
        imports::raise_exception(STATUS_NOT_IMPLEMENTED, EXCEPTION_NONCONTINUABLE, &[]);
        // A noncontinuable exception does not resume its raiser.
        unreachable!()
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
// jscpd:ignore-end

#[cfg(test)]
mod tests {
    use crate::imports::host::{DEBUG_PRINTS, LAST_ERROR};

    /// ShellAboutW's generated body logs its arguments (the strings as text) and answers FALSE,
    /// the last error ERROR_CALL_NOT_IMPLEMENTED.
    #[test]
    fn shell_about_logs_its_call_and_fails() {
        let app: Vec<u16> = "Calculator\0".encode_utf16().collect();
        // SAFETY: the generated body (stdcall), given a NUL-terminated title and no other text.
        let result = unsafe { crate::f2k_stub_ShellAboutW(0x44, app.as_ptr() as usize, 0, 0x2C) };
        assert_eq!(result, 0, "FALSE");
        assert_eq!(LAST_ERROR.with(|error| error.get()), 120);
        let printed = DEBUG_PRINTS.with(|prints| prints.borrow().clone());
        assert_eq!(
            printed,
            [
                "stub shell32.ShellAboutW(hWnd=0x44, szApp=\"Calculator\", szOtherStuff=NULL, \
                 hIcon=0x2C): not yet implemented\n"
            ]
        );
    }
}
