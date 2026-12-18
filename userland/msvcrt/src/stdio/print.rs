//! Formatted output: printf's family to a stream (wide characters as the descriptor's mode
//! takes them) and to a caller's buffer, bounded or not.

use super::buffer::put;
use super::table::{stream_at, with_stream};
use super::IOERR;
use crate::ctype;
use crate::data::File;
use crate::edge::{self, WideUnit};
use crate::format::{self, Args, Output, Unbounded};
use crate::lowio;
use crate::thread::{set_errno, EILSEQ};
use crate::unwind;

/// A stream the formatter writes to, under its lock: its `FILE`.
pub(super) struct Stream<'a> {
    pub(super) file: &'a mut File,
}

impl Output for Stream<'_> {
    fn put(&mut self, unit: u32) {
        put(unit as u8, self.file);
    }
}

/// Formatted output to a stream ([`output`]): the count, or -1 when a write failed.
///
/// # Safety
///
/// `stream` is a stream; `args` holds what `text`'s conversions consume.
unsafe fn print(stream: *mut File, text: &[u8], args: &mut impl Args) -> i32 {
    // SAFETY: the caller's contract.
    unsafe { output(stream, |out| format::format(text, args, out)) }
}

/// A stream the wide formatter writes to, each wide character as its descriptor's mode takes it
/// (MSDN's "Unicode Stream I/O in Text and Binary Modes"). In text mode, the character in the
/// LC_CTYPE locale's code page, as wctomb converts it (its `\n` translated when the bytes go out);
/// a character the code page lacks fails the call, and nothing more is written. In binary mode,
/// the character's two bytes as they are, low first.
pub(super) struct WideStream<'s, 'a> {
    stream: &'s mut Stream<'a>,
    text: bool,
    pub(super) unconverted: bool,
}

impl Output for WideStream<'_, '_> {
    fn put(&mut self, unit: u32) {
        if self.unconverted {
            return;
        }
        let Stream { file, .. } = &mut *self.stream;
        if !self.text {
            for byte in (unit as u16).to_le_bytes() {
                put(byte, file);
            }
            return;
        }
        match ctype::wide_to_byte(unit as u16) {
            Some(byte) => {
                put(byte, file);
            }
            None => self.unconverted = true,
        }
    }
}

/// Wide output to a stream ([`output`] through a [`WideStream`]): what `emit` counted (wide
/// characters), or -1 when a write failed, or with errno EILSEQ when a character has no form in
/// the locale's code page.
///
/// # Safety
///
/// `stream` is a stream.
pub(super) unsafe fn wide_output(
    stream: *mut File,
    emit: impl FnOnce(&mut WideStream) -> usize,
) -> i32 {
    let mut unconverted = false;
    // SAFETY: the caller's contract.
    let count = unsafe {
        output(stream, |out| {
            let text_mode = lowio::is_text(out.file.file);
            let mut wide = WideStream {
                stream: out,
                text: text_mode,
                unconverted: false,
            };
            let count = emit(&mut wide);
            unconverted = wide.unconverted;
            count
        })
    };
    if unconverted {
        set_errno(EILSEQ);
        return -1;
    }
    count
}

/// wprintf's body: the wide format and its arguments to stdout.
///
/// # Safety
///
/// `text` is NUL-terminated, `args` the caller's arguments for it.
pub unsafe extern "C" fn wprintf_va(text: *const u16, args: *const u8) -> i32 {
    // SAFETY: the caller's contract; stdout is `_iob[1]`.
    let (text, mut args) = unsafe { edge::wide_format(text, args) };
    // SAFETY: as above.
    unsafe { wide_output(stream_at(1), |wide| format::format(text, &mut args, wide)) }
}

/// fwprintf's body.
///
/// # Safety
///
/// `stream` is a stream; the rest as wprintf_va's.
pub unsafe extern "C" fn fwprintf_va(stream: *mut File, text: *const u16, args: *const u8) -> i32 {
    // SAFETY: the caller's contract.
    let (text, mut args) = unsafe { edge::wide_format(text, args) };
    // SAFETY: as above.
    unsafe { wide_output(stream, |wide| format::format(text, &mut args, wide)) }
}

/// A call's output to a stream, `emit`'s, under the stream's lock. What `emit` counted, or -1
/// when a write failed (the call's `_IOERR`, the stream's own kept apart). The output stays in
/// the stream's buffer — an unbuffered stream takes its own on the first write, as a putc does —
/// until a flush, a full buffer or the exit's, as fd's vformat capture pins for stderr. An
/// exception unwinding out of `emit` (a fault in the caller's memory it reads) ends the call as
/// its end would: the output so far kept in the stream's buffer, and the stream's `_IOERR` as it
/// was.
///
/// # Safety
///
/// `stream` is a stream.
pub(super) unsafe fn output(stream: *mut File, emit: impl FnOnce(&mut Stream<'_>) -> usize) -> i32 {
    let body = |s: &mut File, _index: Option<usize>| {
        let errors = s.flag & IOERR;
        s.flag &= !IOERR;
        // The call's end: whether a write failed.
        let finish = |s: &mut File| {
            let failed = s.flag & IOERR != 0;
            s.flag |= errors;
            failed
        };
        let abandon = || {
            // SAFETY: run only as an exception unwinds out of the formatting below. The
            // `&mut File` the formatting borrowed is abandoned with its frames, never used
            // again; the stream's lock, still this thread's until the frames outside this one
            // let them go, keeps every other thread from the stream.
            finish(unsafe { &mut *stream });
        };
        let count = unwind::on_unwind(&abandon, || emit(&mut Stream { file: s }));
        if finish(s) {
            -1
        } else {
            count as i32
        }
    };
    // SAFETY: the caller's stream.
    unsafe { with_stream(stream, body) }
}

/// printf's body: the format and its arguments to stdout.
///
/// # Safety
///
/// `text` is NUL-terminated, `args` the caller's arguments for it.
pub unsafe extern "C" fn printf_va(text: *const u8, args: *const u8) -> i32 {
    // SAFETY: the caller's contract; stdout is `_iob[1]`.
    let (text, mut args) = unsafe { edge::narrow_format(text, args) };
    // SAFETY: as above.
    unsafe { print(stream_at(1), text, &mut args) }
}

/// fprintf's body.
///
/// # Safety
///
/// `stream` is a stream; the rest as printf_va's.
pub unsafe extern "C" fn fprintf_va(stream: *mut File, text: *const u8, args: *const u8) -> i32 {
    // SAFETY: the caller's contract.
    let (text, mut args) = unsafe { edge::narrow_format(text, args) };
    // SAFETY: as above.
    unsafe { print(stream, text, &mut args) }
}

/// sprintf's body: the text and its NUL into `buffer`.
///
/// # Safety
///
/// `buffer` has room for the text; the rest as printf_va's.
pub unsafe extern "C" fn sprintf_va(buffer: *mut u8, text: *const u8, args: *const u8) -> i32 {
    // SAFETY: the caller's contract.
    let (text, mut args) = unsafe { edge::narrow_format(text, args) };
    // SAFETY: as above.
    format::unbounded(unsafe { Unbounded::new(buffer) }, text, &mut args)
}

/// The caller's buffer of `count` units, as the bounded formatters write it. VC6's _vsnprintf
/// keeps the count in its string stream's `_cnt`, an int, so a count past INT_MAX (`(size_t)-1`
/// among them) is a negative room: no room, every unit refused, nothing written and -1 for any
/// text. A count past what the address space holds in units is the most it holds (no buffer is
/// larger).
///
/// # Safety
///
/// `buffer` holds `count` units (of any alignment), the call's alone, when the count is an int's.
unsafe fn units_out<'a, U>(buffer: *mut U, count: usize) -> &'a mut [U] {
    let room = if count > i32::MAX as usize {
        0
    } else {
        count.min(isize::MAX as usize / core::mem::size_of::<U>().max(1))
    };
    if room == 0 {
        return &mut [];
    }
    // SAFETY: the caller's contract.
    unsafe { core::slice::from_raw_parts_mut(buffer, room) }
}

/// _vsnprintf: at most `count` bytes into `buffer` (see [`format::bounded`]), the count read as
/// an int ([`units_out`]).
///
/// # Safety
///
/// `buffer` holds `count` bytes (none past INT_MAX); `text` is NUL-terminated; `args` is the
/// caller's `va_list`.
#[unsafe(export_name = "f2k_export__vsnprintf")]
pub unsafe extern "C" fn vsnprintf(
    buffer: *mut u8,
    count: usize,
    text: *const u8,
    args: *const u8,
) -> i32 {
    // SAFETY: the caller's contract.
    let (text, mut args) = unsafe { edge::narrow_format(text, args) };
    // SAFETY: as above.
    format::bounded(unsafe { units_out(buffer, count) }, text, &mut args)
}

/// _snprintf's body: _vsnprintf's work over the variadic call's arguments.
///
/// # Safety
///
/// As _vsnprintf's.
pub unsafe extern "C" fn snprintf_va(
    buffer: *mut u8,
    count: usize,
    text: *const u8,
    args: *const u8,
) -> i32 {
    // SAFETY: the caller's contract.
    unsafe { vsnprintf(buffer, count, text, args) }
}

/// swprintf's body (MSVC 6's swprintf takes no count).
///
/// # Safety
///
/// As sprintf_va's, in wide units.
pub unsafe extern "C" fn swprintf_va(buffer: *mut u16, text: *const u16, args: *const u8) -> i32 {
    // SAFETY: the caller's contract.
    let (text, mut args) = unsafe { edge::wide_format(text, args) };
    // SAFETY: as above.
    format::unbounded(
        unsafe { Unbounded::new(buffer.cast::<WideUnit>()) },
        text,
        &mut args,
    )
}

/// vswprintf: MSVC 6's, without a count: swprintf with its arguments as a `va_list`.
///
/// # Safety
///
/// As sprintf_va's, in wide units; `args` is the caller's `va_list`.
#[unsafe(export_name = "f2k_export_vswprintf")]
pub unsafe extern "C" fn vswprintf(buffer: *mut u16, text: *const u16, args: *const u8) -> i32 {
    // SAFETY: the caller's contract.
    unsafe { swprintf_va(buffer, text, args) }
}

/// vsprintf: sprintf with its arguments as a `va_list`.
///
/// # Safety
///
/// As sprintf_va's; `args` is the caller's `va_list`.
#[unsafe(export_name = "f2k_export_vsprintf")]
pub unsafe extern "C" fn vsprintf(buffer: *mut u8, text: *const u8, args: *const u8) -> i32 {
    // SAFETY: the caller's contract.
    unsafe { sprintf_va(buffer, text, args) }
}

/// vprintf: printf with its arguments as a `va_list`.
///
/// # Safety
///
/// As printf_va's; `args` is the caller's `va_list`.
#[unsafe(export_name = "f2k_export_vprintf")]
pub unsafe extern "C" fn vprintf(text: *const u8, args: *const u8) -> i32 {
    // SAFETY: the caller's contract.
    unsafe { printf_va(text, args) }
}

/// vfprintf: fprintf with its arguments as a `va_list`.
///
/// # Safety
///
/// As fprintf_va's; `args` is the caller's `va_list`.
#[unsafe(export_name = "f2k_export_vfprintf")]
pub unsafe extern "C" fn vfprintf(stream: *mut File, text: *const u8, args: *const u8) -> i32 {
    // SAFETY: the caller's contract.
    unsafe { fprintf_va(stream, text, args) }
}

/// vwprintf: wprintf with its arguments as a `va_list`.
///
/// # Safety
///
/// As wprintf_va's; `args` is the caller's `va_list`.
#[unsafe(export_name = "f2k_export_vwprintf")]
pub unsafe extern "C" fn vwprintf(text: *const u16, args: *const u8) -> i32 {
    // SAFETY: the caller's contract.
    unsafe { wprintf_va(text, args) }
}

/// vfwprintf: fwprintf with its arguments as a `va_list`.
///
/// # Safety
///
/// As fwprintf_va's; `args` is the caller's `va_list`.
#[unsafe(export_name = "f2k_export_vfwprintf")]
pub unsafe extern "C" fn vfwprintf(stream: *mut File, text: *const u16, args: *const u8) -> i32 {
    // SAFETY: the caller's contract.
    unsafe { fwprintf_va(stream, text, args) }
}

/// _snwprintf's body.
///
/// # Safety
///
/// As _vsnprintf's, in wide units.
pub unsafe extern "C" fn snwprintf_va(
    buffer: *mut u16,
    count: usize,
    text: *const u16,
    args: *const u8,
) -> i32 {
    // SAFETY: the caller's contract.
    unsafe { vsnwprintf(buffer, count, text, args) }
}

/// _vsnwprintf: at most `count` wide units into `buffer`.
///
/// # Safety
///
/// As _vsnprintf's, in wide units.
#[unsafe(export_name = "f2k_export__vsnwprintf")]
pub unsafe extern "C" fn vsnwprintf(
    buffer: *mut u16,
    count: usize,
    text: *const u16,
    args: *const u8,
) -> i32 {
    // SAFETY: the caller's contract.
    let (text, mut args) = unsafe { edge::wide_format(text, args) };
    // SAFETY: as above.
    format::bounded(
        unsafe { units_out(buffer.cast::<WideUnit>(), count) },
        text,
        &mut args,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::data::{open_standard_streams, IOB_TESTS};
    use crate::stdio::buffer::tests::writing;
    use crate::stdio::buffer::{free_buffer, pending};
    use crate::stdio::table::with_iob;
    use crate::stdio::{IOMYBUF, IOWRT, IOYOURBUF};

    /// Arguments whose string faults when the formatter reads it (on the host, a panic stands in
    /// for the exception).
    struct Faulting;

    // SAFETY: it hands out no pointer.
    unsafe impl Args for Faulting {
        fn int(&mut self) -> u32 {
            0
        }

        fn quad(&mut self) -> u64 {
            0
        }

        fn double(&mut self) -> f64 {
            0.0
        }

        fn pointer(&mut self) -> usize {
            panic!("a fault in the caller's string")
        }
    }

    /// An exception unwinding out of fprintf (a `%s` over a bad pointer, taken by the program's
    /// `__except`) leaves the stream as the call's end would and its lock let go: the output
    /// before the fault buffered, the stream's `_IOERR` as it was; the same thread's next call on
    /// the stream goes ahead, and so does another thread's.
    #[test]
    fn an_unwind_out_of_a_print_lets_the_stream_go() {
        let mut buffer = [0u8; 16];
        let mut file = File {
            base: buffer.as_mut_ptr(),
            ptr: buffer.as_mut_ptr(),
            cnt: 16,
            bufsiz: 16,
            flag: IOWRT | IOYOURBUF | IOERR,
            file: 2000,
            ..File::UNUSED
        };
        let address = core::ptr::addr_of_mut!(file) as usize;
        let unwound = std::panic::catch_unwind(|| {
            // SAFETY: the test's stream, its buffer the test's.
            unsafe { print(address as *mut File, b"ab%sc", &mut Faulting) }
        });
        assert!(unwound.is_err());
        // SAFETY: the test's stream, taken again on the same thread.
        let (count, flag) =
            unsafe { with_stream(address as *mut File, |s, _| (pending(s).0, s.flag)) };
        assert_eq!((count, flag & IOERR), (2, IOERR));
        let (sender, receiver) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            // SAFETY: the test's stream, which outlives the wait below.
            let flag = unsafe { with_stream(address as *mut File, |s, _| s.flag) };
            sender.send(flag).unwrap();
        });
        let taken = receiver.recv_timeout(std::time::Duration::from_secs(10));
        assert!(taken.is_ok(), "another thread takes the stream's lock");
        assert_eq!(&buffer[..2], b"ab");
    }

    /// _snprintf's body is _vsnprintf over the variadic call's arguments (laid out as the host's: a
    /// pointer takes its own width): the count and a NUL when there is room for it, the count and
    /// no NUL for an exact fit, -1 and the buffer filled without a NUL when the text overflows.
    #[test]
    fn snprintf_bounds_as_vsnprintf_does() {
        let ab = b"ab\0";
        let mut list = Vec::new();
        list.extend(42u32.to_ne_bytes());
        list.extend((ab.as_ptr() as usize).to_ne_bytes());
        for (count, answer, expected) in [
            (8, 5, &b"42|ab\0##"[..]),
            (5, 5, b"42|ab###"),
            (3, -1, b"42|#####"),
            (0, -1, b"########"),
        ] {
            let mut out = [b'#'; 8];
            // SAFETY: a buffer of 8 bytes, `count` of them offered; the list holds what the
            // format consumes.
            let n =
                unsafe { snprintf_va(out.as_mut_ptr(), count, b"%d|%s\0".as_ptr(), list.as_ptr()) };
            assert_eq!((n, &out[..]), (answer, expected), "count {count}");
        }
    }

    /// VC6 reads the bounded formatters' count as an int: a count past INT_MAX, `(size_t)-1`
    /// among them, is no room at all — -1 for any text and nothing written, not even the NUL (an
    /// empty text is 0) — never a licence to write past the buffer.
    #[test]
    fn a_count_past_int_max_is_no_room() {
        let list = 42u32.to_ne_bytes();
        for count in [usize::MAX, 0x8000_0000, i32::MAX as usize + 1] {
            let mut out = [b'#'; 8];
            // SAFETY: a buffer of 8 bytes, of which the count offers none; the list holds what the
            // format consumes.
            let n =
                unsafe { snprintf_va(out.as_mut_ptr(), count, b"%d\0".as_ptr(), list.as_ptr()) };
            assert_eq!((n, out), (-1, [b'#'; 8]), "count {count:#x}");
            // SAFETY: as above, the format consuming nothing.
            let n = unsafe { snprintf_va(out.as_mut_ptr(), count, b"\0".as_ptr(), list.as_ptr()) };
            assert_eq!((n, out), (0, [b'#'; 8]), "count {count:#x}, an empty text");
            let mut wide = [b'#' as u16; 8];
            let format = [u16::from(b'%'), u16::from(b'd'), 0];
            // SAFETY: as above, in wide units.
            let n =
                unsafe { snwprintf_va(wide.as_mut_ptr(), count, format.as_ptr(), list.as_ptr()) };
            assert_eq!((n, wide), (-1, [b'#' as u16; 8]), "count {count:#x}, wide");
        }
    }

    /// strings' wformat block: vswprintf is swprintf over a `va_list` (laid out as the host's: a
    /// pointer takes its own width).
    #[test]
    fn vswprintf_takes_a_va_list() {
        use rtl::testing::wide_z;
        let ab = wide_z("ab");
        let mut list = Vec::new();
        list.extend((-7i32).to_ne_bytes());
        list.extend(42u32.to_ne_bytes());
        list.extend(255u32.to_ne_bytes());
        list.extend((ab.as_ptr() as usize).to_ne_bytes());
        list.extend(('z' as u32).to_ne_bytes());
        let format = wide_z("%d|%u|%x|%5s|%-3c|%%");
        let mut out = [b'#' as u16; 32];
        // SAFETY: a buffer of 32 units; the list holds what the format consumes.
        let n = unsafe { vswprintf(out.as_mut_ptr(), format.as_ptr(), list.as_ptr()) };
        assert_eq!(n, 20);
        assert_eq!(
            String::from_utf16_lossy(&out[..22]),
            "-7|42|ff|   ab|z  |%\0#"
        );
        // SAFETY: as above, an empty format and no arguments.
        let n = unsafe { vswprintf(out.as_mut_ptr(), wide_z("").as_ptr(), list.as_ptr()) };
        assert_eq!((n, out[0]), (0, 0));
    }

    /// vsprintf, vfprintf and vfwprintf are sprintf, fprintf and fwprintf over a `va_list` (laid
    /// out as the host's: a pointer takes its own width): the text, its NUL after it in vsprintf's
    /// buffer, and the count; the streams' text buffered, a wide character a descriptor that is
    /// not open in text mode takes as its two bytes.
    #[test]
    fn the_va_list_forms_format_as_their_variadic_ones() {
        use rtl::testing::wide_z;
        let ab = b"ab\0";
        let mut list = Vec::new();
        list.extend((-7i32).to_ne_bytes());
        list.extend((ab.as_ptr() as usize).to_ne_bytes());
        list.extend(0x2Au32.to_ne_bytes());
        let mut out = [b'#'; 16];
        // SAFETY: a buffer of 16 bytes; the list holds what the format consumes.
        let n = unsafe { vsprintf(out.as_mut_ptr(), b"%d|%4s|%#x\0".as_ptr(), list.as_ptr()) };
        assert_eq!((n, &out[..14]), (12, &b"-7|  ab|0x2a\0#"[..]));
        // SAFETY: as above, an empty format.
        let n = unsafe { vsprintf(out.as_mut_ptr(), b"\0".as_ptr(), list.as_ptr()) };
        assert_eq!((n, out[0]), (0, 0));

        let mut buffer = [0u8; 32];
        let mut file = writing(&mut buffer);
        let stream = core::ptr::addr_of_mut!(file);
        // SAFETY: the test's stream; the list as above.
        let n = unsafe { vfprintf(stream, b"%d|%s\0".as_ptr(), list.as_ptr()) };
        // SAFETY: the test's stream.
        assert_eq!((n, unsafe { pending(&*stream).1 }), (5, &b"-7|ab"[..]));

        let mut buffer = [0u8; 32];
        let mut file = writing(&mut buffer);
        let stream = core::ptr::addr_of_mut!(file);
        let mut list = Vec::new();
        list.extend(5u32.to_ne_bytes());
        // SAFETY: the test's stream; the list holds what the format consumes.
        let n = unsafe { vfwprintf(stream, wide_z("%d!").as_ptr(), list.as_ptr()) };
        // SAFETY: the test's stream.
        assert_eq!((n, unsafe { pending(&*stream).1 }), (2, &b"5\0!\0"[..]));
    }

    /// strings' wformat block's files: in text mode each wide character as the C locale's code
    /// page has it (below U+0100), one without a byte ending the output; in binary mode each
    /// character's two bytes, low first.
    #[test]
    fn wide_output_takes_the_descriptors_mode() {
        use rtl::testing::wide_z;

        use crate::format::tests::{units_of, List};
        let _locale = ctype::tests::LOCALE.lock().unwrap();
        // SAFETY: setlocale over a NUL-terminated name.
        unsafe { ctype::setlocale(0, b"C\0".as_ptr()) };
        let run = |text: bool, format: &str| {
            let mut buffer = [0u8; 64];
            let mut file = File {
                base: buffer.as_mut_ptr(),
                ptr: buffer.as_mut_ptr(),
                cnt: 64,
                bufsiz: 64,
                flag: IOWRT | IOYOURBUF,
                file: 2000,
                ..File::UNUSED
            };
            let mut stream = Stream { file: &mut file };
            let mut out = WideStream {
                stream: &mut stream,
                text,
                unconverted: false,
            };
            let count = format::format(
                &units_of(&wide_z(format)),
                &mut List(Default::default()),
                &mut out,
            );
            let unconverted = out.unconverted;
            let written = 64 - file.cnt as usize;
            (count, unconverted, buffer[..written].to_vec())
        };
        assert_eq!(run(true, "a\nb\n"), (4, false, b"a\nb\n".to_vec()));
        assert_eq!(run(false, "a\nb\n"), (4, false, b"a\0\n\0b\0\n\0".to_vec()));
        assert_eq!(run(true, "[é]\n"), (4, false, b"[\xE9]\n".to_vec()));
        assert_eq!(
            run(false, "[é]\n"),
            (4, false, b"[\0\xE9\0]\0\n\0".to_vec())
        );
        assert_eq!(run(true, "[α]\n"), (4, true, b"[".to_vec()));
        assert_eq!(
            run(false, "[α]\n"),
            (4, false, b"[\0\xB1\x03]\0\n\0".to_vec())
        );
    }

    /// fd's vformat capture: the va_list forms answer the characters written — vsprintf's 10 for
    /// "%d|%s|%5.2f" of 42, "x", 3.14159 (and 0 for an empty format), vfprintf's 4 for "%d|%s" of
    /// 42, "x" to a file stream, vfwprintf's 7 for L"%d|%s" of 42, L"wide" (wide characters
    /// counted, each written as its two bytes to a stream whose descriptor is not open).
    #[test]
    fn the_vformat_capture_counts() {
        use rtl::testing::wide_z;
        let x = b"x\0";
        let mut list = Vec::new();
        list.extend(42u32.to_ne_bytes());
        list.extend((x.as_ptr() as usize).to_ne_bytes());
        list.extend(3.14159f64.to_ne_bytes());
        let mut out = [b'#'; 32];
        // SAFETY: a buffer of 32 bytes; the list holds what the format consumes.
        let n = unsafe { vsprintf(out.as_mut_ptr(), b"%d|%s|%5.2f\0".as_ptr(), list.as_ptr()) };
        assert_eq!((n, &out[..11]), (10, &b"42|x| 3.14\0"[..]));
        // SAFETY: as above, an empty format.
        let n = unsafe { vsprintf(out.as_mut_ptr(), b"\0".as_ptr(), list.as_ptr()) };
        assert_eq!((n, out[0]), (0, 0));

        let mut buffer = [0u8; 32];
        let mut file = writing(&mut buffer);
        let stream = core::ptr::addr_of_mut!(file);
        let mut list = Vec::new();
        list.extend(42u32.to_ne_bytes());
        list.extend((x.as_ptr() as usize).to_ne_bytes());
        // SAFETY: the test's stream; the list holds what the format consumes.
        let n = unsafe { vfprintf(stream, b"%d|%s\0".as_ptr(), list.as_ptr()) };
        // SAFETY: the test's stream.
        assert_eq!((n, unsafe { pending(&*stream) }.1), (4, &b"42|x"[..]));

        let wide = wide_z("wide");
        let mut buffer = [0u8; 32];
        let mut file = writing(&mut buffer);
        let stream = core::ptr::addr_of_mut!(file);
        let mut list = Vec::new();
        list.extend(42u32.to_ne_bytes());
        list.extend((wide.as_ptr() as usize).to_ne_bytes());
        // SAFETY: the test's stream; the list holds what the format consumes.
        let n = unsafe { vfwprintf(stream, wide_z("%d|%s").as_ptr(), list.as_ptr()) };
        // SAFETY: the test's stream.
        assert_eq!(
            (n, unsafe { pending(&*stream) }.1),
            (7, &b"4\x002\x00|\x00w\x00i\x00d\x00e\x00"[..])
        );
    }

    /// fd's vformat capture's ordering: a call's output to an unbuffered standard stream stays in
    /// the stream's own buffer until a flush — vprintf's 16 bytes and vwprintf's 20 wide
    /// characters to stdout, vfprintf's 20 bytes to stderr, none of it written at the call's end
    /// (the capture's stderr text lands after "fd: done", at the exit's flush; a write here would
    /// reach the descriptor, which the host does not serve). Each stream keeps the buffer it took.
    #[test]
    fn a_call_to_an_unbuffered_standard_stream_defers_its_output() {
        use rtl::testing::wide_z;
        let _iob = IOB_TESTS
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        open_standard_streams();
        // Two descriptors opened as character devices, so is_device answers yes for them; no
        // other test uses these fds.
        crate::lowio::open_test_device(2040, 0xA40);
        crate::lowio::open_test_device(2041, 0xA41);
        let x = b"x\0";
        let wide = wide_z("wide");

        with_iob(1, |s, _| {
            *s = File {
                flag: IOWRT,
                file: 2040,
                ..File::UNUSED
            }
        });
        let mut list = Vec::new();
        list.extend(42u32.to_ne_bytes());
        list.extend((x.as_ptr() as usize).to_ne_bytes());
        // SAFETY: `_iob[1]`, the test's under the lock; the list holds what the format consumes.
        let n = unsafe { vprintf(b"vprintf: %d [%s]\n\0".as_ptr(), list.as_ptr()) };
        assert_eq!(n, 16);
        with_iob(1, |s, _| {
            assert_eq!(pending(s).1, b"vprintf: 42 [x]\n");
            assert_ne!(s.flag & IOMYBUF, 0, "the stream took its own buffer");
        });

        with_iob(1, |s, _| {
            free_buffer(s);
            *s = File {
                flag: IOWRT,
                file: 2040,
                ..File::UNUSED
            }
        });
        let mut list = Vec::new();
        list.extend(42u32.to_ne_bytes());
        list.extend((wide.as_ptr() as usize).to_ne_bytes());
        // SAFETY: as above, in wide units.
        let n = unsafe { vwprintf(wide_z("vwprintf: %d [%s]\n").as_ptr(), list.as_ptr()) };
        assert_eq!(n, 20);
        with_iob(1, |s, _| {
            assert_eq!(pending(s).0, 40, "each wide character as its two bytes");
            assert_eq!(
                pending(s).1,
                b"v\x00w\x00p\x00r\x00i\x00n\x00t\x00f\x00:\x00 \x004\x002\x00 \x00[\x00w\x00i\x00d\x00e\x00]\x00\n\x00"
            );
        });

        with_iob(2, |s, _| {
            *s = File {
                flag: IOWRT,
                file: 2041,
                ..File::UNUSED
            }
        });
        let list = 7u32.to_ne_bytes();
        // SAFETY: `_iob[2]`, the test's under the lock; the list holds what the format consumes.
        let n = unsafe {
            vfprintf(
                stream_at(2),
                b"vfprintf(stderr): %d\n\0".as_ptr(),
                list.as_ptr(),
            )
        };
        assert_eq!(n, 20);
        with_iob(2, |s, _| {
            assert_eq!(pending(s).1, b"vfprintf(stderr): 7\n");
            assert_ne!(s.flag & IOMYBUF, 0, "the stream took its own buffer");
        });

        // The test's streams and descriptors given back.
        with_iob(1, |s, _| {
            free_buffer(s);
            *s = File::UNUSED;
        });
        with_iob(2, |s, _| {
            free_buffer(s);
            *s = File::UNUSED;
        });
        crate::lowio::close_test_descriptor(2040);
        crate::lowio::close_test_descriptor(2041);
    }
}
