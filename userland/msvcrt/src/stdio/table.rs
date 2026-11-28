//! The streams' table and their locks: `_iob`'s 20, then those of the C runtime's heap up to
//! 512, each `FILE` reached under its own lock ([`with_stream`]); a free one claimed, and every
//! one flushed or closed at once.

use core::sync::atomic::{AtomicPtr, Ordering};

use super::buffer::flush;
use super::open::close_file;
use super::{EOF, IOREAD, IORW, IOWRT};
use crate::data::{File, IOB, IOB_ENTRIES, STREAMS};
use crate::thread::{set_errno, Lock, EMFILE};

/// Each stream's lock (Windows 2000's per-stream critical section), by index: the C runtime
/// changes a stream's `FILE` only under it ([`with_stream`]). A bare [`Lock`] taken through
/// [`Lock::holding`] (let go when an exception unwinds out of the call), not a `Locked` value: its
/// holder may take it again, as a critical section allows.
static LOCKS: [Lock; STREAMS] = [const { Lock::new() }; STREAMS];

/// The lock of a stream that is not one of the C runtime's (a program's own `FILE`).
static OTHER: Lock = Lock::new();

/// The lock held while the streams are looked through for a free one, or flushed or closed all
/// at once (VC6's `_IOB_SCAN_LOCK`): the streams past `_iob`'s are made and freed only under it.
/// Taken before any stream's own lock.
static SCAN: Lock = Lock::new();

/// The streams past `_iob`'s, by index (VC6's `__piob` past its first 20): each a `FILE` of the C
/// runtime's heap, made when every stream before it is taken (null until then), freed by
/// `_fcloseall`.
static EXTRA: [AtomicPtr<File>; STREAMS - IOB_ENTRIES] =
    [const { AtomicPtr::new(core::ptr::null_mut()) }; STREAMS - IOB_ENTRIES];

/// The stream at `index`: `_iob`'s, or one of the heap's (null when it is not made).
pub(super) fn stream_at(index: usize) -> *mut File {
    match index.checked_sub(IOB_ENTRIES) {
        None => IOB.get().cast::<File>().wrapping_add(index),
        Some(extra) => EXTRA[extra].load(Ordering::Acquire),
    }
}

/// A stream's index among the C runtime's, when it is one of them.
fn index_of(stream: *mut File) -> Option<usize> {
    let offset = (stream as usize).wrapping_sub(stream_at(0) as usize);
    let size = core::mem::size_of::<File>();
    if offset.is_multiple_of(size) && offset / size < IOB_ENTRIES {
        return Some(offset / size);
    }
    if stream.is_null() {
        return None;
    }
    EXTRA
        .iter()
        .position(|extra| extra.load(Ordering::Acquire) == stream)
        .map(|extra| IOB_ENTRIES + extra)
}

/// `body` run over `stream` with the stream's lock held, given its index in `_iob` (none for a
/// stream that is not one of them). It answers what `body` answers. The lock is let go when
/// `body` returns, or when an exception unwinds out of it.
///
/// The `&mut File` lent is the one place the C runtime forms one, and the functions below rely on
/// what a `FILE` the C runtime keeps holds: its `_base`, `_bufsiz`, `_ptr` and `_cnt` describe its
/// buffer (the stream's own, one lent for the call, or one setvbuf was given for the stream's
/// life), as the getc and putc macros programs inline keep them too.
///
/// The lock is recursive for its holder, as Windows 2000's is: a call faulting in its caller's
/// memory holds its stream while the exception's filters run, and a program's `__except` filter
/// that prints on the same stream (the seh fixture's filterprint) goes ahead, its output after
/// what the faulting call had buffered. The C runtime's own code never takes a stream it already
/// holds.
///
/// # Safety
///
/// `stream` is a `FILE` that stays valid for the call: one of `_iob`'s, or one of the caller's.
pub(super) unsafe fn with_stream<R>(
    stream: *mut File,
    body: impl FnOnce(&mut File, Option<usize>) -> R,
) -> R {
    let index = index_of(stream);
    index.map_or(&OTHER, |i| &LOCKS[i]).holding(|| {
        // SAFETY: the caller's stream, valid and aligned, under its lock: no other thread has a
        // reference to it until `body` returns (a program touching `_iob` itself meanwhile breaks
        // the C runtime's contract). The holder takes the lock again only from code an exception
        // runs on top of an interrupted call (a filter): this second `&mut File` aliases the
        // interrupted call's, which the exception stopped between two of its instructions — the
        // one place the C runtime breaks the rule, as Windows 2000's does, by the documented
        // re-entry of its critical section. The interrupted call never runs again when the filter
        // picks the handler (its frames are unwound); a filter that continues the execution
        // resumes it over whatever the filter's call left in the `FILE`.
        body(unsafe { &mut *stream }, index)
    })
}

/// [`with_stream`] over the C runtime's stream `index`, which is made.
pub(super) fn with_iob<R>(index: usize, body: impl FnOnce(&mut File, Option<usize>) -> R) -> R {
    // SAFETY: one of `_iob`'s streams, the DLL's own for the process's life, or one of the heap's,
    // made (the callers': under the scan lock, or one they claimed), freed only by `_fcloseall`.
    unsafe { with_stream(stream_at(index), body) }
}

/// Whether a stream is in use: open for reading, writing or both.
fn in_use(s: &File) -> bool {
    s.flag & (IOREAD | IOWRT | IORW) != 0
}

/// `body` run over each of the C runtime's streams that is made and in use, in index order,
/// under the scan lock and each stream's own lock in turn.
fn each_in_use(mut body: impl FnMut(&mut File)) {
    SCAN.holding(|| {
        for index in 0..STREAMS {
            if stream_at(index).is_null() {
                continue;
            }
            with_iob(index, |s, _| {
                if in_use(s) {
                    body(s);
                }
            });
        }
    })
}

/// Every stream writing flushed, each under its own lock in turn; EOF when one failed.
pub fn flush_all() -> i32 {
    let mut result = 0;
    each_in_use(|s| {
        if s.flag & (IOWRT | IORW) != 0 && s.flag & IOREAD == 0 && flush(s) == EOF {
            result = EOF;
        }
    });
    result
}

/// _flushall: every stream in use flushed (a reading one's buffered input dropped, as fflush
/// drops it): the count of those flushed without an error. fd's nfiles capture: 43 for 40 files
/// and the three standard streams.
#[unsafe(export_name = "f2k_export__flushall")]
pub extern "C" fn flushall() -> i32 {
    let mut count = 0;
    each_in_use(|s| {
        if flush(s) != EOF {
            count += 1;
        }
    });
    count
}

/// _fcloseall: every stream in use but stdin, stdout and stderr closed, as fclose closes it, and
/// the streams of the heap freed: the count closed without an error (fd's nfiles capture: 40,
/// then 0).
#[unsafe(export_name = "f2k_export__fcloseall")]
pub extern "C" fn fcloseall() -> i32 {
    let mut count = 0;
    SCAN.holding(|| {
        for index in 3..STREAMS {
            let stream = stream_at(index);
            if stream.is_null() {
                continue;
            }
            let closed = with_iob(index, |s, _| in_use(s) && close_file(s) != EOF);
            if closed {
                count += 1;
            }
            if let Some(extra) = index.checked_sub(IOB_ENTRIES) {
                EXTRA[extra].store(core::ptr::null_mut(), Ordering::Release);
                // SAFETY: a stream of the C runtime's heap, made by `claim`, no longer reachable
                // through the table; a program still holding it holds a stream that is closed.
                unsafe { crate::heap::release(stream.cast()) };
            }
        }
    });
    count
}

/// `_iob`'s stream `index`, as programs are handed it.
pub fn stream(index: usize) -> *mut File {
    stream_at(index)
}

/// A stream's index in `_iob`; none for any other address (a program's own `FILE`, or none).
pub fn index(stream: *mut File) -> Option<usize> {
    index_of(stream)
}

/// The first free stream claimed for descriptor `fd` with the `_flag` bits `flag`, as VC6's
/// `_getstream` finds it: the first of the streams made that is not in use, or else the first not
/// made yet, made of the C runtime's heap (fd's nfiles capture: 40 files open at once). Its index,
/// or none with EMFILE when all 512 are in use (or the heap has no room for the next). Under the
/// scan lock; each stream is looked at, and claimed when free, under its own lock.
pub(super) fn claim(flag: i32, fd: i32) -> Option<usize> {
    let claimed = File {
        flag,
        file: fd,
        ..File::UNUSED
    };
    let found = SCAN.holding(|| {
        (0..STREAMS).find_map(|index| {
            if stream_at(index).is_null() {
                let made =
                    crate::heap::allocate(core::mem::size_of::<File>(), false).cast::<File>();
                if made.is_null() {
                    return Some(None);
                }
                // SAFETY: a new block of the C runtime's heap, a `FILE`'s size, aligned for one;
                // no other thread reaches it until the table holds it.
                unsafe { made.write(claimed) };
                EXTRA[index - IOB_ENTRIES].store(made, Ordering::Release);
                return Some(Some(index));
            }
            with_iob(index, |s, _| {
                let free = !in_use(s);
                if free {
                    *s = claimed;
                }
                free.then_some(Some(index))
            })
        })
    });
    let found = found.flatten();
    if found.is_none() {
        set_errno(EMFILE);
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Streams past `_iob`'s 20 are made of the heap as the ones before them are taken (fd's
    /// nfiles capture: 40 files open at once), each found again by its address; _flushall
    /// flushes every stream in use (the three standard ones too: the capture's 43 for 40 files),
    /// and _fcloseall closes all but those three and frees the heap's. (Their descriptors are not
    /// open on the host, so no close succeeds: 0 counted.)
    #[test]
    fn streams_grow_past_iob() {
        let _iob = crate::data::IOB_TESTS
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        crate::data::open_standard_streams();
        let claimed: Vec<usize> = (0..40)
            .map(|fd| claim(IOWRT, 100 + fd).expect("a free stream"))
            .collect();
        assert_eq!(claimed, (3..43).collect::<Vec<_>>());
        for &index in &claimed {
            let stream = stream_at(index);
            assert!(!stream.is_null());
            assert_eq!(index_of(stream), Some(index));
        }
        assert_eq!(index_of(core::ptr::null_mut()), None);
        assert_eq!(flushall(), 43);
        assert_eq!(fcloseall(), 0);
        assert!(EXTRA
            .iter()
            .all(|extra| extra.load(Ordering::Relaxed).is_null()));
        assert!((3..IOB_ENTRIES).all(|index| with_iob(index, |s, _| !in_use(s))));
        assert_eq!(fcloseall(), 0);
        assert_eq!(claim(IOREAD, 7), Some(3));
        with_iob(3, |s, _| *s = File::UNUSED);
    }
}
