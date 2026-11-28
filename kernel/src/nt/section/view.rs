//! NtMapViewOfSection and NtUnmapViewOfSection: the view rules ([`view`], [`view_maximum`],
//! [`view_arguments`]), a data view's mapping (a paging file's pages made now, a file's as
//! prototype entries its faults resolve: [`segment_in`]), and the unmap, which writes a
//! write-maximum view's pages back first ([`write_back_view`]). An image section's view is
//! [`map_image`]'s.

use super::*;

/// A view of `bytes` (zero: to the section's end) from `offset`, at `base` (zero: anywhere), with
/// `protect`, of a section of `size` bytes, `writable` or not, through a handle granted `access`:
/// the view's size in bytes. NtMapViewOfSection's rules.
pub fn view(
    access: u32,
    protect: u32,
    size: u32,
    writable: bool,
    base: u32,
    offset: u64,
    bytes: u32,
) -> Result<u32, NtStatus> {
    let needs = if protect == PAGE_READWRITE {
        SECTION_MAP_WRITE
    } else {
        SECTION_MAP_READ
    };
    if section_access(access) & needs == 0 {
        return Err(STATUS_ACCESS_DENIED);
    }
    if protect == PAGE_READWRITE && !writable {
        return Err(STATUS_SECTION_PROTECTION);
    }
    if !offset.is_multiple_of(GRANULARITY as u64) || !base.is_multiple_of(GRANULARITY) {
        return Err(STATUS_MAPPED_ALIGNMENT);
    }
    if offset >= size as u64 {
        return Err(STATUS_INVALID_VIEW_SIZE);
    }
    let rest = size - offset as u32;
    match bytes {
        0 => Ok(rest),
        bytes if bytes > rest => Err(STATUS_INVALID_VIEW_SIZE),
        bytes => Ok(bytes),
    }
}

/// The maximum of a view with `protect` of a section `writable` or not, through a handle granted
/// `access` (see [`crate::mem::vm::Maximum`]): its section's frames are its to write only when the
/// section is read-write and the handle may map it for writing; a copy-on-write view of such a
/// section takes a writable protection copy-on-write; any other view takes none.
pub fn view_maximum(access: u32, protect: u32, writable: bool) -> crate::mem::vm::Maximum {
    use crate::mem::vm::Maximum;
    if !writable || section_access(access) & SECTION_MAP_WRITE == 0 {
        Maximum::Read
    } else if protect == PAGE_WRITECOPY {
        Maximum::CopyOnWrite
    } else {
        Maximum::Write
    }
}

/// NtMapViewOfSection's own argument checks, before the handle is looked at: the zero bits (at
/// most 21: STATUS_INVALID_PARAMETER_4), the inherit disposition, the allocation type and the
/// view's protection. Where a data view without a base goes (see [`crate::mem::vm::Placement`]).
pub fn view_arguments(
    zero_bits: u32,
    inherit: u32,
    allocation: u32,
    protect: u32,
) -> Result<crate::mem::vm::Placement, NtStatus> {
    let placement = crate::mem::vm::Placement::of(zero_bits, allocation & MEM_TOP_DOWN != 0)
        .ok_or(STATUS_INVALID_PARAMETER_4)?;
    if inherit != VIEW_SHARE && inherit != VIEW_UNMAP {
        return Err(STATUS_INVALID_PARAMETER_8);
    }
    if allocation & !(MEM_TOP_DOWN | SEC_NO_CHANGE) != 0 {
        return Err(STATUS_INVALID_PARAMETER_9);
    }
    if !matches!(
        protect,
        PAGE_NOACCESS | PAGE_READONLY | PAGE_READWRITE | PAGE_WRITECOPY
    ) {
        return Err(STATUS_INVALID_PAGE_PROTECTION);
    }
    Ok(placement)
}

#[cfg(target_arch = "x86")]
pub use target::*;

#[cfg(target_arch = "x86")]
mod target {
    use super::*;
    use crate::mem::vm::{CurrentPages, Kind, PAGE};
    use crate::nt::call::{Handle, NtCall, NtResult, UserAddr, UserPtr};
    use crate::nt::memory::{capture, with_process, with_space};
    use crate::ob::{self, ObjectId};

    /// NtMapViewOfSection (see [`view`]): a view of the section in the calling process, at the base
    /// asked for or anywhere, its pages the section's frames (made now when no view needed them
    /// yet: a file's bytes, zeros past its end, or the paging file's zeros) — read-write for
    /// PAGE_READWRITE, copy-on-write for PAGE_WRITECOPY, read-only or no-access otherwise. The
    /// base, the offset and the view's size (whole pages) written back. The commit size is unused
    /// (a view's pages are all committed).
    #[allow(clippy::too_many_arguments)]
    fn map_view_of_section_held(
        call: &mut NtCall,
        section: Handle,
        process: Handle,
        base: UserPtr<u32>,
        zero_bits: u32,
        _commit_size: u32,
        offset: UserPtr<u64>,
        size: UserPtr<u32>,
        inherit: u32,
        allocation: u32,
        protect: u32,
    ) -> NtResult {
        let placement = view_arguments(zero_bits, inherit, allocation, protect)?;
        let requested = capture(base)?;
        let at = if offset.is_null() {
            0
        } else {
            let at = offset.read()?;
            offset.write(at)?;
            at
        };
        let length = capture(size)?;
        let (object, access) = section_of(section.raw())?;
        let record = object.section();
        if let Some(segment) = record.segment {
            image_view(
                access,
                requested,
                at,
                length,
                record.image_base,
                record.size,
            )?;
            // The section holds its segment while this call references it.
            let mapped = with_process(call, process, |record| {
                map_image(record, &mut CurrentPages, segment)
            })?;
            base.write(mapped.base)?;
            size.write(record.size)?;
            return Ok(if mapped.at_base {
                STATUS_SUCCESS
            } else {
                STATUS_IMAGE_NOT_AT_BASE
            });
        }
        let bytes = view(
            access,
            protect,
            record.size,
            record.writable,
            requested,
            at,
            length,
        )?;
        let maximum = view_maximum(access, protect, record.writable);
        let mapped = with_process(call, process, |record| {
            map_view(
                record,
                &mut CurrentPages,
                object.id(),
                requested,
                placement,
                at as u32,
                bytes,
                protect,
                maximum,
            )
        })?;
        base.write(mapped)?;
        size.write(bytes.next_multiple_of(PAGE))?;
        Ok(STATUS_SUCCESS)
    }

    /// NtMapViewOfSection (see [`map_view_of_section_held`]), as one critical region: a file's
    /// pages are read with the section referenced, and a termination requested meanwhile ends the
    /// thread only once the reference has gone.
    #[allow(clippy::too_many_arguments)]
    pub fn map_view_of_section(
        call: &mut NtCall,
        section: Handle,
        process: Handle,
        base: UserPtr<u32>,
        zero_bits: u32,
        commit_size: u32,
        offset: UserPtr<u64>,
        size: UserPtr<u32>,
        inherit: u32,
        allocation: u32,
        protect: u32,
    ) -> NtResult {
        crate::process::threads::critical_region(|| {
            map_view_of_section_held(
                call,
                section,
                process,
                base,
                zero_bits,
                commit_size,
                offset,
                size,
                inherit,
                allocation,
                protect,
            )
        })
    }

    /// Map `bytes` of the section `object` names from `offset` as a reservation of its own (at
    /// `requested`, or where `placement` puts it) in `process`'s address space, the live one, its
    /// allocation protection `protect` and its maximum `maximum` (see [`view_maximum`]). A
    /// file-backed section's pages are not read now: each page gets a prototype entry naming its
    /// section page index, and the fault path maps its file's data segment's frame for it (see
    /// [`segment_in`]). A paging-file section's pages are made zeroed now and shared through the
    /// section's frames. The address space is locked a step at a time: the reservation, each
    /// page's entry, the view's record.
    #[allow(clippy::too_many_arguments)]
    fn map_view(
        process: &crate::process::Process,
        table: &mut CurrentPages,
        object: ObjectId,
        requested: u32,
        placement: crate::mem::vm::Placement,
        offset: u32,
        bytes: u32,
        protect: u32,
        maximum: crate::mem::vm::Maximum,
    ) -> Result<u32, NtStatus> {
        let section = ob::locked(|directory| {
            *directory
                .section(object)
                .expect("the caller holds the section")
        });
        let pages = bytes.div_ceil(PAGE);
        let base = process
            .with_space(|space| {
                space.reserve_placed(
                    (requested != 0).then_some(requested),
                    placement,
                    pages * PAGE,
                    protect,
                    Kind::Mapped(maximum),
                )
            })
            .map_err(|error| match error {
                crate::mem::vm::VmError::InvalidAddress => STATUS_CONFLICTING_ADDRESSES,
                crate::mem::vm::VmError::InvalidParameter => STATUS_INVALID_PARAMETER_2,
                crate::mem::vm::VmError::NoMemory => STATUS_NO_MEMORY,
            })?;
        if section.paging_file {
            // The paging file's pages start zeroed: made now, shared through the section's frames
            // (a write through one view shows in the others).
            for page in 0..pages {
                let made = ob::locked(|directory| {
                    section_frames(directory, object).frame(table, offset / PAGE + page, |_| ())
                });
                let mapped = made.and_then(|frame| {
                    process.with_space(|space| {
                        space.map_shared(table, base + page * PAGE, frame, protect)
                    })
                });
                if mapped.is_err() {
                    let _ = process.with_space(|space| space.release(table, base));
                    return Err(STATUS_NO_MEMORY);
                }
            }
        } else {
            // A file's view: prototype entries, the pages faulted in from the file on first touch.
            for page in 0..pages {
                let index = offset / PAGE + page;
                let entry = crate::mem::pte::encode_backing(
                    crate::mem::pte::PROTOTYPE,
                    crate::mem::pte::slot_field(index),
                    protect,
                );
                let mapped =
                    process.with_space(|space| space.map_soft(table, base + page * PAGE, entry));
                if mapped.is_err() {
                    let _ = process.with_space(|space| space.release(table, base));
                    return Err(STATUS_NO_MEMORY);
                }
            }
        }
        // The view holds its section for as long as it is mapped: the reference is taken before
        // the view is recorded, as from then on another thread may unmap it and drop it.
        let held = ob::locked(|directory| directory.reference(object));
        debug_assert!(held, "a section being mapped lives");
        keep_view(process, base, offset, ob::Mapping::Section(object))?;
        Ok(base)
    }

    /// Record the view just mapped at `base` from `offset` of `mapping`, whose reference the
    /// caller took for it, in its region's record (see
    /// [`crate::mem::vm::AddressSpace::add_view_at`]): no count of views bounds it, the region's
    /// record being there since its reservation. A region that is gone or records another view —
    /// no thread frees a view's region, so never — drops the reference again: STATUS_NO_MEMORY.
    pub(in crate::nt::section) fn keep_view(
        process: &crate::process::Process,
        base: u32,
        offset: u32,
        mapping: ob::Mapping,
    ) -> Result<(), NtStatus> {
        let recorded = process.with_space(|space| space.add_view_at(base, offset, mapping));
        debug_assert!(recorded, "a mapper's region records its view");
        if recorded {
            return Ok(());
        }
        ob::release_mapping(mapping);
        Err(STATUS_NO_MEMORY)
    }

    /// The frames of the section `object` names, which the caller holds.
    fn section_frames(
        directory: &mut ob::Directory,
        object: ObjectId,
    ) -> &mut crate::mem::vm::SectionFrames {
        &mut directory
            .section(object)
            .expect("the caller holds the section")
            .frames
    }

    /// NtUnmapViewOfSection: unmap the view holding the address — any address inside it names it,
    /// as on Windows 2000 — (a section, or an image segment, nothing names any more goes with its
    /// last view). A write-maximum view of a file's section writes the pages it wrote back to the
    /// file first (see [`write_back_view`]). STATUS_NOT_MAPPED_VIEW for an address no view holds.
    pub fn unmap_view_of_section(
        call: &mut NtCall,
        process: Handle,
        address: UserAddr,
    ) -> NtResult {
        let (view, region) = with_space(call, process, |space, _pages| {
            // A data view, or an image section's (the image and the system DLLs, mapped by the
            // kernel itself, are no views).
            let region = space
                .region_at(address.raw())
                .filter(|region| matches!(region.kind, Kind::Mapped(_) | Kind::Image))
                .ok_or(STATUS_NOT_MAPPED_VIEW)?;
            let view = space.take_view(region.base).ok_or(STATUS_NOT_MAPPED_VIEW)?;
            Ok((view, region))
        })?;
        // The view's pages go back to the file before its frames are dropped (a write-maximum
        // view of a file-backed section); the address space's lock is not held across the file's
        // I/O.
        write_back_view(&view, &region)?;
        with_space(call, process, |space, pages| {
            let _ = space.release(pages, view.base);
            Ok(())
        })?;
        // The view's reference goes; a section or segment nothing else references goes with it.
        ob::release_mapping(view.mapping);
        Ok(STATUS_SUCCESS)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The views' refusals: a read-write view needs SECTION_MAP_WRITE (ERROR_ACCESS_DENIED) and a
    /// read-write section; offsets are on the granularity (ERROR_MAPPED_ALIGNMENT); a view stays
    /// inside the section.
    #[test]
    fn the_view_rules() {
        let read_only_handle = 0x000F_0005;
        assert_eq!(
            error(view(
                read_only_handle,
                PAGE_READWRITE,
                0x2_0000,
                false,
                0,
                0,
                0
            )),
            5
        );
        assert_eq!(
            view(read_only_handle, PAGE_READONLY, 0x2_0000, false, 0, 0, 0),
            Ok(0x2_0000)
        );
        assert_eq!(
            view(
                read_only_handle,
                PAGE_READONLY,
                0x2_0000,
                false,
                0,
                0x1_0000,
                1000
            ),
            Ok(1000)
        );
        assert_eq!(
            error(view(
                read_only_handle,
                PAGE_READONLY,
                0x2_0000,
                false,
                0,
                0x1000,
                1000
            )),
            1132
        );
        assert_eq!(
            error(view(
                crate::ob::SECTION_ALL_ACCESS,
                PAGE_READWRITE,
                0x2_0000,
                false,
                0,
                0,
                0
            )),
            87
        );
        assert_eq!(
            error(view(
                read_only_handle,
                PAGE_READONLY,
                0x2_0000,
                false,
                0,
                0x2_0000,
                0
            )),
            5,
            "past the end"
        );
        assert_eq!(
            error(view(
                read_only_handle,
                PAGE_READONLY,
                0x2_0000,
                false,
                0,
                0x1_0000,
                0x1_0001
            )),
            5
        );
        assert_eq!(
            view(GENERIC_WRITE, PAGE_READWRITE, 0x1000, true, 0, 0, 0),
            Ok(0x1000),
            "generic rights map"
        );
        assert_eq!(
            error(view(SECTION_QUERY, PAGE_READONLY, 0x1000, true, 0, 0, 0)),
            5
        );
        assert_eq!(
            view(
                SECTION_QUERY | SECTION_MAP_READ,
                PAGE_WRITECOPY,
                0x1000,
                true,
                0,
                0,
                0
            ),
            Ok(0x1000),
            "a copy-on-write view reads the section"
        );
        assert_eq!(error(view_arguments(0, 0, 0, PAGE_READONLY)), 87);
        assert_eq!(
            error(view_arguments(0, VIEW_SHARE, 0x1000, PAGE_READONLY)),
            87
        );
        assert_eq!(error(view_arguments(0, VIEW_SHARE, 0, 0x40)), 87);
        assert_eq!(
            view_arguments(0, VIEW_UNMAP, MEM_TOP_DOWN, PAGE_NOACCESS),
            Ok(crate::mem::vm::Placement {
                end: crate::mem::vm::USER_HIGH,
                top_down: true
            })
        );
        assert_eq!(
            view_arguments(3, VIEW_SHARE, 0, PAGE_READONLY),
            Ok(crate::mem::vm::Placement {
                end: 0x2000_0000,
                top_down: false
            }),
            "the zero bits' limit"
        );
        assert_eq!(
            view_arguments(22, VIEW_SHARE, 0, PAGE_READONLY),
            Err(STATUS_INVALID_PARAMETER_4)
        );
    }

    /// A view's maximum: a read-write section's frames are its to write only through a handle
    /// granted SECTION_MAP_WRITE (its generic rights mapped), and only when it is not mapped
    /// copy-on-write; a read-only or copy-on-write section's views never write them.
    #[test]
    fn a_views_maximum_is_its_sections_and_its_handles() {
        use crate::mem::vm::Maximum;
        let read = SECTION_QUERY | SECTION_MAP_READ;
        let write = read | SECTION_MAP_WRITE;
        assert_eq!(view_maximum(write, PAGE_READWRITE, true), Maximum::Write);
        assert_eq!(view_maximum(write, PAGE_READONLY, true), Maximum::Write);
        assert_eq!(
            view_maximum(GENERIC_WRITE, PAGE_READONLY, true),
            Maximum::Write
        );
        assert_eq!(
            view_maximum(write, PAGE_WRITECOPY, true),
            Maximum::CopyOnWrite
        );
        assert_eq!(view_maximum(read, PAGE_READONLY, true), Maximum::Read);
        assert_eq!(view_maximum(read, PAGE_WRITECOPY, true), Maximum::Read);
        assert_eq!(
            view_maximum(GENERIC_READ, PAGE_READONLY, true),
            Maximum::Read
        );
        assert_eq!(
            view_maximum(crate::ob::SECTION_ALL_ACCESS, PAGE_READONLY, false),
            Maximum::Read
        );
        assert_eq!(view_maximum(write, PAGE_WRITECOPY, false), Maximum::Read);
        assert!(!Maximum::Read.allows(PAGE_READWRITE));
        assert!(Maximum::Read.allows(PAGE_WRITECOPY) && Maximum::Read.allows(PAGE_NOACCESS));
        assert!(Maximum::CopyOnWrite.allows(PAGE_READWRITE));
        assert!(!Maximum::Write.allows(PAGE_EXECUTE_READ));
        assert!(!Maximum::Write.allows(PAGE_EXECUTE_WRITECOPY));
    }
}
