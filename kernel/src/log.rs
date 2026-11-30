//! The kernel's log: one call, [`klog!`](crate::klog), for every line the kernel writes about
//! itself.
//!
//! Each line has a [`Class`], which says where it goes, and a tag, a short subsystem name that
//! plays the part of Windows 2000's `DPFLTR_*` component ids. Three sinks: the debug port, the
//! screen, and the log file ([`file`]).
//!
//! The debug port is COM1, the port QEMU's boots attach (Windows 2000's `/DEBUGPORT=COM1`, with a
//! kernel debugger at the other end). It exists only in a build with the `debugport` cargo feature,
//! as KdPrint exists only in a checked build. Every QEMU build has it: the on-target suite reads
//! the port. An image for a real machine is built without it, and then the kernel has no UART code
//! at all: a line that goes nowhere else compiles to nothing, its arguments unevaluated. Real
//! machines have no COM port.
//!
//! The screen is the boot console ([`crate::bootcon`]), Windows 2000's boot screen: a screen-class
//! line shows there, with or without a debug port, until the first program's console takes the
//! screen. A line marked `sos` shows there too when the kernel command line says `sos` (Windows'
//! `/SOS`): the boot's progress, for a person watching a machine that hangs.
//!
//! The log file is `\WINNT\f2klog.txt` on the boot volume, Windows 2000's `ntbtlog.txt` beside it,
//! written only when the kernel command line says `bootlog` (Windows' `/BOOTLOG`): file-class
//! lines from the boot volume's mount to the shutdown, with or without a debug port.
//!
//! On the debug port a line is `F2K: ` and the text, byte for byte what the suite matches (its
//! harness takes `F2K:` lines out of a program's output); a line written `raw` has no prefix. The
//! screen shows the text without the prefix.

use core::fmt;

/// The log file's sink (`bootlog`).
pub mod file;
/// The hardware summary the log file opens with.
#[cfg(target_arch = "x86")]
mod summary;

/// Where a line goes. Every class goes to the debug port when the build has one.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Class {
    /// The debug port only: test plumbing and diagnostics, as DbgPrint and KdPrint.
    Debug,
    /// The screen too, as the boot screen's InbvDisplayString (see [`crate::bootcon`]).
    Screen,
    /// The log file too, under `bootlog` ([`file`]), as an IoWriteErrorLogEntry event: the
    /// kernel's and the system's events, nothing a program does.
    File,
}

/// What the debug port puts before a line's text.
pub const PREFIX: &str = "F2K: ";

/// Log one line: `klog!(Class, "tag", "format", args…)`; `klog!(Class, "tag", raw, "format",
/// args…)` for a line with no `F2K: ` prefix; `klog!(Class, "tag", sos, "format", args…)` for a
/// line the boot console also shows under the `sos` kernel option; `klog!(Class, "tag", once,
/// "format", args…)` for a line written the first time its call is reached in a boot, never after.
/// The text is the line without that prefix and without its line end.
///
/// Without the `debugport` feature a line that reaches no other sink (a debug-class line not
/// marked `sos`) compiles to nothing (only its arguments' types are checked), so its arguments
/// must not do anything the kernel needs.
#[macro_export]
macro_rules! klog {
    ($class:ident, $tag:literal, raw, $($text:tt)+) => {
        $crate::__klog!($class, $tag, "", false, $($text)+)
    };
    ($class:ident, $tag:literal, sos, $($text:tt)+) => {
        $crate::__klog!($class, $tag, $crate::log::PREFIX, true, $($text)+)
    };
    ($class:ident, $tag:literal, once, $($text:tt)+) => {{
        static SAID: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);
        if !SAID.swap(true, core::sync::atomic::Ordering::Relaxed) {
            $crate::__klog!($class, $tag, $crate::log::PREFIX, false, $($text)+)
        }
    }};
    ($class:ident, $tag:literal, $($text:tt)+) => {
        $crate::__klog!($class, $tag, $crate::log::PREFIX, false, $($text)+)
    };
}

/// [`klog!`]'s body: the line to its sinks.
#[doc(hidden)]
#[macro_export]
macro_rules! __klog {
    ($class:ident, $tag:literal, $prefix:expr, $sos:literal, $($text:tt)+) => {{
        #[cfg(feature = "debugport")]
        $crate::log::line(
            $crate::log::Class::$class,
            $tag,
            $prefix,
            $sos,
            format_args!($($text)+),
        );
        // Without a debug port only a line the screen or the file may take is there at all: the
        // test is a constant, so the others' calls are gone.
        #[cfg(not(feature = "debugport"))]
        if $crate::log::reaches_a_sink($crate::log::Class::$class, $sos) {
            $crate::log::line(
                $crate::log::Class::$class,
                $tag,
                $prefix,
                $sos,
                format_args!($($text)+),
            );
        };
    }};
}

/// Program the debug port (boot, before the first line). Nothing without one.
pub fn init() {
    #[cfg(all(target_arch = "x86", feature = "debugport"))]
    crate::hw::serial::init();
}

/// Whether a line may show on the screen: a screen-class one, or one marked `sos`.
#[inline(always)]
pub const fn may_show(class: Class, sos: bool) -> bool {
    matches!(class, Class::Screen) || sos
}

/// Whether a line reaches a sink other than the debug port: the screen ([`may_show`]) or the file.
#[inline(always)]
#[cfg_attr(feature = "debugport", allow(dead_code))]
pub const fn reaches_a_sink(class: Class, sos: bool) -> bool {
    may_show(class, sos) || matches!(class, Class::File)
}

/// One line to its sinks: the debug port, whatever the class, when there is one; the boot console
/// for a screen-class line, and for a line marked `sos` under the `sos` kernel option; the log
/// file for a file-class line, while it is open.
///
/// Never inlined, and cold: a line's formatting and the log file's buffer would otherwise land in
/// the frame of whatever logs, the system-call dispatcher among them, whose frame every nested
/// user-mode callback level keeps on the kernel stack (a GUI thread's 104 KiB: Windows 2000 keeps
/// its dispatcher's frame small for the same reason).
#[inline(never)]
#[cold]
pub fn line(class: Class, tag: &'static str, prefix: &str, sos: bool, text: fmt::Arguments<'_>) {
    if class == Class::File {
        file::line(tag, text);
    }
    #[cfg(all(target_arch = "x86", feature = "debugport"))]
    {
        let _ = write_line(&mut crate::hw::serial::com1(), prefix, text);
    }
    #[cfg(not(all(target_arch = "x86", feature = "debugport")))]
    let _ = prefix;
    if may_show(class, sos && crate::bootcon::sos()) {
        crate::bootcon::line(text);
    }
}

/// A stream's bytes to the debug port as they are, not a line: the consoles' output, which the
/// suite compares as the program's. Nothing without a debug port.
pub fn debug_bytes(bytes: &[u8]) {
    #[cfg(all(target_arch = "x86", feature = "debugport"))]
    for &byte in bytes {
        crate::hw::serial::write_byte_blocking(byte);
    }
    #[cfg(not(all(target_arch = "x86", feature = "debugport")))]
    let _ = bytes;
}

/// A line as the debug port shows it: the prefix, the text, the line end.
#[cfg(any(test, feature = "debugport"))]
fn write_line(out: &mut impl fmt::Write, prefix: &str, text: fmt::Arguments<'_>) -> fmt::Result {
    out.write_str(prefix)?;
    out.write_fmt(text)?;
    out.write_char('\n')
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shown(prefix: &str, text: fmt::Arguments<'_>) -> std::string::String {
        let mut line = std::string::String::new();
        write_line(&mut line, prefix, text).unwrap();
        line
    }

    /// A line keeps the text the suite matches: `F2K: `, the text, LF.
    #[test]
    fn a_line_is_the_prefix_and_the_text() {
        assert_eq!(
            shown(PREFIX, format_args!("pci: {} devices", 6)),
            "F2K: pci: 6 devices\n"
        );
    }

    /// A raw line has no prefix.
    #[test]
    fn a_raw_line_has_no_prefix() {
        assert_eq!(
            shown("", format_args!("F2K Booted Successfully")),
            "F2K Booted Successfully\n"
        );
    }
}
