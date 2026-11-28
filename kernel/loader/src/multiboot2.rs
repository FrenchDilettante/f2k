//! The loader's part of a Multiboot 2 hand-off (Limine's `protocol: multiboot2`, the UEFI boots'):
//! the information copied into the loader's own memory, and the kernel image's place chosen from
//! the memory map.
//!
//! Under Multiboot 2 the loader's header asks for one contiguous load (its address tag): the
//! loader, then the image's file right behind it, the carrier. Nothing of the image's own memory
//! is reserved there, so the firmware's reservations in the low 16 MiB (OVMF keeps
//! `[8 MiB, 9 MiB)` as ACPI NVS when S3 is on) only have to miss the carrier, a few MiB from
//! 1 MiB. The loader then picks where the image runs ([`place`]): its preferred place, physical
//! 4 MiB (`0x80400000`, Windows 2000's kernel base), when the memory map has all of it free, else
//! the lowest free run above that, else the lowest above the carrier's start, always inside the
//! kernel image window. The image moves there from its file ([`move_up`]) and is relocated, as
//! NTLDR relocates a boot driver it cannot load at its base.
//!
//! The boot loader's information structure may lie anywhere below 4 GiB; the kernel reads only the
//! low 16 MiB. The loader copies the tags the kernel reads into its own memory first
//! ([`copy_kept`]), before anything moves.

use core::ops::Range;

use rtl::pod::Pod;

/// The magic a Multiboot 2 loader leaves in EAX.
pub const MAGIC: u32 = 0x36D7_6289;

/// The information's tag types the kernel reads (`kernel/src/boot/handoff.rs`): the command line,
/// the boot loader's name, the modules, the basic memory sizes, the memory map, the framebuffer,
/// the EFI system tables (32- and 64-bit), the ACPI RSDP (old and new), the EFI image handles.
pub const KEPT: [u32; 12] = [1, 2, 3, 4, 6, 8, 11, 12, 14, 15, 19, 20];

/// The memory map's tag type, and its record type for usable RAM.
pub const TAG_MMAP: u32 = 6;
pub const MEMORY_AVAILABLE: u32 = 1;
/// The module tag's type.
pub const TAG_MODULE: u32 = 3;

/// The information's fixed header: `total_size`, `reserved`.
const HEADER: usize = 8;
/// The end tag: type 0, size 8.
const END_TAG: [u8; 8] = [0, 0, 0, 0, 8, 0, 0, 0];

/// The information's tags: each one's type and its bytes, header included (`type`, `size`, then
/// its payload), in order, up to the end tag. A tag whose size is below its header's, or which
/// runs past the information, ends the walk.
pub fn tags(info: &[u8]) -> impl Iterator<Item = (u32, &[u8])> {
    let total = u32::read_from(info, 0).map_or(0, |total| (total as usize).min(info.len()));
    let mut at = HEADER;
    core::iter::from_fn(move || {
        let kind = u32::read_from(info, at)?;
        let size = u32::read_from(info, at + 4)? as usize;
        if kind == 0 || size < 8 || at + size > total {
            return None;
        }
        let tag = &info[at..at + size];
        at += size.next_multiple_of(8);
        Some((kind, tag))
    })
}

/// Copy the tags of `info` the kernel reads ([`KEPT`]) into `into`, as an information structure of
/// their own (header, tags each 8-aligned, end tag): its length. None when they do not fit.
pub fn copy_kept(info: &[u8], into: &mut [u8]) -> Option<usize> {
    let mut at = HEADER;
    for (_, tag) in tags(info).filter(|(kind, _)| KEPT.contains(kind)) {
        let end = at + tag.len();
        into.get_mut(at..end)?.copy_from_slice(tag);
        into.get_mut(end..end.next_multiple_of(8))?.fill(0);
        at = end.next_multiple_of(8);
    }
    into.get_mut(at..at + END_TAG.len())?
        .copy_from_slice(&END_TAG);
    let total = at + END_TAG.len();
    into.get_mut(..4)?
        .copy_from_slice(&(total as u32).to_le_bytes());
    into.get_mut(4..HEADER)?.fill(0);
    Some(total)
}

/// The memory map's records: `(base, length, type)` each, from its tag's `entry_size`-long
/// entries. A tag cut short ends the records.
fn memory_records(info: &[u8]) -> impl Iterator<Item = (u64, u64, u32)> + '_ {
    tags(info)
        .filter(|&(kind, _)| kind == TAG_MMAP)
        .flat_map(|(_, tag)| {
            let size = u32::read_from(tag, 8).unwrap_or(0) as usize;
            let entries = if size >= 20 {
                tag.get(16..).unwrap_or(&[])
            } else {
                &[]
            };
            entries.chunks_exact(size.max(1)).filter_map(|entry| {
                Some((
                    u64::read_from(entry, 0)?,
                    u64::read_from(entry, 8)?,
                    u32::read_from(entry, 16)?,
                ))
            })
        })
}

/// The modules' physical ranges (each module tag's `mod_start`, `mod_end`).
fn modules(info: &[u8]) -> impl Iterator<Item = Range<u64>> + '_ {
    tags(info)
        .filter(|&(kind, _)| kind == TAG_MODULE)
        .filter_map(|(_, tag)| {
            Some(u32::read_from(tag, 8)?.into()..u32::read_from(tag, 12)?.into())
        })
}

/// Whether the memory map of `info` has all of `run` free: every byte in an available record, none
/// in another record (the reservation wins, as the kernel's frame database decides), and none in a
/// module.
pub fn is_free(info: &[u8], run: Range<u64>) -> bool {
    let overlaps = |base: u64, end: u64| base < run.end && run.start < end;
    if memory_records(info).any(|(base, len, kind)| {
        kind != MEMORY_AVAILABLE && overlaps(base, base.saturating_add(len))
    }) || modules(info).any(|module| overlaps(module.start, module.end))
    {
        return false;
    }
    // Covered: walk from the run's start through the available records that hold each next byte.
    let mut at = run.start;
    while at < run.end {
        let Some(next) = memory_records(info)
            .filter(|&(base, len, kind)| {
                kind == MEMORY_AVAILABLE && base <= at && at < base.saturating_add(len)
            })
            .map(|(base, len, _)| base.saturating_add(len))
            .max()
        else {
            return false;
        };
        at = next;
    }
    true
}

/// Where the image of `size` bytes runs, physical: `preferred` when the memory map has all of it
/// free ([`is_free`]); else the lowest free place above `preferred`, else the lowest from `floor`
/// on, each a multiple of `granularity` and the image ending by `ceiling`. None when no place is.
pub fn place(
    info: &[u8],
    size: u32,
    floor: u32,
    preferred: u32,
    ceiling: u32,
    granularity: u32,
) -> Option<u32> {
    let fits = |base: u32| {
        let end = u64::from(base) + u64::from(size);
        base >= floor && end <= u64::from(ceiling) && is_free(info, u64::from(base)..end)
    };
    let above = (preferred..ceiling).step_by(granularity as usize);
    let below = (floor.next_multiple_of(granularity)..preferred).step_by(granularity as usize);
    above.chain(below).find(|&base| fits(base))
}

/// Move `len` bytes of `memory` at `from` up to `to` (`to >= from`): from the end down, in pieces
/// no longer than the distance, so no piece overlaps where it lands and each is a forward copy.
pub fn move_up(memory: &mut [u8], from: usize, to: usize, len: usize) {
    let step = to - from;
    if step == 0 {
        return;
    }
    let mut end = len;
    while end > 0 {
        let start = end.saturating_sub(step);
        memory.copy_within(from + start..from + end, to + start);
        end = start;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A tag of `kind` with `payload`, its size the header's 8 bytes plus the payload's.
    fn tag(kind: u32, payload: &[u8]) -> Vec<u8> {
        let mut tag = kind.to_le_bytes().to_vec();
        tag.extend((8 + payload.len() as u32).to_le_bytes());
        tag.extend(payload);
        tag
    }

    /// An information structure of `tags`, each padded to 8 bytes, the end tag after them.
    fn info(tags: &[Vec<u8>]) -> Vec<u8> {
        let mut info = vec![0; 8];
        for tag in tags {
            info.extend(tag);
            info.resize(info.len().next_multiple_of(8), 0);
        }
        info.extend(END_TAG);
        let total = info.len() as u32;
        info[..4].copy_from_slice(&total.to_le_bytes());
        info
    }

    /// A memory map tag of `(base, length, type)` records, 24-byte entries.
    fn mmap(records: &[(u64, u64, u32)]) -> Vec<u8> {
        let mut payload = 24u32.to_le_bytes().to_vec();
        payload.extend(0u32.to_le_bytes());
        for &(base, len, kind) in records {
            payload.extend(base.to_le_bytes());
            payload.extend(len.to_le_bytes());
            payload.extend(kind.to_le_bytes());
            payload.extend(0u32.to_le_bytes());
        }
        tag(TAG_MMAP, &payload)
    }

    fn module(start: u32, end: u32) -> Vec<u8> {
        tag(
            TAG_MODULE,
            &[&start.to_le_bytes()[..], &end.to_le_bytes(), b"f2k-disk\0"].concat(),
        )
    }

    const MIB: u32 = 0x10_0000;

    /// OVMF's low memory with S3 on: `[8 MiB, 9 MiB)` is ACPI NVS.
    fn ovmf() -> Vec<(u64, u64, u32)> {
        vec![
            (0, 0xA_0000, 1),
            (0x10_0000, 0x70_0000, 1),
            (0x80_0000, 0x10_0000, 4),
            (0x90_0000, 0xF70_0000, 1),
        ]
    }

    /// The copy keeps the kernel's tags, in order, and drops the rest; the walk stops at the end
    /// tag, a short tag or one running past the structure.
    #[test]
    fn the_copy_keeps_the_kernels_tags() {
        let source = info(&[
            tag(1, b"hello\0"),
            tag(17, &[7; 40]),
            tag(14, &[1; 20]),
            tag(13, &[2; 9]),
        ]);
        let mut into = [0xAA; 256];
        let len = copy_kept(&source, &mut into).unwrap();
        let copied: Vec<_> = tags(&into[..len])
            .map(|(kind, tag)| (kind, tag.to_vec()))
            .collect();
        assert_eq!(copied, [(1, tag(1, b"hello\0")), (14, tag(14, &[1; 20]))]);
        assert_eq!(u32::read_from(&into, 0), Some(len as u32));
        // Too small a buffer: none.
        assert_eq!(copy_kept(&source, &mut [0; 24]), None);
        // A tag claiming more than the structure holds ends the walk.
        let mut cut = info(&[tag(1, b"a\0"), tag(14, &[1; 20])]);
        cut[28..32].copy_from_slice(&400u32.to_le_bytes());
        assert_eq!(tags(&cut).count(), 1);
        let mut short = info(&[tag(1, b"a\0")]);
        short[12..16].copy_from_slice(&4u32.to_le_bytes());
        assert_eq!(tags(&short).count(), 0);
        assert_eq!(tags(&[1, 2, 3]).count(), 0);
    }

    /// The preferred place when it is free; above it, else below, when it is not; never across a
    /// reservation or a module, never past the ceiling.
    #[test]
    fn the_image_goes_where_the_map_has_room() {
        let size = 0x65_C000;
        let bios = info(&[mmap(&[(0, 0x9_FC00, 1), (0x10_0000, 0xFF0_0000, 1)])]);
        assert_eq!(
            place(&bios, size, 0x11_0000, 4 * MIB, 16 * MIB, 0x1_0000),
            Some(4 * MIB)
        );
        let s3 = info(&[mmap(&ovmf())]);
        assert_eq!(
            place(&s3, size, 0x11_0000, 4 * MIB, 16 * MIB, 0x1_0000),
            Some(9 * MIB)
        );
        // A module over 9 MiB on: the lowest place above the carrier.
        let module_high = info(&[mmap(&ovmf()), module(9 * MIB, 73 * MIB)]);
        assert_eq!(
            place(&module_high, size, 0x11_0000, 4 * MIB, 16 * MIB, 0x1_0000),
            Some(0x11_0000)
        );
        // No room at all.
        assert_eq!(
            place(
                &module_high,
                0x70_0000,
                0x11_0000,
                4 * MIB,
                16 * MIB,
                0x1_0000
            ),
            None
        );
        assert_eq!(
            place(&info(&[]), size, 0x11_0000, 4 * MIB, 16 * MIB, 0x1_0000),
            None
        );
    }

    /// Free means covered by available records, which may be split, with no reservation over them.
    #[test]
    fn free_memory_is_covered_and_unreserved() {
        let split = info(&[mmap(&[
            (0x10_0000, 0x10_0000, 1),
            (0x20_0000, 0x10_0000, 1),
        ])]);
        assert!(is_free(&split, 0x18_0000..0x28_0000));
        assert!(!is_free(&split, 0x18_0000..0x38_0000));
        let reserved = info(&[mmap(&[(0x10_0000, 0x30_0000, 1), (0x20_0000, 0x1000, 2)])]);
        assert!(!is_free(&reserved, 0x10_0000..0x40_0000));
        assert!(is_free(&reserved, 0x20_1000..0x40_0000));
    }

    /// The move lands every byte where it belongs, overlapping or not.
    #[test]
    fn the_move_up_keeps_every_byte() {
        for (from, to, len) in [(0, 3, 10), (2, 2, 5), (1, 20, 7), (0, 1, 9)] {
            let mut memory: Vec<u8> = (0..40).collect();
            let expected: Vec<u8> = memory[from..from + len].to_vec();
            move_up(&mut memory, from, to, len);
            assert_eq!(memory[to..to + len], expected, "{from} -> {to}, {len}");
        }
    }
}
