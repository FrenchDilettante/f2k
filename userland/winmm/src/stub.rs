//! winmm's stub routine: where a stubbed export's generated body goes (`spec`'s entries and the
//! bodies are generated from exports.toml), and where an implemented export's code will go on a
//! path it does not handle yet, with its own reason (see kernel32's `stub`, whose design this
//! shares).
//!
//! The call is logged through ntdll's DbgPrint (the kernel writes it to COM1: `F2K: debug: stub
//! winmm.<Export>(<every argument>): <reason>`, see `rtl::stub`), a string argument read where the
//! probe finds it readable, then fails as the export fails: its failure value, the last error
//! ERROR_CALL_NOT_IMPLEMENTED. An export that returns nothing (`void`) has no failure to report:
//! it returns. An export that cannot fail (`never`) ends in a panic instead, as a panic in the
//! system DLLs' code does: Windows 2000's winmm imports neither kernel32's RaiseException nor
//! ntdll's raises.

use core::ffi::CStr;

use rtl::stub::Entry;

use crate::imports::{self, Probed};

// The binding of rtl::stub's routine to this DLL's own imports: advapi32's is the same by design.
// jscpd:ignore-start
/// winmm's imports, as the stub routine (`rtl::stub`'s) reaches them.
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

    fn cannot_fail(entry: &Entry) -> ! {
        panic!("{}.{}: not implemented", entry.dll, entry.name)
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

    /// PlaySoundW's generated body logs its arguments (the sound name as text) and answers FALSE,
    /// the last error ERROR_CALL_NOT_IMPLEMENTED: with no audio device the call fails gracefully,
    /// so a program that plays a sound on an event carries on.
    #[test]
    fn play_sound_w_logs_its_call_and_fails() {
        let sound: Vec<u16> = "chord.wav\0".encode_utf16().collect();
        // SAFETY: the generated body (stdcall), given a NUL-terminated sound name.
        let result = unsafe { crate::f2k_stub_PlaySoundW(sound.as_ptr() as usize, 0, 0x2_0000) };
        assert_eq!(result, 0, "FALSE");
        assert_eq!(LAST_ERROR.with(|error| error.get()), 120);
        let printed = DEBUG_PRINTS.with(|prints| prints.borrow().clone());
        assert_eq!(
            printed,
            [
                "stub winmm.PlaySoundW(pszSound=\"chord.wav\", hmod=0, fdwSound=0x20000): \
              F2K has no audio device\n"
            ]
        );
    }
}
