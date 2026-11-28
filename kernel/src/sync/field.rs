//! A field's address inside a record reached only by address (a record written in place, a table
//! the processor reads): [`field_ptr!`] forms it from the record's address and the field's offset,
//! with the field's own type, reading and borrowing nothing, so it needs no `unsafe`; only the
//! access through it does.

/// The field at `offset` in the record at `at`, typed by `_field` (a projection the macro writes,
/// never called: it only names the field's type).
#[inline]
pub(crate) fn project<R, F>(at: *mut R, offset: usize, _field: fn(&R) -> &F) -> *mut F {
    at.wrapping_byte_add(offset).cast()
}

/// `field_ptr!(at, Record, field)`: the address of `field` in the `Record` at `at` (a
/// `*mut Record`), as a `*mut` of the field's type. Forming it reads nothing; the address is
/// valid for what `at` is valid for.
macro_rules! field_ptr {
    ($at:expr, $record:ty, $field:ident) => {
        $crate::sync::field::project(
            $at,
            core::mem::offset_of!($record, $field),
            |record: &$record| &record.$field,
        )
    };
}
pub(crate) use field_ptr;

#[cfg(test)]
mod tests {
    /// A record with fields of two types, so a wrong offset or type would show.
    #[repr(C)]
    struct Record {
        small: u8,
        large: u64,
    }

    /// The macro names each field's own address, as a reference to it would.
    #[test]
    fn the_projection_lands_on_the_field() {
        let mut record = Record { small: 1, large: 2 };
        let at = core::ptr::from_mut(&mut record);
        let large: *mut u64 = field_ptr!(at, Record, large);
        let small: *mut u8 = field_ptr!(at, Record, small);
        assert_eq!(large.cast_const(), core::ptr::addr_of!(record.large));
        assert_eq!(small.cast_const(), core::ptr::addr_of!(record.small));
    }
}
