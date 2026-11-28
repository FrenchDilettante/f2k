//! Memory a structure is written into in place, field by field: the window manager's registries are
//! larger than a stack, so they are built at their final address ([`crate::sync::ShortLock`]'s
//! `in_place`, or a test's box) rather than by value.
//!
//! A [`Place`] is made once, unsafely, from the address its builder is handed (or safely, from a
//! `MaybeUninit` the caller owns); [`field!`] narrows it to one field, and [`Place::write`] and
//! [`Place::fill`] write without an `unsafe` block of their own. So each registry's `write_empty`
//! is safe code, and one block at the edge vouches for the address.

use core::marker::PhantomData;
use core::mem::MaybeUninit;

/// Memory for a `T`, its contents not yet written (or to be overwritten, not dropped), lent for
/// `'a`.
pub struct Place<'a, T>(*mut T, PhantomData<&'a mut MaybeUninit<T>>);

impl<'a, T> Place<'a, T> {
    /// The place at `at`.
    ///
    /// # Safety
    ///
    /// `at` is valid for writes of a `T` and aligned, and nothing else reads or writes it during
    /// `'a`; its previous contents are overwritten, not dropped.
    pub unsafe fn new(at: *mut T) -> Self {
        Place(at, PhantomData)
    }

    /// Its address.
    pub fn as_ptr(&self) -> *mut T {
        self.0
    }

    /// Write `value` there.
    pub fn write(self, value: T) {
        // SAFETY: valid for writes and aligned, and ours for `'a` (`new`'s contract).
        unsafe { self.0.write(value) }
    }

    /// The place of the field `field` of this one's `T`, lent from it ([`field!`]'s).
    ///
    /// # Safety
    ///
    /// `field` is the address of a field of the `T` at [`Place::as_ptr`].
    pub unsafe fn field<F>(&mut self, field: *mut F) -> Place<'_, F> {
        Place(field, PhantomData)
    }

    /// Write all-zero bytes there.
    ///
    /// # Safety
    ///
    /// All-zero bytes are a valid `T`.
    pub unsafe fn zero(self) {
        // SAFETY: valid for writes and aligned, and ours (`new`'s contract).
        unsafe { self.0.write_bytes(0, 1) }
    }
}

impl<T, const N: usize> Place<'_, [T; N]> {
    /// Write what `make` makes to each element, one at a time (by value the array would cross the
    /// stack).
    pub fn fill(self, make: impl Fn() -> T) {
        let first = self.0.cast::<T>();
        for index in 0..N {
            let at = first.wrapping_add(index);
            // SAFETY: element `index` of the array, valid for writes, aligned, and ours.
            unsafe { at.write(make()) };
        }
    }
}

impl<'a, T> From<&'a mut MaybeUninit<T>> for Place<'a, T> {
    fn from(memory: &'a mut MaybeUninit<T>) -> Self {
        Place(memory.as_mut_ptr(), PhantomData)
    }
}

/// The [`Place`] of field `$name` of the place `$place` (a local), lent from it. The structures
/// written in place implement no `Deref`, so `$name` is always their own field, never reached
/// through a reference read from the unwritten memory.
macro_rules! field {
    ($place:ident . $name:ident) => {{
        let at = $place.as_ptr();
        // SAFETY: a place's address is valid for its whole `T`, so its own field's is inside it;
        // no reference is formed and nothing is read.
        let field = unsafe { &raw mut (*at).$name };
        // SAFETY: `field` is a field of the place's `T`, just projected.
        unsafe { $place.field(field) }
    }};
}
pub(crate) use field;

#[cfg(test)]
mod tests {
    use super::*;

    struct Pair {
        word: u32,
        cells: [u16; 3],
    }

    /// Fields written through their places make the whole value.
    #[test]
    fn fields_written_in_place_make_the_value() {
        let mut memory = MaybeUninit::<Pair>::uninit();
        let mut at = Place::from(&mut memory);
        field!(at.word).write(7);
        field!(at.cells).fill(|| 9);
        // SAFETY: every field is written.
        let pair = unsafe { memory.assume_init() };
        assert_eq!((pair.word, pair.cells), (7, [9; 3]));
    }
}
