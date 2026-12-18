//! The log file: `\WINNT\f2klog.txt` on the boot volume, the kernel's lasting record on a machine
//! with no debug port. Windows 2000 writes `ntbtlog.txt` there under `/BOOTLOG`; F2K writes its
//! file-class lines ([`super::Class::File`]: the kernel's and the system's events, nothing a
//! program does) there under the kernel option `bootlog`, and nothing at all without it: a boot
//! without the option leaves the volume as it found it.
//!
//! The file opens at the boot volume's mount ([`open`]), when the volume is there to hold it; a
//! line from before then goes to the debug port and the screen alone, never kept for later. An
//! earlier boot's file over [`ROTATE_ABOVE`] bytes becomes `f2klog.old` (one generation, an older
//! one replaced) and a new file starts ([`start_for`]); a smaller one is appended to. Each boot
//! starts with a header line ([`format_header`]), then a brief hardware summary
//! (`super::summary`). The file closes at the shutdown ([`close`]), after its `shutdown: <action>`
//! line and before the volume's flush, which then writes the volume out clean.
//!
//! A line is `YYYY-MM-DD hh:mm:ss.mmm tag: text` and CRLF ([`format_line`]), local time (UTC: no
//! time zone is set), the tag left out when the text starts with it already.
//!
//! File lines fire under locks and above the passive level (a start on demand under its lock, the
//! keyboard's at the dispatch level), where the volume, whose lock waits, may not be taken. So a
//! line never writes the volume itself: it is formatted at once, into [`LINE_BYTES`] at most
//! (DbgPrint's limit), and copied into a ring ([`Ring`]) under a high-level lock, and the log's
//! writer thread, a system thread at the passive level, appends what the ring holds to the file:
//! Windows 2000's split between IoWriteErrorLogEntry and the I/O manager's error log thread. The
//! line takes no other lock, the dispatcher's included (a line may fire under it), so it does not
//! wake the writer either: the writer looks every [`WRITER_INTERVAL_MS`]. A line that finds the
//! ring full is lost, and the writer says how many were once it has caught up. The writes go
//! through the volume's synchronous file path; the shutdown's close writes out what the ring still
//! holds.

use core::fmt::{self, Write as _};

/// The directory the file is in, from the volume's root: the system root, beside `ntbtlog.txt`.
pub const DIRECTORY: &[u8] = b"WINNT";
/// The file's path from the volume's root.
pub const PATH: &[u8] = b"WINNT\\f2klog.txt";
/// The file's name in [`DIRECTORY`].
pub const NAME: &[u8] = b"f2klog.txt";
/// The earlier generation's path, and its name.
pub const OLD_PATH: &[u8] = b"WINNT\\f2klog.old";
pub const OLD_NAME: &[u8] = b"f2klog.old";

/// The size past which an earlier boot's file is set aside as the old generation at the open.
pub const ROTATE_ABOVE: u32 = 256 * 1024;

/// The longest line, its line end included: DbgPrint's limit. A longer one is cut.
pub const LINE_BYTES: usize = 512;

/// The ring's size: about a hundred lines waiting for the writer.
pub const RING_BYTES: usize = 16 * 1024;

/// How often the writer looks at the ring.
pub const WRITER_INTERVAL_MS: u32 = 200;

/// The kernel option that turns the file on (Windows' `/BOOTLOG`).
pub const OPTION: &[u8] = b"bootlog";

/// What the open does with the file it finds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Start {
    /// None there: a new file.
    Create,
    /// One at most [`ROTATE_ABOVE`] bytes long: this boot's lines go after its own.
    Append,
    /// A longer one: it becomes the old generation, and a new file starts.
    Rotate,
}

/// What the open does with an earlier boot's file of `existing` bytes (none: no file).
pub fn start_for(existing: Option<u32>) -> Start {
    match existing {
        None => Start::Create,
        Some(size) if size > ROTATE_ABOVE => Start::Rotate,
        Some(_) => Start::Append,
    }
}

/// One line of the file as it is formatted: at most [`LINE_BYTES`], the line end always fitting.
pub struct Line {
    bytes: [u8; LINE_BYTES],
    len: usize,
}

impl Line {
    /// The room the text has: the line end's two bytes are kept.
    const TEXT: usize = LINE_BYTES - 2;

    pub const fn new() -> Self {
        Line {
            bytes: [0; LINE_BYTES],
            len: 0,
        }
    }

    /// The line so far.
    pub fn as_bytes(&self) -> &[u8] {
        &self.bytes[..self.len]
    }

    /// `bytes` put in at `at`, what follows moved up, the end cut at the text's room (at a
    /// character's boundary).
    fn insert(&mut self, at: usize, bytes: &[u8]) {
        let count = bytes.len().min(Self::TEXT - at);
        let mut kept = (self.len - at).min(Self::TEXT - at - count);
        while kept < self.len - at && self.bytes[at + kept] & 0xC0 == 0x80 {
            kept -= 1;
        }
        self.bytes.copy_within(at..at + kept, at + count);
        self.bytes[at..at + count].copy_from_slice(&bytes[..count]);
        self.len = at + count + kept;
    }

    /// `count` bytes at `at` taken out.
    fn remove(&mut self, at: usize, count: usize) {
        self.bytes.copy_within(at + count..self.len, at);
        self.len -= count;
    }

    /// The line end, CRLF, as Windows' own text logs end their lines.
    fn end(&mut self) {
        self.bytes[self.len..self.len + 2].copy_from_slice(b"\r\n");
        self.len += 2;
    }
}

impl Default for Line {
    fn default() -> Self {
        Self::new()
    }
}

/// Text past the room is cut, at a character's boundary; the write never fails.
impl fmt::Write for Line {
    fn write_str(&mut self, text: &str) -> fmt::Result {
        let mut count = text.len().min(Self::TEXT - self.len);
        while !text.is_char_boundary(count) {
            count -= 1;
        }
        self.bytes[self.len..self.len + count].copy_from_slice(&text.as_bytes()[..count]);
        self.len += count;
        Ok(())
    }
}

/// A FILETIME as the file shows it: `YYYY-MM-DD hh:mm:ss`, and `.mmm` with `millis`.
fn write_time(out: &mut Line, filetime: u64, millis: bool) {
    let time = rtl::time::system_time_from_filetime(filetime);
    let _ = write!(
        out,
        "{:04}-{:02}-{:02} {:02}:{:02}:{:02}",
        time.year, time.month, time.day, time.hour, time.minute, time.second
    );
    if millis {
        let _ = write!(out, ".{:03}", time.milliseconds);
    }
}

/// What the debug port puts before a line, which a raw line carries in its own text: the file
/// has no use for it.
const DEBUG_PREFIX: &[u8] = b"F2K: ";

/// A line as the file holds it: the time `filetime`, the tag and the text, the line end. A text
/// that starts with `F2K: ` (a raw line's own) loses it; one that starts with the tag and `: `
/// (`vbe: 640x480x32`, tag `vbe`) is not given the tag twice.
pub fn format_line(line: &mut Line, filetime: u64, tag: &str, text: fmt::Arguments<'_>) {
    write_time(line, filetime, true);
    let _ = line.write_char(' ');
    let at = line.len;
    let _ = line.write_fmt(text);
    if line.bytes[at..line.len].starts_with(DEBUG_PREFIX) {
        line.remove(at, DEBUG_PREFIX.len());
    }
    let own = &line.bytes[at..line.len];
    let tagged = own.starts_with(tag.as_bytes()) && own[tag.len()..].starts_with(b": ");
    if !tagged {
        line.insert(at, tag.as_bytes());
        line.insert(at + tag.len().min(Line::TEXT - at), b": ");
    }
    line.end();
}

/// The line a boot starts its part of the file with, `=== F2K boot YYYY-MM-DD hh:mm:ss ===`, as
/// `ntbtlog.txt` starts each boot's part with the system's version and the date.
pub fn format_header(line: &mut Line, filetime: u64) {
    let _ = line.write_str("=== F2K boot ");
    write_time(line, filetime, false);
    let _ = line.write_str(" ===");
    line.end();
}

/// The lines waiting for the writer, a byte stream of whole lines in the order they came, and how
/// many were lost to a full ring since the writer last looked.
pub struct Ring {
    bytes: [u8; RING_BYTES],
    /// Where the oldest byte waiting is, and how many wait.
    start: usize,
    len: usize,
    lost: u32,
    /// The latest line's time, for a line that cannot read the clock.
    stamp: u64,
}

impl Ring {
    pub const fn new() -> Self {
        Ring {
            bytes: [0; RING_BYTES],
            start: 0,
            len: 0,
            lost: 0,
            stamp: 0,
        }
    }

    /// Keep `line`, stamped `stamp`, whole: false, and the line counted lost, when it does not fit.
    pub fn push(&mut self, line: &[u8], stamp: u64) -> bool {
        if line.len() > RING_BYTES - self.len {
            self.lost = self.lost.saturating_add(1);
            return false;
        }
        let at = (self.start + self.len) % RING_BYTES;
        let first = line.len().min(RING_BYTES - at);
        self.bytes[at..at + first].copy_from_slice(&line[..first]);
        self.bytes[..line.len() - first].copy_from_slice(&line[first..]);
        self.len += line.len();
        self.stamp = self.stamp.max(stamp);
        true
    }

    /// The oldest bytes waiting, as many as `out` holds, into it: how many.
    pub fn take(&mut self, out: &mut [u8]) -> usize {
        let count = out.len().min(self.len);
        let first = count.min(RING_BYTES - self.start);
        out[..first].copy_from_slice(&self.bytes[self.start..self.start + first]);
        out[first..count].copy_from_slice(&self.bytes[..count - first]);
        self.start = (self.start + count) % RING_BYTES;
        self.len -= count;
        count
    }

    /// The lines lost since the last call.
    pub fn take_lost(&mut self) -> u32 {
        core::mem::take(&mut self.lost)
    }

    /// The latest line's time.
    pub fn stamp(&self) -> u64 {
        self.stamp
    }
}

impl Default for Ring {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(target_arch = "x86")]
pub use target::{close, line, open};

/// The host build has no volume: a line goes nowhere.
#[cfg(not(target_arch = "x86"))]
pub fn line(_tag: &str, _text: fmt::Arguments<'_>) {}

#[cfg(target_arch = "x86")]
mod target {
    use core::fmt;
    use core::sync::atomic::{AtomicBool, AtomicU32, Ordering};

    use super::*;
    use crate::block::lock::DeviceLock;
    use crate::fs::fat32::lookup::{self, File, LookupError};
    use crate::fs::fat32::volume::Volume;
    use crate::fs::fat32::write;
    use crate::fs::file::{with_records, FileRecordId, ACCESS_WRITE};
    use crate::fs::volume::with_volume;
    use crate::interrupt::irql::{CLOCK, HIGH};
    use crate::level::{raised, High, LevelCell};
    use crate::pcr::pcr;
    use crate::sched::event::WorkEvent;
    use crate::sched::wait::WaitReason;
    use crate::status::{NtStatus, STATUS_OBJECT_NAME_COLLISION, STATUS_OBJECT_PATH_NOT_FOUND};

    /// Whether lines go to the ring: from the open to the close.
    static OPEN: AtomicBool = AtomicBool::new(false);

    /// The lines waiting for the writer: high-level state, as a line may come from any level
    /// below the highest.
    static RING: LevelCell<High, Ring> = LevelCell::new(Ring::new());

    /// Lines that came at the highest level, which no lock can be raised to: lost, and counted.
    static UNQUEUED: AtomicU32 = AtomicU32::new(0);

    /// The open file: its entry, and the system's open of it, which refuses every other open (the
    /// event log's files are its service's alone on Windows 2000). None before the open and after
    /// the close. Behind a wait lock: its holder writes the volume.
    static FILE: DeviceLock<Option<LogFile>> = DeviceLock::new(None);

    struct LogFile {
        file: File,
        record: FileRecordId,
    }

    /// The writer's event, which nothing sets: its timed wait is the writer's interval.
    static WORK: WorkEvent = WorkEvent::new();

    /// The writer's priority: Windows 2000's delayed worker threads' (the error log thread is
    /// one of their work items).
    const WRITER_PRIORITY: i8 = 12;

    /// One file-class line to the ring, while the file is open: formatted here, written by the
    /// writer. Any level, any lock held but the ring's.
    pub fn line(tag: &str, text: fmt::Arguments<'_>) {
        if !OPEN.load(Ordering::Acquire) {
            return;
        }
        let level = pcr().current();
        if level >= HIGH {
            UNQUEUED.fetch_add(1, Ordering::Relaxed);
            return;
        }
        // The clock is read at the clock's level: a line from at or above it takes the latest
        // line's time.
        let stamp = if level < CLOCK {
            crate::time::system_filetime()
        } else {
            raised::<High, _>(|high| RING.get(high).stamp())
        };
        let mut formatted = Line::new();
        format_line(&mut formatted, stamp, tag, text);
        raised::<High, _>(|high| RING.get(high).push(formatted.as_bytes(), stamp));
    }

    /// Open the file, when the kernel command line says `bootlog` and the boot volume has a
    /// `\WINNT` directory: the earlier file set aside or appended to ([`start_for`]), the boot's
    /// header and the hardware summary queued, and the writer started. Boot context, at the boot
    /// volume's mount, before the first process.
    pub fn open() {
        use crate::boot::cmdline::{kernel_command_line, kernel_option};
        if !kernel_option(kernel_command_line(), OPTION) {
            return;
        }
        FILE.init();
        WORK.init();
        let Some(Ok(file)) = with_volume(open_on) else {
            return;
        };
        let Ok(record) = with_records(|records| records.open_system(file, ACCESS_WRITE)) else {
            return;
        };
        held(|log| *log = Some(LogFile { file, record }));
        let mut header = Line::new();
        let now = crate::time::system_filetime();
        format_header(&mut header, now);
        raised::<High, _>(|high| RING.get(high).push(header.as_bytes(), now));
        OPEN.store(true, Ordering::Release);
        super::super::summary::write();
        crate::sched::idle::start_system_thread(
            crate::sched::database::LOG_WRITER_THREAD,
            writer,
            WRITER_PRIORITY,
        );
    }

    /// The file on `volume`, ready for this boot's lines: an earlier boot's, or a new one.
    fn open_on(volume: &mut Volume) -> Result<File, NtStatus> {
        let directory = match lookup::lookup(volume, DIRECTORY) {
            Ok(directory) if directory.directory => directory,
            _ => return Err(STATUS_OBJECT_PATH_NOT_FOUND),
        };
        let existing = file_at(volume, PATH)?;
        match start_for(existing.map(|file| file.size)) {
            Start::Append => existing.ok_or(STATUS_OBJECT_PATH_NOT_FOUND),
            Start::Create => create(volume, &directory),
            Start::Rotate => {
                let old = file_at(volume, OLD_PATH)?;
                let current = existing.ok_or(STATUS_OBJECT_PATH_NOT_FOUND)?;
                write::rename(
                    volume,
                    &current,
                    directory.first_cluster,
                    OLD_NAME,
                    old.as_ref(),
                )?;
                create(volume, &directory)
            }
        }
    }

    /// The file `path` names; none when there is none. A directory by that name is in the way.
    fn file_at(volume: &mut Volume, path: &[u8]) -> Result<Option<File>, NtStatus> {
        match lookup::lookup(volume, path) {
            Ok(file) if file.directory => Err(STATUS_OBJECT_NAME_COLLISION),
            Ok(file) => Ok(Some(file)),
            Err(LookupError::NotFound) => Ok(None),
            Err(error) => Err(error.status()),
        }
    }

    /// A new, empty file in `directory`.
    fn create(volume: &mut Volume, directory: &File) -> Result<File, NtStatus> {
        let mut file = File::plain(0, 0, false);
        // FAT's archive bit, as a new file's create sets it (FILE_ATTRIBUTE_ARCHIVE).
        file.attributes = 0x20;
        file.times = crate::fs::io::now();
        write::create_entry(volume, directory.first_cluster, NAME, &mut file)?;
        Ok(file)
    }

    /// Run `body` on the open file, holding its lock: a critical region of the running thread.
    fn held<R>(body: impl FnOnce(&mut Option<LogFile>) -> R) -> R {
        crate::process::threads::critical_region(|| FILE.with(body))
    }

    /// The writer's routine: every interval, what the ring holds to the file. Never returns.
    extern "C" fn writer(_start: u32, _context: u32) -> ! {
        let interval = i64::from(WRITER_INTERVAL_MS) * 10_000;
        loop {
            crate::sched::wait::wait_current_for(WORK.id(), WaitReason::Executive, Some(interval));
            held(|log| {
                if let Some(log) = log {
                    write_out(log);
                }
            });
        }
    }

    /// Everything the ring holds appended to the file, then the count of lines lost meanwhile, if
    /// any. A write the volume refuses loses what it carried.
    fn write_out(log: &mut LogFile) {
        let mut chunk = [0u8; 1024];
        loop {
            let (count, lost) = raised::<High, _>(|high| {
                let mut ring = RING.get(high);
                let count = ring.take(&mut chunk);
                (count, if count == 0 { ring.take_lost() } else { 0 })
            });
            if count != 0 {
                append(log, &chunk[..count]);
                continue;
            }
            let lost = lost.saturating_add(UNQUEUED.swap(0, Ordering::Relaxed));
            if lost != 0 {
                let mut notice = Line::new();
                let now = crate::time::system_filetime();
                format_line(&mut notice, now, "log", format_args!("{lost} lines lost"));
                append(log, notice.as_bytes());
            }
            return;
        }
    }

    /// `data` at the file's end; the system's open follows the entry.
    fn append(log: &mut LogFile, data: &[u8]) {
        let end = log.file.size;
        let written = with_volume(|volume| write::write_at(volume, &mut log.file, end, data));
        if written == Some(Ok(())) {
            let file = log.file;
            with_records(|records| records.get_mut(log.record).file = file);
        }
    }

    /// Close the file: no line goes to it from here on, what the ring holds is written, the
    /// file's write time set, and the system's open of it ended. The shutdown's step after its
    /// first line, before the volume is closed to changes and flushed. Nothing when the file is
    /// not open. Passive level, holding no volume lock.
    pub fn close() {
        if !OPEN.swap(false, Ordering::AcqRel) {
            return;
        }
        held(|log| {
            let Some(mut log) = log.take() else {
                return;
            };
            write_out(&mut log);
            let now = crate::fs::io::now();
            log.file.times.write_time = now.write_time;
            log.file.times.write_date = now.write_date;
            log.file.times.access_date = now.access_date;
            let _ = with_volume(|volume| write::update_entry(volume, &log.file));
            with_records(|records| {
                let _ = records.cleanup(log.record, ACCESS_WRITE, 0, false);
                records.close(log.record);
            });
        });
    }
}

#[cfg(test)]
mod tests {
    use std::string::String;
    use std::vec::Vec;

    use super::*;

    /// 2026-11-28 14:03:12.345 UTC as a FILETIME.
    const WHEN: u64 = 134_403_481_923_450_000;

    fn line(tag: &str, text: fmt::Arguments<'_>) -> String {
        let mut line = Line::new();
        format_line(&mut line, WHEN, tag, text);
        String::from_utf8(line.as_bytes().to_vec()).unwrap()
    }

    /// The time to the millisecond, the tag, the text, CRLF.
    #[test]
    fn a_line_is_the_time_the_tag_and_the_text() {
        assert_eq!(
            line("mm", format_args!("paging file: {} pages", 2048)),
            "2026-11-28 14:03:12.345 mm: paging file: 2048 pages\r\n"
        );
    }

    /// A text that starts with its tag keeps it once; a raw line's `F2K: ` goes.
    #[test]
    fn the_tag_is_not_repeated_and_the_debug_prefix_goes() {
        assert_eq!(
            line("vbe", format_args!("vbe: 640x480x32")),
            "2026-11-28 14:03:12.345 vbe: 640x480x32\r\n"
        );
        assert_eq!(
            line("shutdown", format_args!("F2K: shutdown: ShutdownNoReboot")),
            "2026-11-28 14:03:12.345 shutdown: ShutdownNoReboot\r\n"
        );
        // A word that only starts like the tag is no tag.
        assert_eq!(
            line("kbd", format_args!("kbdx: y")),
            "2026-11-28 14:03:12.345 kbd: kbdx: y\r\n"
        );
    }

    /// A line past the limit is cut, at a character's boundary, and still ends its line.
    #[test]
    fn a_long_line_is_cut_and_still_ends() {
        // The text fills the room, then the tag's 7 bytes cut it mid-character: one byte more
        // goes (the helper's UTF-8 check holds the cut to a boundary).
        let long = "é".repeat(400);
        let text = line("boots", format_args!("{long}"));
        assert_eq!(text.len(), LINE_BYTES - 1);
        assert!(text.ends_with("é\r\n"));
        assert!(text.starts_with("2026-11-28 14:03:12.345 boots: éé"));
        // The tag goes in ahead of a full text, which is cut to make room.
        let full = "x".repeat(600);
        let text = line("boot", format_args!("{full}"));
        assert_eq!(text.len(), LINE_BYTES);
        assert!(text.starts_with("2026-11-28 14:03:12.345 boot: xxx"));
        assert!(text.ends_with("x\r\n"));
    }

    /// The boot's header: the date and time to the second.
    #[test]
    fn the_header_names_the_boot_and_its_time() {
        let mut header = Line::new();
        format_header(&mut header, WHEN);
        assert_eq!(
            header.as_bytes(),
            b"=== F2K boot 2026-11-28 14:03:12 ===\r\n"
        );
    }

    /// The 256 KiB rule: no file, a new one; up to 256 KiB, appended to; past it, set aside.
    #[test]
    fn a_file_past_256_kib_is_set_aside_at_the_open() {
        assert_eq!(start_for(None), Start::Create);
        assert_eq!(start_for(Some(0)), Start::Append);
        assert_eq!(start_for(Some(256 * 1024)), Start::Append);
        assert_eq!(start_for(Some(256 * 1024 + 1)), Start::Rotate);
        assert_eq!(start_for(Some(u32::MAX)), Start::Rotate);
    }

    /// The ring gives its lines back in order, across its end; a line that does not fit is lost
    /// whole and counted, once.
    #[test]
    fn the_ring_keeps_whole_lines_in_order_and_counts_the_lost() {
        let mut ring = Ring::new();
        let line = [b'a'; 1000];
        for _ in 0..16 {
            assert!(ring.push(&line, 1));
        }
        assert!(!ring.push(&line, 2), "384 bytes left");
        assert!(ring.push(&line[..384], 3));
        assert!(!ring.push(b"x", 4));
        assert_eq!(ring.stamp(), 3, "a lost line's time is not kept");
        let mut out = [0u8; 10_000];
        assert_eq!(ring.take(&mut out), 10_000);
        // Across the end: the next line wraps.
        assert!(ring.push(&[b'b'; 9000], 5));
        let mut all = Vec::new();
        loop {
            let count = ring.take(&mut out[..700]);
            if count == 0 {
                break;
            }
            all.extend_from_slice(&out[..count]);
        }
        assert_eq!(all.len(), 6384 + 9000);
        assert!(all[..6384].iter().all(|&byte| byte == b'a'));
        assert!(all[6384..].iter().all(|&byte| byte == b'b'));
        assert_eq!(ring.take_lost(), 2);
        assert_eq!(ring.take_lost(), 0);
    }
}
