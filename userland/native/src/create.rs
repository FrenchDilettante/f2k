//! What a process the runtime creates starts with, decided here and host-tested: the standard
//! handles its process parameters block carries. The blocks themselves are read and written on
//! the target (src/sys.rs's `create_process`).

/// The offsets of a process parameters block's StandardInput, StandardOutput and StandardError
/// fields (NT 5.0, x86: the block's pointers 32-bit, so each field sits at its u32 offset).
pub const STANDARD_HANDLES: [usize; 3] = [0x18, 0x1C, 0x20];

/// The bytes of a block the standard handles reach: the last field's end.
pub const STANDARD_HANDLES_END: usize = 0x24;

/// The standard handles a created process's block carries, copied from its creator's block
/// `creator` into the new block `child` (both at least [`STANDARD_HANDLES_END`] bytes): the
/// creator's own three, at their values — as kernel32's CreateProcess fills a console child's
/// block from its creator's own, and as the console server holds them for every child (the
/// kernel copies the creator's inheritable console handles into the child's table when
/// NtCreateProcess makes it). A creator with no standard handles of its own passes none on:
/// nothing is invented.
pub fn share_standard_handles(creator: &[u8], child: &mut [u8]) {
    for offset in STANDARD_HANDLES {
        let handle = u32::from_le_bytes(creator[offset..offset + 4].try_into().unwrap());
        child[offset..offset + 4].copy_from_slice(&handle.to_le_bytes());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The offsets are the block's own layout: the shared parameters type's three fields (NT
    /// 5.0, x86, its pointers 32-bit).
    #[test]
    fn the_offsets_are_the_blocks_layout() {
        use rtl::params::ProcessParameters;
        assert_eq!(
            STANDARD_HANDLES,
            [
                core::mem::offset_of!(ProcessParameters<u32>, standard_input),
                core::mem::offset_of!(ProcessParameters<u32>, standard_output),
                core::mem::offset_of!(ProcessParameters<u32>, standard_error),
            ]
        );
        assert_eq!(
            STANDARD_HANDLES_END,
            core::mem::offset_of!(ProcessParameters<u32>, standard_error) + 4
        );
    }

    /// The child's block takes the creator's three standard handles, at their values, and
    /// nothing else in it changes; a creator with none passes none on.
    #[test]
    fn the_child_takes_the_creators_standard_handles() {
        const BLOCK: usize = 0x290;
        let mut creator = vec![0xAAu8; BLOCK];
        for (offset, handle) in STANDARD_HANDLES.into_iter().zip([3u32, 7, 0xB]) {
            creator[offset..offset + 4].copy_from_slice(&handle.to_le_bytes());
        }
        let mut child = vec![0x55u8; BLOCK];
        let before = child.clone();
        share_standard_handles(&creator, &mut child);
        for (offset, handle) in STANDARD_HANDLES.into_iter().zip([3u32, 7, 0xB]) {
            assert_eq!(&child[offset..offset + 4], &handle.to_le_bytes());
        }
        for (at, (&was, &now)) in before.iter().zip(&child).enumerate() {
            if !STANDARD_HANDLES
                .iter()
                .any(|offset| at >= *offset && at < offset + 4)
            {
                assert_eq!(was, now, "byte {at} outside the standard handles");
            }
        }
        // A creator whose own are zero passes zero on.
        let creator = vec![0u8; BLOCK];
        let mut child = vec![0x55u8; BLOCK];
        share_standard_handles(&creator, &mut child);
        for offset in STANDARD_HANDLES {
            assert_eq!(&child[offset..offset + 4], &[0; 4]);
        }
    }
}
