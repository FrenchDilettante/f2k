//! The allocator: malloc, calloc, realloc and free over a heap of the C runtime's own (HeapCreate,
//! when the DLL is loaded), _msize and _expand, C++'s operator new and operator delete, and
//! memmove, memcpy, memset, memcmp (which answers -1, 0 or 1, as strcmp does), memchr, _memccpy
//! and _memicmp.
//!
//! As wide's capture shows: malloc(0) and calloc(0, n) hand out a block; realloc(p, 0) frees `p`
//! and answers NULL; realloc(NULL, n) is malloc; a request the heap cannot serve answers NULL with
//! errno untouched; free(NULL) does nothing. _msize is the heap's size of the block (HeapSize),
//! _expand resizes it without moving it (HeapReAlloc's HEAP_REALLOC_IN_PLACE_ONLY), and the C++
//! operators are malloc and free.
//!
//! As process's capture shows, every request reaches the heap rounded up to a multiple of 16 bytes,
//! 16 at least: _msize answers 16 for malloc(1) and new(0), 112 for malloc(100), 5008 for
//! malloc(5000), and 112 for a block _expand shrinks to 100.

use core::sync::atomic::{AtomicUsize, Ordering::Relaxed};

use crate::kernel32;

/// HEAP_ZERO_MEMORY and HEAP_REALLOC_IN_PLACE_ONLY.
const HEAP_ZERO_MEMORY: u32 = 0x08;
const HEAP_REALLOC_IN_PLACE_ONLY: u32 = 0x10;

/// The largest request the allocator passes to the heap (MSVC's `_HEAP_MAXREQ`): beyond it,
/// rounding the size up would wrap.
const MAXIMUM_REQUEST: usize = 0xFFFF_FFE0;

/// The granularity of the blocks the allocator asks of the heap.
const GRANULARITY: usize = 16;

/// The C runtime's heap (0 before the DLL's initialization), set once by the DLL's process attach,
/// before any other thread reaches the C runtime.
static HEAP: AtomicUsize = AtomicUsize::new(0);

/// The DLL's process attach: the heap, growable. False when it cannot be had.
pub fn initialize() -> bool {
    let heap = kernel32::heap_create(0, 0x1000, 0);
    HEAP.store(heap, Relaxed);
    heap != 0
}

/// The C runtime's heap.
fn heap() -> usize {
    HEAP.load(Relaxed)
}

/// The size the heap is asked for a request of `size` bytes: rounded up to a multiple of 16, 16 at
/// least; None beyond the largest request.
fn rounded(size: usize) -> Option<usize> {
    if size > MAXIMUM_REQUEST {
        return None;
    }
    Some(size.max(1).next_multiple_of(GRANULARITY))
}

/// A block of `size` bytes (rounded, as all requests are), zeroed when asked; null when the heap
/// cannot serve it.
pub fn allocate(size: usize, zeroed: bool) -> *mut u8 {
    let Some(size) = rounded(size) else {
        return core::ptr::null_mut();
    };
    let flags = if zeroed { HEAP_ZERO_MEMORY } else { 0 };
    kernel32::heap_alloc(heap(), flags, size)
}

/// A block given back (null: nothing).
///
/// # Safety
///
/// `block` is null or a block of the C runtime's heap, not given back since.
pub unsafe fn release(block: *mut u8) {
    if !block.is_null() {
        // SAFETY: the caller's block, of the C runtime's heap. A block that cannot be given back
        // stays: free has no failure to report.
        let _ = unsafe { kernel32::heap_free(heap(), 0, block) };
    }
}

/// `block` resized to `size` bytes (rounded, as all requests are), its contents kept; null, the
/// block untouched, when the heap cannot serve it.
///
/// # Safety
///
/// `block` is a block of the C runtime's heap.
pub unsafe fn resize(block: *mut u8, size: usize) -> *mut u8 {
    let Some(size) = rounded(size) else {
        return core::ptr::null_mut();
    };
    // SAFETY: the caller's block, of the C runtime's heap.
    unsafe { kernel32::heap_realloc(heap(), 0, block, size) }
}

/// The size of a block of the C runtime's heap.
///
/// # Safety
///
/// `block` is a block of the C runtime's heap.
pub unsafe fn size_of(block: *const u8) -> usize {
    // SAFETY: the caller's block, of the C runtime's heap.
    unsafe { kernel32::heap_size(heap(), 0, block) }
}

/// malloc: a block of `size` bytes.
#[unsafe(export_name = "f2k_export_malloc")]
pub extern "C" fn malloc(size: usize) -> *mut u8 {
    allocate(size, false)
}

/// calloc: `count` elements of `size` bytes, zeroed; NULL when the product overflows.
#[unsafe(export_name = "f2k_export_calloc")]
pub extern "C" fn calloc(count: usize, size: usize) -> *mut u8 {
    match count.checked_mul(size) {
        Some(total) => allocate(total, true),
        None => core::ptr::null_mut(),
    }
}

/// realloc: the block resized, its contents kept up to the smaller size; NULL `block` allocates,
/// a zero `size` frees and answers NULL.
///
/// # Safety
///
/// `block` is null or a block malloc, calloc or realloc handed out.
#[unsafe(export_name = "f2k_export_realloc")]
pub unsafe extern "C" fn realloc(block: *mut u8, size: usize) -> *mut u8 {
    if block.is_null() {
        return allocate(size, false);
    }
    if size == 0 {
        // SAFETY: the caller's block.
        unsafe { release(block) };
        return core::ptr::null_mut();
    }
    // SAFETY: the caller's block.
    unsafe { resize(block, size) }
}

/// free: the block given back.
///
/// # Safety
///
/// `block` is null or a block malloc, calloc or realloc handed out, not freed since.
#[unsafe(export_name = "f2k_export_free")]
pub unsafe extern "C" fn free(block: *mut u8) {
    // SAFETY: the caller's block.
    unsafe { release(block) };
}

/// _msize: the size of a block the allocator handed out (HeapSize's): the request rounded.
///
/// # Safety
///
/// `block` is a block malloc, calloc, realloc, _expand or operator new handed out, not freed since.
#[unsafe(export_name = "f2k_export__msize")]
pub unsafe extern "C" fn msize(block: *const u8) -> usize {
    // SAFETY: the caller's block.
    unsafe { size_of(block) }
}

/// _expand: the block resized to `size` bytes (rounded, as all requests are) where it lies, its
/// contents kept; NULL, the block untouched, when the heap has no room for it there.
///
/// # Safety
///
/// `block` is a block the allocator handed out, not freed since.
#[unsafe(export_name = "f2k_export__expand")]
pub unsafe extern "C" fn expand(block: *mut u8, size: usize) -> *mut u8 {
    let Some(size) = rounded(size) else {
        return core::ptr::null_mut();
    };
    // SAFETY: the caller's block, of the C runtime's heap; it does not move.
    unsafe { kernel32::heap_realloc(heap(), HEAP_REALLOC_IN_PLACE_ONLY, block, size) }
}

/// operator new (`??2@YAPAXI@Z`): a block of `size` bytes, as malloc's. MSVC 6's operator new calls
/// the program's new handler when the heap has none, and this DLL installs none
/// (`_set_new_handler` is not exported yet), so it answers NULL then, as malloc does.
#[unsafe(export_name = "f2k_export_operator_new")]
pub extern "C" fn operator_new(size: usize) -> *mut u8 {
    allocate(size, false)
}

/// operator delete (`??3@YAXPAX@Z`): the block given back, as free gives it (NULL: nothing).
///
/// # Safety
///
/// `block` is null or a block operator new handed out, not deleted since.
#[unsafe(export_name = "f2k_export_operator_delete")]
pub unsafe extern "C" fn operator_delete(block: *mut u8) {
    // SAFETY: the caller's block.
    unsafe { release(block) };
}

/// memmove: `count` bytes copied from `source` to `destination`, the ranges free to overlap;
/// answers `destination`.
///
/// # Safety
///
/// Both ranges are the caller's, `count` bytes each.
#[unsafe(export_name = "f2k_export_memmove")]
pub unsafe extern "C" fn memmove(destination: *mut u8, source: *const u8, count: usize) -> *mut u8 {
    // SAFETY: the caller's ranges.
    unsafe { core::ptr::copy(source, destination, count) };
    destination
}

/// memcpy: `count` bytes copied from `source` to `destination`; answers `destination`. The C
/// runtime reference leaves overlapping ranges undefined; they are copied as memmove copies them.
///
/// # Safety
///
/// Both ranges are the caller's, `count` bytes each.
#[unsafe(export_name = "f2k_export_memcpy")]
pub unsafe extern "C" fn memcpy(destination: *mut u8, source: *const u8, count: usize) -> *mut u8 {
    // SAFETY: the caller's ranges.
    unsafe { core::ptr::copy(source, destination, count) };
    destination
}

/// memset: `count` bytes at `destination` set to `c` (as an unsigned char); answers `destination`.
///
/// # Safety
///
/// `destination` holds `count` bytes.
#[unsafe(export_name = "f2k_export_memset")]
pub unsafe extern "C" fn memset(destination: *mut u8, c: i32, count: usize) -> *mut u8 {
    // SAFETY: the caller's range.
    unsafe { core::ptr::write_bytes(destination, c as u8, count) };
    destination
}

/// The order of two byte ranges, as -1, 0 or 1: the first bytes that differ, as unsigned chars.
fn order(a: &[u8], b: &[u8]) -> i32 {
    a.iter()
        .zip(b)
        .find(|(x, y)| x != y)
        .map_or(0, |(x, y)| x.cmp(y) as i32)
}

/// memcmp: the first `count` bytes' order, as -1, 0 or 1.
///
/// # Safety
///
/// Both ranges hold `count` bytes.
#[unsafe(export_name = "f2k_export_memcmp")]
pub unsafe extern "C" fn memcmp(a: *const u8, b: *const u8, count: usize) -> i32 {
    if count == 0 {
        return 0;
    }
    // SAFETY: the caller's ranges.
    let [a, b] = [a, b].map(|range| unsafe { core::slice::from_raw_parts(range, count) });
    order(a, b)
}

/// memchr: the first of the `count` bytes at `buf` that equals `c` (as an unsigned char); its
/// address, NULL when there is none (a zero count included).
///
/// # Safety
///
/// `buf` holds `count` bytes.
#[unsafe(export_name = "f2k_export_memchr")]
pub unsafe extern "C" fn memchr(buf: *const u8, c: i32, count: usize) -> *const u8 {
    if count == 0 {
        return core::ptr::null();
    }
    // SAFETY: the caller's range.
    let bytes = unsafe { core::slice::from_raw_parts(buf, count) };
    match bytes.iter().position(|&byte| byte == c as u8) {
        Some(i) => {
            // SAFETY: within the caller's range.
            unsafe { buf.add(i) }
        }
        None => core::ptr::null(),
    }
}

/// _memccpy: at most `count` bytes copied from `source` to `destination`, stopping after the
/// first byte equal to `c` (as an unsigned char), which is copied too; the byte after it in
/// `destination`, NULL when no byte matched (all `count` copied).
///
/// # Safety
///
/// Both ranges are the caller's, `count` bytes each.
#[unsafe(export_name = "f2k_export__memccpy")]
pub unsafe extern "C" fn memccpy(
    destination: *mut u8,
    source: *const u8,
    c: i32,
    count: usize,
) -> *mut u8 {
    if count == 0 {
        return core::ptr::null_mut();
    }
    // SAFETY: the caller's range.
    let bytes = unsafe { core::slice::from_raw_parts(source, count) };
    match bytes.iter().position(|&byte| byte == c as u8) {
        Some(i) => {
            // SAFETY: the caller's ranges, `i + 1` bytes.
            unsafe { core::ptr::copy_nonoverlapping(source, destination, i + 1) };
            // SAFETY: within the caller's destination range.
            unsafe { destination.add(i + 1) }
        }
        None => {
            // SAFETY: the caller's ranges, `count` bytes.
            unsafe { core::ptr::copy_nonoverlapping(source, destination, count) };
            core::ptr::null_mut()
        }
    }
}

/// _memicmp: the first `count` bytes' order without regard to case (each lowered in the LC_CTYPE
/// locale), as the difference of the first that differ.
///
/// # Safety
///
/// Both ranges hold `count` bytes.
#[unsafe(export_name = "f2k_export__memicmp")]
pub unsafe extern "C" fn memicmp(a: *const u8, b: *const u8, count: usize) -> i32 {
    if count == 0 {
        return 0;
    }
    // SAFETY: the caller's ranges.
    let [a, b] = [a, b].map(|range| unsafe { core::slice::from_raw_parts(range, count) });
    a.iter()
        .zip(b)
        .map(|(&x, &y)| {
            i32::from(crate::ctype::byte_lower(x)) - i32::from(crate::ctype::byte_lower(y))
        })
        .find(|&difference| difference != 0)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// wide's memory block: realloc growing and shrinking keeps the contents, realloc to zero
    /// frees, calloc zeroes, malloc(0) is a block, an impossible request is NULL with errno
    /// untouched, memmove copies overlapping ranges both ways.
    #[test]
    fn the_allocator_as_captured() {
        initialize();
        // SAFETY: the blocks the allocator hands out, used within their sizes.
        unsafe {
            let p = malloc(16);
            for i in 0..16 {
                *p.add(i) = b'a' + i as u8;
            }
            let q = realloc(p, 4096);
            assert!((0..16).all(|i| *q.add(i) == b'a' + i as u8));
            let p = realloc(q, 8);
            assert!((0..8).all(|i| *p.add(i) == b'a' + i as u8));
            free(p);
            assert!(realloc(realloc(core::ptr::null_mut(), 32), 0).is_null());
            let z = calloc(8, 8);
            assert!((0..64).all(|i| *z.add(i) == 0));
            free(z);
            let empty = malloc(0);
            assert!(!empty.is_null());
            free(empty);
            crate::thread::set_errno(0);
            assert!(malloc(0x7FFF_FFF0).is_null());
            assert_eq!(*crate::thread::errno_address(), 0);
            assert!(calloc(usize::MAX, 2).is_null());
            free(core::ptr::null_mut());

            let mut buf = *b"0123456789";
            let b = buf.as_mut_ptr();
            assert_eq!(memmove(b.add(2), b, 5), b.add(2));
            assert_eq!(&buf, b"0101234789");
            let mut buf = *b"0123456789";
            let b = buf.as_mut_ptr();
            memmove(b, b.add(2), 5);
            assert_eq!(&buf, b"2345656789");
            let mut to = [0u8; 4];
            assert_eq!(
                memcpy(to.as_mut_ptr(), b"abcd".as_ptr(), 3),
                to.as_mut_ptr()
            );
            assert_eq!(&to, b"abc\0");
        }
    }

    /// process's heap block: operator new is malloc (new(0) a block of its own), _msize the
    /// request rounded up to a multiple of 16 (16 at least), operator delete takes NULL; _expand
    /// shrinks a block where it lies, its contents kept, its size rounded the same way.
    #[test]
    fn msize_expand_and_the_operators() {
        initialize();
        // SAFETY: the blocks the allocator hands out, used within their sizes.
        unsafe {
            let (one, hundred) = (operator_new(1), operator_new(100));
            let (zero, again) = (operator_new(0), operator_new(0));
            assert!(![one, hundred, zero, again].iter().any(|p| p.is_null()));
            assert_ne!(zero, again);
            assert_eq!(
                [one, hundred, zero, again].map(|p| msize(p)),
                [16, 112, 16, 16]
            );
            for p in [one, hundred, zero, again] {
                operator_delete(p);
            }
            operator_delete(core::ptr::null_mut());
            let (small, hundred) = (malloc(1), malloc(100));
            assert_eq!([msize(small), msize(hundred)], [16, 112]);
            // realloc and calloc round the same way; calloc's whole block is zeroed.
            let grown = realloc(small, 17);
            assert_eq!(msize(grown), 32);
            let shrunk = realloc(hundred, 3);
            assert_eq!(msize(shrunk), 16);
            let zeroed = calloc(3, 5);
            assert_eq!(msize(zeroed), 16);
            assert!((0..16).all(|i| *zeroed.add(i) == 0));
            for p in [grown, shrunk, zeroed] {
                free(p);
            }
            assert_eq!(rounded(MAXIMUM_REQUEST), Some(MAXIMUM_REQUEST));
            assert_eq!(rounded(MAXIMUM_REQUEST + 1), None);
            let m = malloc(5000);
            assert_eq!(msize(m), 5008);
            for i in 0..100 {
                *m.add(i) = b'a' + (i % 26) as u8;
            }
            let shrunk = expand(m, 100);
            assert_eq!(shrunk, m);
            assert_eq!(msize(shrunk), 112);
            assert!((0..100).all(|i| *shrunk.add(i) == b'a' + (i % 26) as u8));
            assert_eq!(expand(shrunk, 100), m);
            assert_eq!(msize(m), 112);
            assert!(expand(m, MAXIMUM_REQUEST + 1).is_null());
            free(m);
        }
    }

    /// memchr finds the first match in the count (a NUL byte included) and answers NULL for no
    /// match or a zero count; _memccpy copies through the stop byte and answers the byte after
    /// it, all the count and NULL when the stop byte is absent; _memicmp orders without regard
    /// to case, each byte lowered in the LC_CTYPE locale, as the difference of the first that
    /// differ, and compares nothing for a zero count.
    #[test]
    fn memchr_memccpy_and_memicmp() {
        // SAFETY: buffers of the lengths used.
        unsafe {
            let found = b"abcdef";
            let p = found.as_ptr();
            assert_eq!(memchr(p, i32::from(b'c'), 6), p.add(2));
            assert_eq!(memchr(p, i32::from(b'z'), 6), core::ptr::null());
            assert_eq!(memchr(b"a\0c".as_ptr(), 0, 3), b"a\0c".as_ptr().add(1));
            assert_eq!(
                memchr(b"abc".as_ptr(), i32::from(b'a'), 0),
                core::ptr::null()
            );

            let mut dst = [b'#'; 16];
            let r = memccpy(dst.as_mut_ptr(), b"abcxd".as_ptr(), i32::from(b'x'), 5);
            assert_eq!(r, dst.as_mut_ptr().add(4));
            assert_eq!(&dst[..8], b"abcx####");
            let r = memccpy(dst.as_mut_ptr(), b"abcdef".as_ptr(), i32::from(b'x'), 6);
            assert!(r.is_null());
            assert_eq!(&dst[..8], b"abcdef##");
            let r = memccpy(dst.as_mut_ptr(), b"abcdef".as_ptr(), i32::from(b'a'), 0);
            assert!(r.is_null());
            assert_eq!(&dst[..8], b"abcdef##");

            let cmp = |x: &[u8], y: &[u8], n| memicmp(x.as_ptr(), y.as_ptr(), n);
            assert_eq!(cmp(b"ABC", b"abc", 3), 0);
            assert_eq!(cmp(b"aBc", b"Abd", 3), -1);
            assert_eq!(cmp(b"Abd", b"aBc", 3), 1);
            assert!(cmp(b"\xE9", b"e", 1) > 0);
            assert_eq!(cmp(b"x", b"y", 0), 0);
        }
    }

    /// memset fills with the value's low byte; memcmp orders by the first differing bytes as
    /// unsigned chars, and compares nothing for a zero count.
    #[test]
    fn memset_and_memcmp() {
        // SAFETY: buffers of the lengths used.
        unsafe {
            let mut buf = *b"0123456789";
            let b = buf.as_mut_ptr();
            assert_eq!(memset(b.add(2), 0x141, 3), b.add(2));
            assert_eq!(&buf, b"01AAA56789");
            memset(b, 0, 0);
            assert_eq!(&buf, b"01AAA56789");
            let cmp = |x: &[u8], y: &[u8], n| memcmp(x.as_ptr(), y.as_ptr(), n);
            assert_eq!(
                [
                    cmp(b"PE\0\0", b"PE\0\0", 4),
                    cmp(b"abc", b"abd", 3),
                    cmp(b"abd", b"abc", 3),
                    cmp(b"abc", b"abd", 2),
                    cmp(b"\x80", b"\x7F", 1),
                    cmp(b"x", b"y", 0)
                ],
                [0, -1, 1, 0, 1, 0]
            );
            assert_eq!(memcmp(core::ptr::null(), core::ptr::null(), 0), 0);
        }
    }
}
