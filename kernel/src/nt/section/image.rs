//! An image section (SEC_IMAGE) is of a PE file, parsed by the loader's own parse (`exec::pe`): it
//! is the image as mapped, its size the image's. A file the parse refuses is refused as Windows
//! 2000 tells such files apart (see [`image_layout`]): no MZ signature, a DOS, Windows 3.x, OS/2 or
//! LE program, or a PE file that is broken or foreign (STATUS_INVALID_IMAGE_FORMAT). As on Windows
//! 2000, the image itself is the file's one image segment ([`ob::Segment`], NT's image control
//! area), reached from the file's record: the first image section of a file makes it (and parses
//! the image then), every later one shares it, so every process's view of a DLL maps the same
//! frames. The segment holds the file object, so the file stays open — and cannot be truncated or
//! deleted — while any image section or view of it lives; a view holds the segment, not the
//! section, so the section's handle can be closed as soon as the view is mapped. Its last reference
//! leaves it cached, as Windows 2000 keeps an image's control area: its frames parked on Standby
//! ([`park_segment`]), where the allocator may take them, so the next run of the image takes back
//! the pages still its own without reading the file. The segment's first page is the image's
//! header page, built from the file's first page when the segment is made: every view and query
//! parses the headers from it. A cached image is purged when its file is about to be cut,
//! overwritten, deleted or replaced ([`purge_cached_image`], NT's MmFlushImageSection) or written
//! ([`forget_image`]), when its record is needed for another image, and at shutdown; it outlives
//! quiescence, so a boot's later processes map it again without a read ([`settle_image_cache`]).
//! While the image is in use, an open of its file for writing or to delete on close is refused
//! ([`flush_image_for_write`]: STATUS_SHARING_VIOLATION, as FastFat's create answers), so only a
//! handle opened for writing before the image was mapped can still write the file under it: that
//! write detaches the segment. A view is the whole image at its preferred base — an image is
//! never relocated, so a base another region holds is STATUS_CONFLICTING_ADDRESSES — a MEM_IMAGE
//! reservation whose pages carry their sections' protections, as the loader maps a program's (a
//! writable section's pages copy-on-write: the segment's frames stay the file's). The segment's
//! frames are made page by page as a view first needs them, each read from the file through the
//! image's section table. Nothing is snapped: the imports are the mapper's (ntdll's loader).
//!
//! Here: the image's rules (its layout from the headers, the files that are no image, its view),
//! NtCreateSection of an image, the image's view ([`map_image`], a process's image too), and the
//! cache of image segments.

use super::*;

/// The bytes an image section reads first: the file's first page, which holds its headers.
pub const IMAGE_HEADERS: usize = 0x1000;

/// An image's layout, from its first bytes `headers` (up to [`IMAGE_HEADERS`]) in a file of
/// `file_size` bytes: its preferred base and its size as mapped. A file the loader's parse refuses
/// is `not_an_image`'s status.
pub fn image_layout(headers: &[u8], file_size: u32) -> Result<(u32, u32), NtStatus> {
    let image = crate::exec::pe::Image::parse_headers(headers, file_size as usize)
        .map_err(|_| not_an_image(headers))?;
    if image.size_of_image() as u64 > crate::mem::vm::SECTION_MAX {
        return Err(STATUS_SECTION_TOO_BIG);
    }
    Ok((image.image_base(), image.size_of_image()))
}

/// The new header signatures an MZ file's e_lfanew may lead to: a PE image's, a 16-bit NE
/// program's and an LE one's; the NE header's target operating system (Windows', 2: the NE
/// format's documented values are 0 unknown, 1 OS/2, 2 Windows, 3 European MS-DOS 4.x, 4 Windows
/// 386); and the PE32 optional header's magic, its first word (the PE/COFF specification's 0x10B).
const PE_SIGNATURE: &[u8] = b"PE\0\0";
const NE_SIGNATURE: &[u8] = b"NE";
const LE_SIGNATURE: &[u8] = b"LE";
const NE_TARGET_OS: usize = 0x36;
const NE_WINDOWS: u8 = 2;
const PE32_MAGIC: [u8; 2] = 0x10Bu16.to_le_bytes();

/// Why the file whose first bytes are `headers` is no image the parse accepts, with the statuses
/// Windows 2000's section creation tells such files apart by (ntstatus.h): no MZ signature
/// (STATUS_INVALID_IMAGE_NOT_MZ); an MZ file whose new header is a 16-bit NE one, a Windows
/// program's (target 2: STATUS_INVALID_IMAGE_WIN_16) or any other target's, OS/2's and the
/// unknown one included (STATUS_INVALID_IMAGE_NE_FORMAT), or an LE one
/// (STATUS_INVALID_IMAGE_LE_FORMAT); an MZ file without a new header, a DOS program
/// (STATUS_INVALID_IMAGE_PROTECT), and so is one whose PE signature leads to no PE32 optional
/// header (no NT header at all: the spawn fixture's capture has GetBinaryType call a PE signature
/// followed by zeros a DOS program); and STATUS_INVALID_IMAGE_FORMAT for the rest — a PE32 file
/// the parse refuses (broken, truncated or foreign) or a DOS header cut short.
fn not_an_image(headers: &[u8]) -> NtStatus {
    if headers.get(..2) != Some(b"MZ".as_slice()) {
        return STATUS_INVALID_IMAGE_NOT_MZ;
    }
    let Some(new_header) = headers.get(E_LFANEW..E_LFANEW + 4) else {
        return STATUS_INVALID_IMAGE_FORMAT;
    };
    let at = u32::from_le_bytes([new_header[0], new_header[1], new_header[2], new_header[3]]);
    let signature = |wanted: &[u8]| {
        (at as usize)
            .checked_add(wanted.len())
            .and_then(|end| headers.get(at as usize..end))
            == Some(wanted)
    };
    let field = |offset: usize, length: usize| {
        (at as usize)
            .checked_add(offset)
            .and_then(|start| headers.get(start..start.checked_add(length)?))
    };
    if signature(PE_SIGNATURE) {
        if field(OPTIONAL_HEADER, 2) == Some(PE32_MAGIC.as_slice()) {
            STATUS_INVALID_IMAGE_FORMAT
        } else {
            STATUS_INVALID_IMAGE_PROTECT
        }
    } else if signature(NE_SIGNATURE) {
        if field(NE_TARGET_OS, 1) == Some([NE_WINDOWS].as_slice()) {
            STATUS_INVALID_IMAGE_WIN_16
        } else {
            STATUS_INVALID_IMAGE_NE_FORMAT
        }
    } else if signature(LE_SIGNATURE) {
        STATUS_INVALID_IMAGE_LE_FORMAT
    } else {
        STATUS_INVALID_IMAGE_PROTECT
    }
}

/// An image section's view rules: the whole image (no offset, no size short of it) at its
/// preferred base (zero: there), through a handle that may map it for reading or executing.
pub fn image_view(
    access: u32,
    base: u32,
    offset: u64,
    bytes: u32,
    image_base: u32,
    size: u32,
) -> Result<(), NtStatus> {
    if section_access(access) & (SECTION_MAP_READ | SECTION_MAP_EXECUTE) == 0 {
        return Err(STATUS_ACCESS_DENIED);
    }
    if offset != 0 || bytes != 0 && bytes < size {
        return Err(STATUS_INVALID_VIEW_SIZE);
    }
    if base != 0 && base != image_base {
        return Err(STATUS_CONFLICTING_ADDRESSES);
    }
    Ok(())
}

/// Where an MZ file's new header lies: e_lfanew, in the DOS header; and where a PE image's
/// optional header starts in its NT headers (after the signature and the file header).
const E_LFANEW: usize = core::mem::offset_of!(rtl::image::ImageDosHeader, e_lfanew);
const OPTIONAL_HEADER: usize = core::mem::offset_of!(rtl::image::ImageNtHeaders32, optional_header);

/// Whether a section handle granted `access` may make a process's image (NtCreateProcess's
/// SectionHandle must grant SECTION_MAP_EXECUTE, its generic rights mapped):
/// STATUS_ACCESS_DENIED otherwise.
pub fn process_image_access(access: u32) -> Result<(), NtStatus> {
    if section_access(access) & SECTION_MAP_EXECUTE == 0 {
        return Err(STATUS_ACCESS_DENIED);
    }
    Ok(())
}

#[cfg(target_arch = "x86")]
pub use target::*;

#[cfg(target_arch = "x86")]
mod target {
    use super::*;
    use crate::mem::vm::{CurrentPages, Kind, PAGE};
    use crate::nt::call::{NtResult, UserAddr, UserPtr};
    use crate::ob::sdcache::PoolBuf;
    use crate::ob::{self, ObjectId};

    /// An image segment's last reference went ([`ob::Followup::Park`]): while it is still cached
    /// (not referenced again meanwhile, nor purged), its frames go to Standby, linked to their
    /// slots, so the allocator may take them and the file's next image section takes back the
    /// ones still its own (see [`ob::Segment`]).
    pub fn park_segment(segment: ob::SegmentId) {
        ob::locked(|directory| {
            if !directory.segment_cached(segment) {
                return;
            }
            let record = directory.segment(segment).expect("a cached segment lives");
            if !record.parked {
                let pages = record.pages();
                record.frames.park(&mut CurrentPages, pages);
                record.parked = true;
            }
        });
    }

    /// At quiescence, before the leak sweep: the cached image segments stay for the next process,
    /// as Windows 2000 keeps its image control areas while no process runs the image — the sweep
    /// counts them, their file objects and their files' records as the cache's, not as leaks
    /// (see [`ob::Directory::sweep_next`]) — as long as nothing else holds a cached image's file.
    /// Anything that does is a leak: the cache is purged whole, for the sweep to find it.
    pub fn settle_image_cache() {
        let settled = ob::locked(|directory| {
            directory.image_cache_settled(|object| {
                let record = mapped_record(object);
                crate::fs::file::with_records(|records| records.held_by_one_object(record))
            })
        });
        if !settled {
            purge_image_cache();
        }
    }

    /// Purge every cached image segment (at shutdown, as the volume closes: they hold their files
    /// open; or at quiescence, when a leak holds one's file).
    pub fn purge_image_cache() {
        while let Some(followup) = ob::locked(ob::Directory::purge_next_cached) {
            ob::finish(followup);
        }
    }

    /// NtCreateSection of an image (SEC_IMAGE): a section of the file's image segment — the one
    /// the file's record names, while it lives, or a new one, the image's layout read and parsed
    /// now (see [`image_layout`]). A new segment holds the file object the handle names, and the
    /// file counts it as mapped; the segment's last reference gives both back.
    pub(in crate::nt::section) fn create_image_section(
        passive: &mut crate::level::At<crate::level::Passive>,
        slot: UserPtr<u32>,
        access: u32,
        attributes: UserAddr,
        file_object: ObjectId,
        file: &crate::fs::fat32::lookup::File,
    ) -> NtResult {
        let record = mapped_record(
            ob::lock(passive)
                .file(file_object)
                .expect("the handle's file object lives"),
        );
        let segment_of = |directory: &mut ob::Directory| {
            let id = crate::fs::file::with_records(|records| records.get(record).image)?;
            directory
                .segment(id)
                .map(|segment| (id, segment.image_base, segment.size))
        };
        // A file's first image section reads and parses its headers, off the disk with the
        // directory released, and builds the image's header page from them; later ones take the
        // layout the segment holds.
        let found = segment_of(&mut ob::lock(passive));
        let (layout, header_page) = match found {
            Some((_, image_base, size)) => ((image_base, size), None),
            None => {
                let (layout, page) =
                    crate::process::threads::critical_region(|| read_image_start(file))?;
                (layout, Some(page))
            }
        };
        let (image_base, size) = layout;
        create_segment_section(
            passive,
            slot,
            access,
            attributes,
            record,
            SegmentKind::Image,
            ob::Segment::new(file_object, image_base, size),
            |directory, id| {
                // The header page is the segment's page 0 from the start, as Windows 2000's image
                // control area's first prototype PTE is the page its creation read: every view and
                // query takes the headers from it. Without a frame for it now, the first view
                // builds it.
                if let Some(page) = &header_page {
                    let _ =
                        segment_frames(directory, id).image_frame(&mut CurrentPages, 0, |frame| {
                            crate::mem::paging::write_frame(frame, 0, page);
                        });
                }
            },
            |segment, id| ob::SectionObject {
                paging_file: false,
                size: segment.size,
                image_base: segment.image_base,
                segment: Some(id),
                ..ob::SectionObject::none()
            },
        )
    }

    /// A page's buffer from the pool, for the image paths: kept off the kernel stack, which these
    /// paths share with the services a user callback nests (a callback is sure of only 12 KiB
    /// below its issuer), where a page-sized array or two is a large part of it.
    fn page_buffer() -> Result<PoolBuf, NtStatus> {
        PoolBuf::take(PAGE as usize).ok_or(STATUS_INSUFFICIENT_RESOURCES)
    }

    /// An image file's layout (see [`image_layout`]) and its header page as mapped (the image's
    /// page 0: its headers, and whatever part of a section the page holds), from its first page as
    /// the volume holds it. Only a section's bytes past that first page are read again.
    fn read_image_start(
        file: &crate::fs::fat32::lookup::File,
    ) -> Result<((u32, u32), PoolBuf), NtStatus> {
        let mut headers = page_buffer()?;
        let length = IMAGE_HEADERS.min(file.size as usize);
        let headers = &mut headers.as_mut_slice()[..length];
        if crate::fs::io::read_file_at(file, 0, headers).is_none() {
            return Err(STATUS_IO_DEVICE_ERROR);
        }
        let layout = image_layout(headers, file.size)?;
        let image = crate::exec::pe::Image::parse_headers(headers, file.size as usize)
            .map_err(|_| STATUS_INVALID_IMAGE_FORMAT)?;
        let mut page = page_buffer()?;
        let built = image.map_page(0, page.as_mut_slice(), |offset, out| {
            let end = offset as usize + out.len();
            match headers.get(offset as usize..end) {
                Some(read) => {
                    out.copy_from_slice(read);
                    true
                }
                None => crate::fs::io::read_file_at(file, offset, out).is_some(),
            }
        });
        if !built {
            return Err(STATUS_IO_DEVICE_ERROR);
        }
        Ok((layout, page))
    }

    /// The headers of the image segment `segment` (which the caller holds), of the file `file`:
    /// the segment's page 0 when it holds it — the header page, as an image's mapping and its
    /// query read the headers through its control area on Windows 2000 — else the file's first
    /// page read again. The page, and how many of its bytes are the headers' to parse (the file's
    /// first page, or the whole of a shorter file).
    pub(in crate::nt::section) fn segment_headers(
        segment: ob::SegmentId,
        file: &crate::fs::fat32::lookup::File,
    ) -> Result<(PoolBuf, usize), NtStatus> {
        let mut page = page_buffer()?;
        let length = (file.size as usize).min(IMAGE_HEADERS);
        let held = ob::locked(|directory| {
            let frame = segment_frames(directory, segment).made(&CurrentPages, 0)?;
            crate::mem::paging::read_frame(frame, 0, page.as_mut_slice());
            Some(())
        });
        if held.is_none()
            && crate::fs::io::read_file_at(file, 0, &mut page.as_mut_slice()[..length]).is_none()
        {
            return Err(STATUS_IO_DEVICE_ERROR);
        }
        Ok((page, length))
    }

    /// The frames of the image segment `segment` names, which the caller holds.
    fn segment_frames(
        directory: &mut ob::Directory,
        segment: ob::SegmentId,
    ) -> &mut crate::mem::vm::SectionFrames {
        &mut directory
            .segment(segment)
            .expect("the caller holds the segment")
            .frames
    }

    /// The image segment of the image section `handle` names, for a process's image
    /// (NtCreateProcess): the section referenced, and its segment. The handle's refusals (see
    /// [`section_of`]), one not granted SECTION_MAP_EXECUTE (see [`process_image_access`]), and a
    /// data section STATUS_SECTION_NOT_IMAGE.
    pub fn image_segment_of(handle: u32) -> Result<(ob::ObRef, ob::SegmentId), NtStatus> {
        let (object, access) = section_of(handle)?;
        process_image_access(access)?;
        let segment = object.section().segment.ok_or(STATUS_SECTION_NOT_IMAGE)?;
        Ok((object, segment))
    }

    /// Map the image segment `segment` names as a view: the whole image at its preferred base
    /// (STATUS_CONFLICTING_ADDRESSES when another region holds any of it), a MEM_IMAGE reservation
    /// whose pages carry their sections' protections, every page the segment's frame. A page not
    /// made yet is built from the file, through the image's section table (its headers parsed
    /// from the segment's header page: see [`segment_headers`]). The view holds the segment, not
    /// the section. Returns what a process made from the image records of it (see [`ImageView`]).
    /// The view is made in `process`'s live address space, locked a step at a time as
    /// [`map_view`]'s is.
    pub fn map_image(
        process: &crate::process::Process,
        table: &mut CurrentPages,
        segment: ob::SegmentId,
    ) -> Result<ImageView, NtStatus> {
        use crate::exec::loader::page_protect;
        use crate::mem::vm::PAGE_EXECUTE_WRITECOPY;
        // The file as its record holds it now (the segment keeps it open).
        let record = ob::locked(|directory| {
            let file_object = directory
                .segment(segment)
                .expect("the caller holds the segment")
                .file_object;
            mapped_record(directory.file(file_object).expect("held"))
        });
        let file = crate::fs::io::file_at(record);
        // The image is a view of its header page, kept as read while `buffer` builds the pages.
        let (header_page, headers) = segment_headers(segment, &file)?;
        let mut buffer = page_buffer()?;
        let image =
            crate::exec::pe::Image::parse_headers(&header_page[..headers], file.size as usize)
                .map_err(|_| STATUS_INVALID_IMAGE_FORMAT)?;
        // The preferred base, else anywhere the address space has room (Windows 2000's view of an
        // image whose base another region holds, STATUS_IMAGE_NOT_AT_BASE: the files fixture's
        // imagesec block maps the running program's own image so). The pages are the segment's
        // as they are: relocating the view is its mapper's work.
        let reserve = |at: Option<u32>| {
            process.with_space(|space| {
                space.reserve(
                    at,
                    image.size_of_image(),
                    PAGE_EXECUTE_WRITECOPY,
                    Kind::Image,
                )
            })
        };
        let base = reserve(Some(image.image_base()))
            .or_else(|error| match error {
                crate::mem::vm::VmError::InvalidAddress
                | crate::mem::vm::VmError::InvalidParameter => reserve(None),
                error => Err(error),
            })
            .map_err(|error| match error {
                crate::mem::vm::VmError::InvalidAddress
                | crate::mem::vm::VmError::InvalidParameter => STATUS_CONFLICTING_ADDRESSES,
                crate::mem::vm::VmError::NoMemory => STATUS_NO_MEMORY,
            })?;
        for page in 0..image.size_of_image().div_ceil(PAGE) {
            let rva = page * PAGE;
            // The segment's frames inside the directory's hold, the file read with it released
            // (see `map_view`).
            let made = ob::locked(|directory| segment_frames(directory, segment).made(table, page));
            // A page not yet made is built first: a read that fails maps nothing.
            if made.is_none()
                && !image.map_page(rva, buffer.as_mut_slice(), |offset, out| {
                    crate::fs::io::read_file_at(&file, offset, out).is_some()
                })
            {
                let _ = process.with_space(|space| space.release(table, base));
                return Err(STATUS_IO_DEVICE_ERROR);
            }
            let frame = match made {
                Some(frame) => Ok(frame),
                None => ob::locked(|directory| {
                    segment_frames(directory, segment).image_frame(table, page, |frame| {
                        crate::mem::paging::write_frame(frame, 0, buffer.as_slice());
                    })
                }),
            };
            let mapped = frame.and_then(|frame| {
                process.with_space(|space| {
                    space.map_shared(table, base + rva, frame, page_protect(&image, rva))
                })
            });
            if mapped.is_err() {
                let _ = process.with_space(|space| space.release(table, base));
                return Err(STATUS_NO_MEMORY);
            }
        }
        // The view holds the segment for as long as it is mapped (taken before the view is
        // recorded: see `map_view`).
        let held = ob::locked(|directory| directory.reference_segment(segment));
        debug_assert!(held, "a segment being mapped lives");
        keep_view(process, base, 0, ob::Mapping::Image(segment))?;
        Ok(ImageView {
            base,
            at_base: base == image.image_base(),
            subsystem: image.subsystem(),
            subsystem_version: image.subsystem_version(),
        })
    }

    /// An image's view, as a process made from it records it in its PEB: the view's base (the
    /// image's preferred base, unless another region held it), the image's subsystem and the
    /// subsystem version it was linked for.
    #[derive(Clone, Copy, Debug)]
    pub struct ImageView {
        pub base: u32,
        /// Whether the view is at the image's preferred base.
        pub at_base: bool,
        pub subsystem: u16,
        pub subsystem_version: (u16, u16),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An image's layout is its headers' (preferred base, SizeOfImage); a PE file the loader's
    /// parse refuses — a foreign one, a truncated one — is STATUS_INVALID_IMAGE_FORMAT, and a file
    /// that is no PE file at all is told apart (see `not_an_image`'s test): a text file has no MZ,
    /// and a file cut before its new header is an MZ file without one, a DOS program's.
    #[test]
    fn image_layouts_come_from_the_headers() {
        let size = EXIT0.len() as u32;
        assert_eq!(
            image_layout(&EXIT0[..IMAGE_HEADERS], size),
            Ok((0x0040_0000, 0x3000))
        );
        assert_eq!(
            image_layout(b"plain text, not an image", 24),
            Err(STATUS_INVALID_IMAGE_NOT_MZ)
        );
        assert_eq!(
            image_layout(&EXIT0[..0x40], 0x40),
            Err(STATUS_INVALID_IMAGE_PROTECT)
        );
        assert_eq!(
            image_layout(&EXIT0[..IMAGE_HEADERS], size - 1),
            Err(STATUS_INVALID_IMAGE_FORMAT)
        );
        let mut foreign = EXIT0[..IMAGE_HEADERS].to_vec();
        let machine = u32::from_le_bytes(foreign[0x3C..0x40].try_into().unwrap()) as usize + 4;
        foreign[machine..machine + 2].copy_from_slice(&0x8664u16.to_le_bytes());
        assert_eq!(
            image_layout(&foreign, size),
            Err(STATUS_INVALID_IMAGE_FORMAT)
        );
    }

    /// A file that is no PE image, as Windows 2000's section creation refuses it (spawn's
    /// binaryforms block): without MZ (a text file, a single byte), a DOS program (no new header,
    /// one past the headers or of another kind, or a PE signature with no PE32 optional header
    /// after it), a Windows 3.x NE program (target 2) or another NE one (OS/2's, an unknown
    /// target's), an LE one; an MZ file whose DOS header is cut short, or whose PE32 header the
    /// parse refuses, is no image format at all.
    #[test]
    fn files_that_are_no_image_are_told_apart() {
        assert_eq!(
            not_an_image(b"not a program\r\n"),
            STATUS_INVALID_IMAGE_NOT_MZ
        );
        assert_eq!(not_an_image(b"M"), STATUS_INVALID_IMAGE_NOT_MZ);
        let mz = |new_header: u32, signature: &[u8], target: u8| {
            let mut bytes = vec![0u8; 0x200];
            bytes[..2].copy_from_slice(b"MZ");
            bytes[E_LFANEW..E_LFANEW + 4].copy_from_slice(&new_header.to_le_bytes());
            // A new header within the bytes gets its signature and target system.
            let at = new_header as usize;
            if at < 0x100 {
                bytes[at..at + signature.len()].copy_from_slice(signature);
                bytes[at + NE_TARGET_OS] = target;
            }
            bytes
        };
        assert_eq!(
            not_an_image(&mz(0x80, b"\0\0", 0)),
            STATUS_INVALID_IMAGE_PROTECT
        );
        assert_eq!(
            not_an_image(&mz(0x1000, b"", 0)),
            STATUS_INVALID_IMAGE_PROTECT,
            "past the headers"
        );
        assert_eq!(
            not_an_image(&mz(u32::MAX, b"", 0)),
            STATUS_INVALID_IMAGE_PROTECT
        );
        assert_eq!(
            not_an_image(&mz(0x80, b"NE", 2)),
            STATUS_INVALID_IMAGE_WIN_16
        );
        for target in [0, 1, 3, 4] {
            assert_eq!(
                not_an_image(&mz(0x80, b"NE", target)),
                STATUS_INVALID_IMAGE_NE_FORMAT,
                "target {target}"
            );
        }
        assert_eq!(
            not_an_image(&mz(0x80, b"LE", 0)),
            STATUS_INVALID_IMAGE_LE_FORMAT
        );
        assert_eq!(
            not_an_image(&mz(0x80, PE_SIGNATURE, 0)),
            STATUS_INVALID_IMAGE_PROTECT,
            "a PE signature, nothing after it"
        );
        let mut pe32 = mz(0x80, PE_SIGNATURE, 0);
        pe32[0x80 + OPTIONAL_HEADER..0x80 + OPTIONAL_HEADER + 2].copy_from_slice(&PE32_MAGIC);
        assert_eq!(not_an_image(&pe32), STATUS_INVALID_IMAGE_FORMAT);
        assert_eq!(
            not_an_image(b"MZ"),
            STATUS_INVALID_IMAGE_FORMAT,
            "a DOS header cut short"
        );
        assert_eq!(
            image_layout(&mz(0x80, b"NE", 2), 0x200),
            Err(STATUS_INVALID_IMAGE_WIN_16)
        );
    }

    /// A process's image section: its handle must grant SECTION_MAP_EXECUTE, or a generic right
    /// that maps to it (kernel32's CreateProcess opens it with SECTION_ALL_ACCESS); a data section
    /// is no image (STATUS_SECTION_NOT_IMAGE, ERROR_INVALID_PARAMETER to kernel32).
    #[test]
    fn a_process_image_maps_for_executing() {
        assert_eq!(process_image_access(SECTION_MAP_EXECUTE), Ok(()));
        assert_eq!(process_image_access(GENERIC_EXECUTE), Ok(()));
        assert_eq!(process_image_access(crate::ob::SECTION_ALL_ACCESS), Ok(()));
        assert_eq!(process_image_access(MAXIMUM_ALLOWED), Ok(()));
        assert_eq!(
            process_image_access(SECTION_MAP_READ | SECTION_QUERY | GENERIC_READ),
            Err(STATUS_ACCESS_DENIED)
        );
        assert_eq!(error(Err::<(), _>(STATUS_SECTION_NOT_IMAGE)), 87);
    }

    /// An image section's view is the whole image at its preferred base: no offset, no size short
    /// of the image, another base a conflict (an image is never relocated); the handle must map it
    /// for reading or executing.
    #[test]
    fn image_views_are_the_whole_image_at_its_base() {
        let (base, size) = (0x1000_0000, 0x3000);
        let map = SECTION_QUERY | SECTION_MAP_READ;
        assert_eq!(image_view(map, 0, 0, 0, base, size), Ok(()));
        assert_eq!(image_view(map, base, 0, size, base, size), Ok(()));
        assert_eq!(
            image_view(SECTION_QUERY | SECTION_MAP_EXECUTE, 0, 0, 0, base, size),
            Ok(())
        );
        assert_eq!(
            image_view(SECTION_QUERY, 0, 0, 0, base, size),
            Err(STATUS_ACCESS_DENIED)
        );
        assert_eq!(
            image_view(map, 0x2000_0000, 0, 0, base, size),
            Err(STATUS_CONFLICTING_ADDRESSES)
        );
        assert_eq!(
            image_view(map, 0, 0x1_0000, 0, base, size),
            Err(STATUS_INVALID_VIEW_SIZE)
        );
        assert_eq!(
            image_view(map, 0, 0, 0x1000, base, size),
            Err(STATUS_INVALID_VIEW_SIZE)
        );
    }
}
