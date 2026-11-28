//! flushkept.exe: a file written and flushed, its handle kept open, so that the machine's sudden
//! end finds it on the disk. FlushFileBuffers sends a file's bytes and its directory entry to the
//! medium before it returns, as Windows 2000's FastFat does (FatCommonFlushBuffers), whatever
//! the cache still holds.
//!
//! It writes `\FLUSHED.TMP`, `SIZE` bytes in `CHUNK`-byte writes, byte `n` being `n % 251 + 1`,
//! calls FlushFileBuffers, prints one line, and then sleeps with the handle still open: the test
//! (`test_flush_kept.py`) ends the machine there, with no shutdown, and reads the disk.

#![no_std]
#![no_main]

exe::entry!(main);

/// The file, and how many bytes it gets, in writes of how many.
const PATH: &[u8; 12] = b"\\FLUSHED.TMP";
const SIZE: usize = 70_000;
const CHUNK: usize = 1_000;

/// The byte at `offset` of the file.
fn pattern(offset: usize) -> u8 {
    (offset % 251 + 1) as u8
}

/// One line on the standard output.
fn say(line: core::fmt::Arguments<'_>) {
    let _ = exe::stdout().print(format_args!("{line}\r\n"));
}

fn main() -> u32 {
    let mut path = [0u16; PATH.len()];
    for (unit, byte) in path.iter_mut().zip(PATH) {
        *unit = u16::from(*byte);
    }
    let Ok(file) = exe::create_file(&path, false) else {
        say(format_args!("FLUSHED.TMP created: no"));
        return 1;
    };
    let mut chunk = [0u8; CHUNK];
    for start in (0..SIZE).step_by(CHUNK) {
        for (at, byte) in chunk.iter_mut().enumerate() {
            *byte = pattern(start + at);
        }
        if file.write(&chunk).is_err() {
            say(format_args!("FLUSHED.TMP written: no"));
            return 1;
        }
    }
    let flushed = file.flush().is_ok();
    say(format_args!(
        "FLUSHED.TMP written and flushed: {}",
        if flushed { "yes" } else { "no" }
    ));
    // The handle stays open: the machine ends here, before any cleanup or close.
    loop {
        exe::sleep(exe::INFINITE);
    }
}
