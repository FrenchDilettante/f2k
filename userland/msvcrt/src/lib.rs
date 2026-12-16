//! msvcrt's user-mode code: the bodies of the C runtime's exports, as Windows 2000's msvcrt.dll
//! (6.1) runs them, over kernel32's exports ([`imports`]: msvcrt imports kernel32 alone), each
//! wrapped once in a safe call ([`kernel32`]).
//!
//! An export here is a cdecl function named `f2k_export_<Name>` (its spec's convention is cdecl),
//! or, for an exported variable, a static of that name ([`data`]): the DLL's module-definition file
//! exports it under its name (build-support/stubs.rs finds them; the export spec declares it
//! `impl = { native = "<Name>" }`, a variable `data = true`). The exports taking variable
//! arguments are thunks handing their arguments' address to a body here ([`stdio`]); the exception
//! handling and setjmp exports, and the compiler's _ftol, are assembly (src/seh.s and src/math.s,
//! linked into the DLL). The DLL (src/main.rs) links this library; the host tests run its code
//! against [`imports`]' stand-ins.
//!
//! The areas: program start-up and exit ([`startup`]), the per-thread data and the locks
//! ([`thread`]), the allocator ([`heap`]), the descriptors ([`lowio`]), console input ([`conio`]),
//! the streams ([`stdio`]) and the formatter and scanner they share ([`format`], [`float`],
//! [`scan`]), the child processes ([`process`]: the _spawn family, _cwait, system, _popen and
//! _pclose), the locale and the character functions ([`ctype`]), the multibyte code page
//! ([`mbctype`]), strings ([`string`], the span block's strpbrk, strspn and strtok ([`span`])),
//! number conversions ([`convert`]), the floating-point
//! functions ([`math`]), the current directory and full paths ([`directory`]), qsort, rand, abs,
//! time and the broken-down times ([`utility`]), and C++ exception handling ([`eh`], its
//! calling-convention seams in src/seh.s) and run-time type information ([`rtti`]).
//!
//! The exports not written yet are stubs: their generated bodies log the call and fail ([`stub`]).

#![cfg_attr(not(test), no_std)]

pub mod conio;
pub mod convert;
pub mod ctype;
pub mod data;
pub mod directory;
pub mod edge;
pub mod eh;
pub mod float;
pub mod format;
pub mod heap;
pub mod imports;
pub mod kernel32;
pub mod lowio;
pub mod math;
pub mod mbctype;
pub mod process;
pub mod rtti;
pub mod scan;
pub mod span;
pub mod startup;
pub mod stdio;
pub mod string;
pub mod stub;
pub mod thread;
pub mod unwind;
pub mod utility;

/// The registrations above `frame` unwound (their handlers called, the record marked unwinding),
/// for src/seh.s: `_except_handler3` before it runs a handler, longjmp before it jumps. RtlUnwind
/// resumes its caller as from a return.
///
/// # Safety
///
/// `frame` is a registration on the calling thread's chain; `record` is null or the exception's.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn f2k_msvcrt_global_unwind(frame: usize, record: usize) {
    // SAFETY: the caller's contract: a registration on this thread's chain, the record null or the
    // exception's; src/seh.s abandons the frames above it.
    unsafe { kernel32::unwind(frame, record) }
}

/// DLL_PROCESS_DETACH, DLL_PROCESS_ATTACH, DLL_THREAD_ATTACH, DLL_THREAD_DETACH.
const PROCESS_DETACH: u32 = 0;
const PROCESS_ATTACH: u32 = 1;
const THREAD_DETACH: u32 = 3;

/// The DLL's entry point's work, for each reason: the process attach sets up the heap, the
/// per-thread slot and the locks, the descriptors over the standard handles, the C++ top-level
/// exception filter (a C++ exception nothing catches calls terminate), `_iob`'s standard
/// streams, `_acmdln` and `_wcmdln`, the multibyte code page, and `_environ` (FALSE when one
/// cannot be had); a thread's detach frees its data; the process's detach, when the program did
/// not end through exit or _exit, runs what exit would, and puts back the top-level filter the C++
/// one replaced.
pub fn dll_main(reason: u32, _reserved: usize) -> u32 {
    match reason {
        PROCESS_ATTACH => {
            if !heap::initialize() || !thread::initialize() {
                return 0;
            }
            lowio::initialize();
            #[cfg(all(target_arch = "x86", not(test)))]
            eh::install_unhandled_filter();
            data::open_standard_streams();
            startup::initialize_command_line();
            mbctype::initialize();
            startup::initialize_environment() as u32
        }
        THREAD_DETACH => {
            thread::detach_thread();
            1
        }
        PROCESS_DETACH => {
            startup::detach_process();
            #[cfg(all(target_arch = "x86", not(test)))]
            eh::remove_unhandled_filter();
            1
        }
        _ => 1,
    }
}

// The exports' descriptions (`spec`) and the stubbed exports' bodies, generated from exports.toml
// (tools/exportgen; see `stub`).
include!(concat!(env!("OUT_DIR"), "/exports.rs"));
