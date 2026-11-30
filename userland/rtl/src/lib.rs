//! The runtime library, as Windows 2000's Rtl: the support code the system DLLs link.
//!
//! What every build shares, host-tested: the status mapping ([`status`]: RtlNtStatusToDosError's
//! table, which kernel32 reports every failed system service through), the code pages and their
//! conversions ([`codepage`], [`cp1252`]), case-insensitive name comparison ([`text`]:
//! RtlUpcaseUnicodeChar's rule), the counted strings ([`string`]: ntdll's
//! RtlAnsiStringToUnicodeString family, which kernel32's narrow calls convert through), the time
//! conversions ([`time`]: ntdll's RtlTimeToTimeFields and RtlTimeFieldsToTime), the bitmaps
//! ([`bitmap`]: ntdll's RtlFindClearBitsAndSet family, kernel32's TLS slots), the critical sections
//! ([`critsec`]: ntdll's RtlEnterCriticalSection family, over the system it is handed), the heaps
//! ([`heap`] over the allocator core [`heapcore`]: ntdll's RtlCreateHeap family), Local and Global
//! memory ([`localmem`]: kernel32's, over ntdll's heap and handle-table calls), the handle tables
//! ([`handles`]: ntdll's RtlAllocateHandle family), the resources and the message tables
//! ([`resource`]: ntdll's LdrFindResource_U family and RtlFindMessage), the message formatter
//! ([`message`]: ntdll's RtlFormatMessage), the version checks ([`version`]: ntdll's
//! VerSetConditionMask and RtlVerifyVersionInfo), the environment blocks ([`env`]: ntdll's
//! RtlSetEnvironmentVariable family), the process parameters block ([`params`]: the
//! kernel's first block and ntdll's RtlCreateProcessParameters share its layout), an image's
//! execution options ([`execution_options`]: ntdll's LdrQueryImageFileExecutionOptions), a
//! thread's stack and first context ([`stack`]: kernel32's BaseCreateStack and ntdll's
//! RtlCreateUserThread share them), the loader's share of a thread's start ([`ldr`]) and the image
//! headers it reads ([`image`]: ntdll's RtlImageNtHeader too), the loader's module lists and export
//! lookups ([`modules`]: ntdll's LdrGetDllHandle family), the console server's message format and
//! rules ([`console`]: kernel32's side and the kernel's stand-in for csrss share them), and
//! structured exception handling's walks ([`seh`]: ntdll's RtlDispatchException and RtlUnwind, with
//! the CONTEXT and record layouts the kernel writes), the stubs' log line ([`stub`]: the system
//! DLLs' exports not written yet, and the paths their code does not handle), DbgPrint's formatting
//! ([`printf`]), the display settings' shapes, DEVMODE among them ([`display`]: user32's
//! display calls and win32k's display services share them), GDI's constants, stock objects and
//! TEXTMETRIC ([`gdi`]: gdi32's exports and win32k's DC services share them), the TrueType font
//! reader ([`truetype`]: win32k's font driver reads its font files through it), the window
//! manager's WINDOWINFO and WINDOWPOS ([`window`]: user32's window calls and win32k's window
//! services share them), USER's message constants and structures ([`user`]: user32's
//! message calls and win32k's queue share them, the receipt of a retrieved message among
//! them), the menus', accelerators' and icons' shapes and resource layouts ([`menu`],
//! [`accel`], [`icon`]: user32's calls and win32k's menu, accelerator and cursor services share
//! them), and the non-client area's geometry ([`nonclient`]: the frame, the caption and the menu
//! bar a window's styles give, which win32k's client rectangles and user32's default window
//! procedure share).
//!
//! The building blocks under them: the NT structures every side shares ([`nt`]: UNICODE_STRING,
//! OBJECT_ATTRIBUTES, CLIENT_ID, IO_STATUS_BLOCK, generic over their pointers' width, and the query
//! and set services' structures), the process and thread environment blocks ([`peb`]: the PEB,
//! the TEB, the loader's lists), the page the kernel shares with every process ([`shared_data`]:
//! KUSER_SHARED_DATA), plain data viewed as bytes ([`pod`]), a vector of fixed capacity
//! for the code without an allocator ([`array_vec`]), NUL-terminated strings read once ([`cstr`]),
//! a caller's memory at a DLL export's edge ([`edge`]) and a process's state behind a lock
//! ([`sync`]).
//!
//! On the DLLs' target (i686 Windows) only: what the compiler expects of an MSVC environment
//! without its CRT (the compiler-helpers crate, which this library links into every DLL), the
//! panic handler, [`sys`], the calling thread's TEB, the gate and the raises, and [`probe`], a read
//! probe under an exception frame of its own (the stub routines of the DLLs whose imports hold no
//! memory query read their string arguments through it).

#![cfg_attr(not(test), no_std)]

pub mod accel;
pub mod array_vec;
pub mod bitmap;
pub mod callback;
pub mod codepage;
pub mod console;
pub mod cp1252;
pub mod critsec;
pub mod cstr;
pub mod device;
pub mod dib;
pub mod display;
pub mod edge;
pub mod env;
pub mod execution_options;
pub mod file;
pub mod fmt;
pub mod gdi;
pub mod handles;
pub mod heap;
pub mod heapcore;
#[cfg(any(test, feature = "testing"))]
pub mod host;
pub mod icon;
pub mod image;
pub mod ldr;
pub mod localmem;
pub mod menu;
pub mod message;
pub mod modules;
pub mod nonclient;
pub mod nt;
pub mod params;
pub mod path;
pub mod peb;
pub mod pod;
pub mod printf;
#[cfg(all(target_arch = "x86", target_os = "windows", not(test)))]
pub mod probe;
pub mod resource;
pub mod scroll;
pub mod seh;
pub mod shared_data;
pub mod stack;
pub mod status;
mod status_table;
pub mod string;
pub mod stub;
pub mod sync;
#[cfg(any(
    all(target_arch = "x86", target_os = "windows", not(test)),
    test,
    feature = "testing"
))]
pub mod sys;
#[cfg(any(test, feature = "testing"))]
pub mod testing;
pub mod text;
pub mod time;
pub mod truetype;
pub mod user;
pub mod version;
pub mod window;
pub mod winerror;

// What the compiler expects of an MSVC environment without its CRT: the 64-bit division helpers,
// the stack probe and the `_fltused` marker, linked into every DLL with this library.
extern crate compiler_helpers as _;

/// A panic in user-mode support code faults the process (an invalid opcode), never the system.
#[cfg(all(target_arch = "x86", target_os = "windows", not(test)))]
#[panic_handler]
fn panic(_: &core::panic::PanicInfo) -> ! {
    // SAFETY: ud2 raises the invalid-opcode fault; nothing follows it.
    unsafe { core::arch::asm!("ud2", options(noreturn)) }
}
