//! GetBitmapDimensionEx and SetBitmapDimensionEx: the dimension a bitmap carries beside its
//! extent (the SIZE the calls answer), 0,0 until set. The kernel's bitmap description carries no
//! room for it, so gdi32 keeps it here, keyed by the bitmap's handle, and lets it go when the
//! bitmap is deleted ([`forget`]).

use core::sync::atomic::{AtomicBool, Ordering};

use rtl::array_vec::ArrayVec;
use rtl::gdi::Size;
use rtl::sync::{Locked, RawLock};

use super::*;

/// How many bitmaps' dimensions are kept at once.
const CAPACITY: usize = 256;

/// One bitmap's dimension: its handle's (cx, cy).
type Entry = (u32, i32, i32);

/// A spin lock over the dimensions: one word, taken with a compare-and-swap.
struct Spin(AtomicBool);

// SAFETY: `lock` returns only once the calling thread holds the word, which no other thread then
// holds until the matching `unlock`; the acquire and release orderings pass what one holder
// wrote to the next.
unsafe impl RawLock for Spin {
    fn lock(&self) {
        while self
            .0
            .compare_exchange_weak(false, true, Ordering::Acquire, Ordering::Relaxed)
            .is_err()
        {
            core::hint::spin_loop();
        }
    }

    fn unlock(&self) {
        self.0.store(false, Ordering::Release);
    }
}

/// The dimensions of the bitmaps that have one set, behind the lock (the table made at the first
/// use).
static DIMENSIONS: Locked<Option<ArrayVec<Entry, CAPACITY>>, Spin> =
    Locked::new(Spin(AtomicBool::new(false)), None);

/// Run `f` on the dimensions table.
fn with_table<R>(f: impl FnOnce(&mut ArrayVec<Entry, CAPACITY>) -> R) -> R {
    DIMENSIONS.with(|table| f(table.get_or_insert_with(ArrayVec::new)))
}

/// The dimension `handle` has in `table`: (0, 0) when never set.
fn get_in(table: &ArrayVec<Entry, CAPACITY>, handle: u32) -> (i32, i32) {
    table
        .as_slice()
        .iter()
        .find(|entry| entry.0 == handle)
        .map_or((0, 0), |entry| (entry.1, entry.2))
}

/// `handle`'s dimension in `table` set to (`cx`, `cy`), the one it had answered.
fn set_in(table: &mut ArrayVec<Entry, CAPACITY>, handle: u32, cx: i32, cy: i32) -> (i32, i32) {
    let old = get_in(table, handle);
    match table
        .as_mut_slice()
        .iter_mut()
        .find(|entry| entry.0 == handle)
    {
        Some(entry) => {
            entry.1 = cx;
            entry.2 = cy;
        }
        None => {
            let _ = table.try_push((handle, cx, cy));
        }
    }
    old
}

/// `handle`'s dimension in `table` let go.
fn forget_in(table: &mut ArrayVec<Entry, CAPACITY>, handle: u32) {
    if let Some(at) = table.as_slice().iter().position(|entry| entry.0 == handle) {
        let entries = table.as_mut_slice();
        entries.copy_within(at + 1.., at);
        table.truncate(table.len() - 1);
    }
}

/// The SIZE at `at` (when not null) written with (`cx`, `cy`).
fn write_size(at: usize, cx: i32, cy: i32) {
    if at != 0 {
        // SAFETY: the caller's SIZE's room.
        unsafe { (at as *mut Size).write_unaligned(Size { cx, cy }) };
    }
}

/// GetBitmapDimensionEx: the bitmap's dimension into the SIZE at `size` (when given); FALSE with
/// ERROR_INVALID_HANDLE for a handle that names no bitmap.
#[unsafe(export_name = "f2k_export_GetBitmapDimensionEx")]
pub extern "system" fn get_bitmap_dimension_ex(bitmap: usize, size: usize) -> u32 {
    if describe(bitmap).is_none() {
        return failed(ERROR_INVALID_HANDLE).unwrap_or(0);
    }
    let (cx, cy) = with_table(|table| get_in(table, bitmap as u32));
    write_size(size, cx, cy);
    1
}

/// SetBitmapDimensionEx: the bitmap's dimension set to (`width`, `height`), the one it had into
/// the SIZE at `previous` (when given); FALSE with ERROR_INVALID_HANDLE for a handle that names
/// no bitmap.
#[unsafe(export_name = "f2k_export_SetBitmapDimensionEx")]
pub extern "system" fn set_bitmap_dimension_ex(
    bitmap: usize,
    width: i32,
    height: i32,
    previous: usize,
) -> u32 {
    if describe(bitmap).is_none() {
        return failed(ERROR_INVALID_HANDLE).unwrap_or(0);
    }
    let (cx, cy) = with_table(|table| set_in(table, bitmap as u32, width, height));
    write_size(previous, cx, cy);
    1
}

/// The dimension of the deleted bitmap `object` let go.
pub(crate) fn forget(object: usize) {
    with_table(|table| forget_in(table, object as u32));
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The dimensions table, as the bitmaps2 capture pins its behavior: a bitmap never set reads
    /// 0,0, setting answers the previous (0,0 the first time), a negative dimension is kept, and
    /// a forgotten handle reads 0,0 again.
    #[test]
    fn dimensions_set_read_and_forget() {
        let mut table = ArrayVec::new();
        assert_eq!(get_in(&table, 0x100), (0, 0));
        assert_eq!(set_in(&mut table, 0x100, 100, 50), (0, 0));
        assert_eq!(get_in(&table, 0x100), (100, 50));
        assert_eq!(set_in(&mut table, 0x100, -3, 7), (100, 50));
        assert_eq!(get_in(&table, 0x100), (-3, 7));
        assert_eq!(get_in(&table, 0x200), (0, 0));
        forget_in(&mut table, 0x100);
        assert_eq!(get_in(&table, 0x100), (0, 0));
        assert_eq!(get_in(&table, 0x200), (0, 0));
        forget_in(&mut table, 0x200);
        assert!(table.is_empty());
    }
}
