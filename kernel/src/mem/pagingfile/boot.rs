//! The boot's paging file: its size from the volume's free space, and (on the target)
//! `boot_create`, which takes over (or makes) the file at boot and sets the commit limit from it.

use super::{FREE_SPACE_RESERVE_BYTES, PAGE_BYTES};

/// The paging file's size at boot, at most, in pages: 2048 (8 MiB). A boot that finds no file
/// makes it, and on this volume a cluster is one sector, so its length costs the device one
/// allocation per 512 bytes — the boot keeps the file to what it can afford to write and lets it
/// grow in [`super::EXTEND_PAGES`] chunks (which is also what raises the commit limit) when the
/// allocator runs out of room; the next boot cuts it back to this size, as Windows 2000 shrinks a
/// paging file back to its initial size.
pub const BOOT_MAX_PAGES: u64 = 2048;

/// The paging file's size in bytes from the volume's free space: whole pages of what the reserve
/// leaves, capped at the boot's [`BOOT_MAX_PAGES`] (and so at the bitmap's [`super::MAX_PAGES`]).
pub fn size_from_free_space(free_bytes: u64) -> u64 {
    let usable = free_bytes.saturating_sub(FREE_SPACE_RESERVE_BYTES);
    (usable / PAGE_BYTES as u64).min(BOOT_MAX_PAGES) * PAGE_BYTES as u64
}

/// The boot's sizing, from the volume's free space and the machine's physical memory: the paging
/// file's size in bytes, and the commit limit the boot then sets — physical memory plus the file.
pub fn boot_sizing(free_bytes: u64, ram_bytes: u64) -> (u64, u64) {
    let size = size_from_free_space(free_bytes);
    (size, ram_bytes.saturating_add(size))
}

#[cfg(target_arch = "x86")]
pub use target::boot_start;

#[cfg(target_arch = "x86")]
mod target {
    use super::super::open::open;
    use super::super::rules::Sizing;
    use super::super::store::PAGING_FILE;
    use super::super::MAX_PAGES;
    use super::size_from_free_space;

    /// The paging file's name in the boot volume's root directory.
    const PAGING_FILE_NAME: &[u8] = b"pagefile.sys";

    /// The `PagingFile` row's start: the paging file's machinery prepared, and, on a boot without
    /// smss, the boot's own paging file set up ([`boot_create`]). On an `smss` boot the system has
    /// no paging file until smss creates one (NtCreatePagingFile), as on Windows 2000.
    pub fn boot_start() {
        PAGING_FILE.init();
        if !crate::process::smss::selected() {
            boot_create();
        }
    }

    /// Set up `\pagefile.sys` on the boot volume — reusing the one an earlier boot (or the disk's
    /// build) left, made only when there is none — sized from the volume's free space (see
    /// [`super::size_from_free_space`]; the old file's clusters count as free, being the paging
    /// file's to keep), free to grow to the bitmap's [`MAX_PAGES`], and raise the system's commit
    /// limit, physical memory until then, by the file's size: MmCreatePagingFile's work
    /// (`super::super::open`), which smss asks for on Windows 2000. Boot context, after the
    /// volume's mount. A boot with no volume, or whose volume cannot hold the file, leaves the
    /// limit at physical memory.
    fn boot_create() {
        let _ = open(PAGING_FILE_NAME, |free| {
            Ok(Sizing {
                size: size_from_free_space(free),
                maximum_pages: MAX_PAGES,
            })
        });
    }
}

#[cfg(test)]
mod tests {
    use super::super::MAX_PAGES;
    use super::*;

    /// The boot sizes the file from the volume's free space — the reserve stays free, the rest
    /// goes in whole pages up to the boot's cap — and sets the commit limit to physical memory
    /// plus the file.
    #[test]
    fn the_boot_sizes_the_file_from_the_free_space_and_sets_the_limit() {
        let mib = 1024 * 1024;
        let (size, limit) = boot_sizing(44 * mib + 123, 32 * mib);
        assert_eq!(
            size,
            BOOT_MAX_PAGES * PAGE_BYTES as u64,
            "the boot's cap binds on a roomy volume"
        );
        assert_eq!(size % PAGE_BYTES as u64, 0);
        assert_eq!(limit, 32 * mib + size, "RAM plus the paging file");
        assert_eq!(limit - 32 * mib, size);

        // A volume with less free than the cap takes what it has past the reserve, in whole pages.
        let (size, limit) = boot_sizing(FREE_SPACE_RESERVE_BYTES + 10_000, 32 * mib);
        assert_eq!(size, 2 * PAGE_BYTES as u64);
        assert_eq!(limit, 32 * mib + 2 * PAGE_BYTES as u64);

        // A nearly full volume: nothing past the reserve, so no file, and the limit is RAM alone.
        let (size, limit) = boot_sizing(FREE_SPACE_RESERVE_BYTES, 32 * mib);
        assert_eq!((size, limit), (0, 32 * mib));
        let (size, limit) = boot_sizing(1024, 32 * mib);
        assert_eq!((size, limit), (0, 32 * mib));
    }

    /// A volume with more free space than the boot's cap: the file stops at the cap, which stays
    /// under the bitmap's.
    #[test]
    fn the_file_is_capped_at_the_boots_cap() {
        let mib = 1024 * 1024;
        assert!(BOOT_MAX_PAGES <= MAX_PAGES);
        let (size, limit) = boot_sizing(u64::MAX, 32 * mib);
        assert_eq!(size, BOOT_MAX_PAGES * PAGE_BYTES as u64);
        assert_eq!(limit, 32 * mib + BOOT_MAX_PAGES * PAGE_BYTES as u64);

        let (size, _) = boot_sizing(
            FREE_SPACE_RESERVE_BYTES + (MAX_PAGES + 5) * PAGE_BYTES as u64,
            0,
        );
        assert_eq!(
            size,
            BOOT_MAX_PAGES * PAGE_BYTES as u64,
            "the boot's cap binds before the bitmap's"
        );
    }
}
