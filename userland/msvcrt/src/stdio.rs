//! stdio: streams over the descriptors (`_iob`'s `FILE`s), and the formatted-output exports.
//!
//! As fd's and crt's captures pin them:
//!
//! - A stream gets a 4096-byte buffer of its own on its first transfer (`_IOMYBUF`); `_cnt` is the
//!   room left in it while writing (0 once flushed: the next character starts it again), the bytes
//!   left to read while reading. Text mode is the descriptor's, applied when the buffer goes out or
//!   comes in.
//! - stdout and stderr writing to a character device flush each formatted call's output at the
//!   call's end, through a buffer lent for the call (MSDN: "flushed … after each library call" on a
//!   device); a putc to them takes the stream's own buffer, like any stream. Writing to a file,
//!   both are buffered like any stream.
//! - setvbuf flushes, then gives the stream the caller's buffer (`_IOYOURBUF | _IOSETVBUF`), one of
//!   its own of that size, or none (`_IONBF`).
//! - fflush(NULL) flushes every stream writing; fflush of a stream reading drops what it holds.
//! - fgetc and getc read one character through the buffer, answering it as an unsigned char or EOF;
//!   fputc and putc write one the same way, answering it or EOF; getchar, putchar, getwchar and
//!   putwchar are those over stdin and stdout. fgetwc and fputwc (and getwchar, putwchar) do the
//!   same for a wide character, as fgetws reads and fputws writes it: in text mode one byte in the
//!   LC_CTYPE locale's code page (a character the page lacks: errno EILSEQ, fputwc answers WEOF),
//!   in binary mode its two bytes.
//! - fgets reads to a newline (kept), to `n - 1` bytes, or to the end; NULL when the end comes
//!   first; the end sets `_IOEOF` (feof).
//! - ungetc pushes a character back into the buffer, before `_ptr` ([`unget`](chars::unget),
//!   VC6's): one at least, even on a stream that has read nothing yet, and as many as it has read
//!   from its buffer; it clears the end of the file. ungetwc pushes a wide character back as fgetws
//!   reads it: a byte in text mode, two in binary mode.
//! - fclose flushes, frees the stream's own buffer and closes its descriptor.
//! - fread and fwrite move bytes through the buffer, as getc and putc do, and answer the items
//!   moved whole. ftell counts the file's bytes as VC6's reckons them
//!   ([`file_position`](position::file_position)): in text mode each LF pending counts as the CR LF
//!   it goes out as, and a read's position is the fill's bytes counted back from the file's end,
//!   each LF as CR LF, which a file of bare LFs reads back short (MSDN's ftell: only fseek need
//!   take the value back). fseek writes what is pending, drops what is buffered, clears the end of
//!   the file (the descriptor's Ctrl-Z too), and leaves a `+` stream free to read or write next (a
//!   stream reading alone refills with 512 bytes first); clearerr clears the end-of-file and error
//!   indicators alone.
//! - A program has up to 512 streams open at once, as VC6's `_NSTREAM_`: `_iob`'s 20, then streams
//!   of the C runtime's heap made as the ones before them are all taken ([`claim`](table::claim)).
//!   fflush(NULL) flushes those writing; `_flushall` flushes every one in use and counts them;
//!   `_fcloseall` closes all but stdin, stdout and stderr and frees the heap's.
//! - `_popen`'s streams ([`crate::process`]) are streams over a pipe's end like any other.
//! - fscanf and scanf scan a stream's bytes, fwscanf and wscanf its wide characters as fgetws reads
//!   them ([`crate::scan`]): the character the scan reads ahead and does not take is pushed back,
//!   as ungetc pushes it, for the next read.
//!
//! wprintf and fwprintf write each wide character as MSDN's "Unicode Stream I/O in Text and Binary
//! Modes" says: on a text-mode descriptor converted as wctomb converts it (the LC_CTYPE locale's
//! code page; one it lacks fails the call: -1, errno EILSEQ), on a binary one as its two bytes.
//! fputws writes the same way (-1 for a character the code page lacks), and fgetws reads the
//! same way back: a byte per character in text mode, as mbtowc reads it, two in binary mode.
//!
//! Each stream has its own lock, as on Windows 2000 ([`with_stream`](table::with_stream)): an
//! export converts its `FILE *` once and holds the lock across the descriptor's reads and writes,
//! so a thread waiting on stdin (reading the console) keeps no other stream from the rest. An
//! exception unwinding out of a call (a fault in a caller's string or buffer, taken by the
//! program's `__except`) lets the lock go, a buffer lent for the call given back first, its bytes
//! written, as the call's end would have.

/// The `_flag` bits (stdio.h's, and the C runtime's own: `_IOYOURBUF` a buffer the stream does not
/// own, `_IOSETVBUF` one setvbuf gave, `TEMPORARY` one lent for a call).
const IOREAD: i32 = 0x0001;
const IOWRT: i32 = 0x0002;
const IONBF: i32 = 0x0004;
const IOMYBUF: i32 = 0x0008;
const IOEOF: i32 = 0x0010;
const IOERR: i32 = 0x0020;
const IOSTRG: i32 = 0x0040;
const IORW: i32 = 0x0080;
const IOYOURBUF: i32 = 0x0100;
const IOSETVBUF: i32 = 0x0400;
const TEMPORARY: i32 = 0x1000;
/// The stream's last fill stopped at a text file's Ctrl-Z (VC6's `_IOCTRLZ`): ftell counts it.
const IOCTRLZ: i32 = 0x2000;
/// The buffer bits: a stream with none of them has no buffer yet.
const BUFFERED: i32 = IOMYBUF | IONBF | IOYOURBUF;

/// setvbuf's modes (`_IOLBF` is `_IOFBF` on Win32, MSDN says).
const IOFBF: i32 = 0x0000;
const IOLBF: i32 = 0x0040;

/// EOF.
const EOF: i32 = -1;

/// The buffer a stream reading alone refills with first after fseek (VC6's `_SMALL_BUFSIZ`), so
/// that a seek's next read costs less; the fill after it takes the whole buffer again.
const SMALL_BUFFER: i32 = 512;

mod block;
mod buffer;
mod chars;
mod open;
mod position;
mod print;
mod scanf;
mod table;
#[cfg(target_arch = "x86")]
mod variadic;

pub use block::{fread, fwrite};
pub use buffer::{fflush, setvbuf};
pub use chars::{
    fgetc,
    fgets,
    fgetwc,
    fgetws,
    fputc,
    fputs,
    fputwc,
    fputws,
    getc,
    getchar,
    getwchar,
    putc,
    putchar,
    putwchar,
    ungetc,
    ungetwc,
};
pub use open::{close_at, fclose, fdopen, fopen, open_over};
pub use position::{clearerr, fseek, ftell};
pub use print::{
    fprintf_va,
    fwprintf_va,
    printf_va,
    snprintf_va,
    snwprintf_va,
    sprintf_va,
    swprintf_va,
    vfprintf,
    vfwprintf,
    vprintf,
    vsnprintf,
    vsnwprintf,
    vsprintf,
    vswprintf,
    vwprintf,
    wprintf_va,
};
pub use scanf::{fscanf_va, fwscanf_va, scanf_va, sscanf_va, swscanf_va, wscanf_va};
pub use table::{fcloseall, flush_all, flushall, index, stream};
