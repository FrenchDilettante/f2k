//! A section's creation and its handles: NtCreateSection's rules ([`plan`]) and the service,
//! NtOpenSection, a handle's section or file referenced for a service, and a section's frames
//! given back when it goes. A data section's segment is [`super::data`]'s, an image section's
//! [`super::image`]'s.

use super::*;

/// The file a section is made of, as its creation checks it: its size, whether it is a directory,
/// and whether its handle was granted read and write access.
#[derive(Clone, Copy)]
pub struct Backing {
    pub size: u32,
    pub directory: bool,
    pub read: bool,
    pub write: bool,
}

/// What a section's creation settles on: its size, and whether its views may write it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Plan {
    pub size: u32,
    pub writable: bool,
}

/// NtCreateSection's rules, over the maximum size asked for (none: the file's), the page
/// protection, the allocation attributes and the file (none: the paging file). The paging file's
/// section needs a size (zero or none: STATUS_INVALID_PARAMETER_4); a file's is at most the file's
/// size (a read-only one larger is STATUS_SECTION_TOO_BIG; a read-write one larger would extend the
/// file on Windows 2000 and is refused, STATUS_MEDIA_WRITE_PROTECTED), and an empty file maps
/// nothing (STATUS_MAPPED_FILE_SIZE_ZERO). Its handle must have been granted read access, and write
/// access too for a read-write section (STATUS_ACCESS_DENIED); a directory is no file to map
/// (STATUS_INVALID_HANDLE). A section's frames are named within what its frame tables can hold
/// (STATUS_SECTION_TOO_BIG past it).
pub fn plan(
    maximum: Option<u64>,
    protect: u32,
    allocation: u32,
    file: Option<Backing>,
) -> Result<Plan, NtStatus> {
    if allocation & !(SEC_FILE | SEC_IMAGE | SEC_RESERVE | SEC_COMMIT | SEC_NOCACHE) != 0
        || allocation & (SEC_IMAGE | SEC_RESERVE | SEC_COMMIT) == 0
        || allocation & (SEC_RESERVE | SEC_COMMIT) == SEC_RESERVE | SEC_COMMIT
    {
        return Err(STATUS_INVALID_PARAMETER_6);
    }
    if allocation & SEC_IMAGE != 0 {
        return image_plan(protect, file);
    }
    let writable = match protect {
        PAGE_READONLY | PAGE_WRITECOPY => false,
        PAGE_READWRITE => true,
        _ => return Err(STATUS_INVALID_PAGE_PROTECTION),
    };
    let maximum = maximum.filter(|&size| size != 0);
    let size = match file {
        None => match maximum {
            None => return Err(STATUS_INVALID_PARAMETER_4),
            Some(size) if size > u32::MAX as u64 => return Err(STATUS_INVALID_PARAMETER_4),
            Some(size) => size as u32,
        },
        Some(file) => {
            if file.directory {
                return Err(STATUS_INVALID_HANDLE);
            }
            if !file.read || writable && !file.write {
                return Err(STATUS_ACCESS_DENIED);
            }
            match maximum {
                None if file.size == 0 => return Err(STATUS_MAPPED_FILE_SIZE_ZERO),
                None => file.size,
                Some(size) if size > file.size as u64 => {
                    return Err(if writable {
                        STATUS_MEDIA_WRITE_PROTECTED
                    } else {
                        STATUS_SECTION_TOO_BIG
                    });
                }
                Some(size) => size as u32,
            }
        }
    };
    if size as u64 > crate::mem::vm::SECTION_MAX {
        return Err(STATUS_SECTION_TOO_BIG);
    }
    Ok(Plan { size, writable })
}

/// An image section's rules over its file, before the image itself is read (see
/// [`image_layout`]): a file opened for reading (or executing), and a page protection a view of
/// code takes (any but no-access); the size is the image's, settled by its parse.
fn image_plan(protect: u32, file: Option<Backing>) -> Result<Plan, NtStatus> {
    let file = file.ok_or(STATUS_INVALID_FILE_FOR_SECTION)?;
    if !matches!(
        protect,
        PAGE_READONLY
            | PAGE_READWRITE
            | PAGE_WRITECOPY
            | PAGE_EXECUTE
            | PAGE_EXECUTE_READ
            | PAGE_EXECUTE_READWRITE
            | PAGE_EXECUTE_WRITECOPY
    ) {
        return Err(STATUS_INVALID_PAGE_PROTECTION);
    }
    if file.directory {
        return Err(STATUS_INVALID_HANDLE);
    }
    if !file.read {
        return Err(STATUS_ACCESS_DENIED);
    }
    if file.size == 0 {
        return Err(STATUS_MAPPED_FILE_SIZE_ZERO);
    }
    Ok(Plan {
        size: file.size,
        writable: false,
    })
}

#[cfg(target_arch = "x86")]
pub use target::*;

#[cfg(target_arch = "x86")]
mod target {
    use super::*;
    use crate::mem::vm::CurrentPages;
    use crate::nt::call::{calling_process, Handle, NtCall, NtResult, UserAddr, UserPtr};
    use crate::nt::object::is_console_handle;
    use crate::nt::sync;
    use crate::ob::{self, ObjectType};

    /// A section is gone: it drops its hold on its frames. A cached image segment's are parked,
    /// its image `parked` pages long: each still its own comes off Standby first.
    pub fn release_frames(mut frames: crate::mem::vm::SectionFrames, parked: Option<u32>) {
        match parked {
            Some(pages) => frames.release_parked(&mut CurrentPages, pages),
            None => frames.release(&mut CurrentPages),
        }
    }

    /// The record of the file a section's or a segment's file object opens: a disk file's, as
    /// [`file_of`] refuses any other device's.
    pub fn mapped_record(object: &crate::fs::file::FileObject) -> crate::fs::file::FileRecordId {
        object.disk().expect("a mapped file is a disk file")
    }

    /// The file object a handle names, referenced for the caller's use (Windows 2000's
    /// ObReferenceObjectByHandle: another thread closing the handle meanwhile leaves the object,
    /// and its file's record, in place), with its file as its record holds it now and the access
    /// the handle was granted (as Windows 2000's NtCreateSection references the file for the
    /// access the section needs: a duplicate made with less access than its open maps less).
    /// STATUS_INVALID_HANDLE for a handle naming nothing (a console handle, or one closed before
    /// the reference), STATUS_OBJECT_TYPE_MISMATCH for another kind, and
    /// STATUS_INVALID_FILE_FOR_SECTION for a file object of a device other than the disk.
    fn file_of(
        handle: u32,
    ) -> Result<(ob::ObRef, crate::fs::fat32::lookup::File, Backing), NtStatus> {
        if is_console_handle(handle) {
            return Err(STATUS_INVALID_HANDLE);
        }
        let entry = calling_process()
            .lookup_handle(handle)
            .ok_or(STATUS_INVALID_HANDLE)?;
        let id = entry.object_id().ok_or(STATUS_INVALID_HANDLE)?;
        if id.kind != ObjectType::File {
            return Err(STATUS_OBJECT_TYPE_MISMATCH);
        }
        let access = crate::fs::file::rights::share_access(id.kind.granted(entry.access));
        let held = ob::reference(id).ok_or(STATUS_INVALID_HANDLE)?;
        let record = ob::locked(|directory| directory.file(id).map(|object| object.disk()))
            .ok_or(STATUS_INVALID_HANDLE)?;
        // Only a disk file is mapped: another device's file object has no pages to map (Windows
        // 2000's answer for a file object without section pointers).
        let record = record.ok_or(STATUS_INVALID_FILE_FOR_SECTION)?;
        let file = crate::fs::io::file_at(record);
        let backing = Backing {
            size: file.size,
            directory: file.directory,
            read: access & crate::fs::file::ACCESS_READ != 0,
            write: access & crate::fs::file::ACCESS_WRITE != 0,
        };
        Ok((held, file, backing))
    }

    /// NtCreateSection (see [`plan`]): a section of the file the handle names, or of the paging
    /// file (no handle), named or not (see `sync`'s create). A file's data section holds its
    /// file's data segment (see [`create_data_section`]), an image section its image segment (see
    /// [`create_image_section`]): the segment holds the file object, and the file counts it as
    /// mapped, so it stays open, and cannot be truncated nor deleted, while either lives. A paging
    /// file's section's frames are its own, made as views need them.
    #[allow(clippy::too_many_arguments)]
    pub fn create_section(
        call: &mut NtCall,
        slot: UserPtr<u32>,
        access: u32,
        attributes: UserAddr,
        maximum: UserPtr<u64>,
        protect: u32,
        allocation: u32,
        file: Handle,
    ) -> NtResult {
        let maximum = if maximum.is_null() {
            None
        } else {
            Some(maximum.read()?)
        };
        let backing = if file.raw() == 0 {
            None
        } else {
            Some(file_of(file.raw())?)
        };
        let plan = plan(
            maximum,
            protect,
            allocation,
            backing.as_ref().map(|&(_, _, backing)| backing),
        )?;
        // The file object stays referenced to the end of the call (`backing` holds it): its
        // handle's closing meanwhile, on another thread, leaves it and its record in place.
        let section = match &backing {
            None => ob::SectionObject {
                size: plan.size,
                writable: plan.writable,
                reserve: allocation & SEC_RESERVE != 0,
                ..ob::SectionObject::none()
            },
            Some((held, file, _)) if allocation & SEC_IMAGE != 0 => {
                return create_image_section(
                    call.passive(),
                    slot,
                    access,
                    attributes,
                    held.id(),
                    file,
                );
            }
            Some((held, _, _)) => {
                return create_data_section(
                    call.passive(),
                    slot,
                    access,
                    attributes,
                    held.id(),
                    plan,
                );
            }
        };
        sync::create(
            call.passive(),
            slot,
            access,
            attributes,
            ObjectType::Section,
            |directory| directory.create_section(section),
        )
    }

    /// NtOpenSection: a new handle to the live section the name binds (see `sync`'s open).
    pub fn open_section(
        _call: &mut NtCall,
        slot: UserPtr<u32>,
        access: u32,
        attributes: UserAddr,
    ) -> NtResult {
        sync::open(slot, access, attributes, ObjectType::Section)
    }

    /// The section a handle names, referenced, with the access the handle was granted.
    pub(in crate::nt::section) fn section_of(handle: u32) -> Result<(ob::ObRef, u32), NtStatus> {
        if is_console_handle(handle) {
            return Err(STATUS_INVALID_HANDLE);
        }
        let entry = calling_process()
            .lookup_handle(handle)
            .ok_or(STATUS_INVALID_HANDLE)?;
        let id = entry.object_id().ok_or(STATUS_INVALID_HANDLE)?;
        if id.kind != ObjectType::Section {
            return Err(STATUS_OBJECT_TYPE_MISMATCH);
        }
        Ok((
            ob::reference(id).ok_or(STATUS_INVALID_HANDLE)?,
            entry.access,
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The paging file's sections (memory/mapping's): a read-write one of a size; the refusals map
    /// to the errors the captures print.
    #[test]
    fn the_section_rules() {
        let commit = SEC_COMMIT;
        assert_eq!(
            plan(Some(0x10_0000), PAGE_READWRITE, commit, None),
            Ok(Plan {
                size: 0x10_0000,
                writable: true
            })
        );
        assert_eq!(
            plan(Some(0x1000), PAGE_WRITECOPY, SEC_RESERVE, None).map(|plan| plan.writable),
            Ok(false)
        );
        assert_eq!(
            error(plan(None, PAGE_READWRITE, commit, None)),
            87,
            "the paging file needs a size"
        );
        assert_eq!(error(plan(Some(0), PAGE_READWRITE, commit, None)), 87);
        assert_eq!(
            error(plan(Some(0x1000), 0x10, commit, None)),
            87,
            "PAGE_EXECUTE"
        );
        assert_eq!(
            error(plan(Some(0x1000), PAGE_READONLY, 0, None)),
            87,
            "no allocation attribute"
        );
        assert_eq!(
            error(plan(
                Some(0x1000),
                PAGE_READONLY,
                SEC_RESERVE | SEC_COMMIT,
                None
            )),
            87
        );
        assert_eq!(error(plan(Some(1 << 32), PAGE_READWRITE, commit, None)), 87);
        assert_eq!(
            plan(Some(0x1000), PAGE_READONLY, SEC_IMAGE, None),
            Err(STATUS_INVALID_FILE_FOR_SECTION),
            "an image section needs its file"
        );
        assert_eq!(
            error(plan(
                Some(crate::mem::vm::SECTION_MAX + 1),
                PAGE_READWRITE,
                commit,
                None
            )),
            8
        );
    }

    const FILE: Backing = Backing {
        size: 0x2_0000,
        directory: false,
        read: true,
        write: false,
    };

    /// A file's sections (files/mapping's): the file's size when none is asked, no larger than the
    /// file, never of an empty file, of a directory or of an open that may not read; read-write
    /// only over an open that may write.
    #[test]
    fn the_file_section_rules() {
        let commit = SEC_COMMIT;
        assert_eq!(
            plan(None, PAGE_READONLY, commit, Some(FILE)),
            Ok(Plan {
                size: 0x2_0000,
                writable: false
            })
        );
        assert_eq!(
            plan(Some(0x1000), PAGE_READONLY, commit, Some(FILE)),
            Ok(Plan {
                size: 0x1000,
                writable: false
            })
        );
        assert_eq!(
            error(plan(
                Some(0x2_0000 + 100_000),
                PAGE_READONLY,
                commit,
                Some(FILE)
            )),
            8,
            "larger than the file"
        );
        let empty = Backing { size: 0, ..FILE };
        assert_eq!(
            error(plan(None, PAGE_READONLY, commit, Some(empty))),
            1006,
            "an empty file"
        );
        assert_eq!(
            error(plan(None, PAGE_READWRITE, commit, Some(FILE))),
            5,
            "a read-write section of a read-only open"
        );
        let writable = Backing {
            write: true,
            ..FILE
        };
        assert_eq!(
            plan(None, PAGE_READWRITE, commit, Some(writable)),
            Ok(Plan {
                size: 0x2_0000,
                writable: true
            })
        );
        assert_eq!(
            error(plan(Some(0x3_0000), PAGE_READWRITE, commit, Some(writable))),
            19,
            "a read-write section past the file would extend it"
        );
        let unreadable = Backing {
            read: false,
            ..FILE
        };
        assert_eq!(
            error(plan(None, PAGE_READONLY, commit, Some(unreadable))),
            5
        );
        let directory = Backing {
            directory: true,
            ..FILE
        };
        assert_eq!(error(plan(None, PAGE_READONLY, commit, Some(directory))), 6);
        assert_eq!(
            error(plan(None, 0x10, commit, Some(FILE))),
            87,
            "PAGE_EXECUTE"
        );
        assert_eq!(
            error(plan(None, PAGE_READONLY, 0, Some(FILE))),
            87,
            "no allocation attribute"
        );
    }

    /// Image sections (LdrLoadDll's): of a file opened for reading, not empty, not a directory,
    /// with any protection but no-access; the size is the image's, read from its headers.
    #[test]
    fn the_image_section_rules() {
        let image = SEC_IMAGE;
        assert_eq!(
            plan(None, PAGE_EXECUTE, image, Some(FILE)),
            Ok(Plan {
                size: FILE.size,
                writable: false
            })
        );
        assert_eq!(
            plan(None, PAGE_READWRITE, image, Some(FILE)).map(|plan| plan.writable),
            Ok(false)
        );
        assert_eq!(
            plan(None, PAGE_EXECUTE, image, None),
            Err(STATUS_INVALID_FILE_FOR_SECTION)
        );
        assert_eq!(
            plan(None, PAGE_NOACCESS, image, Some(FILE)),
            Err(STATUS_INVALID_PAGE_PROTECTION)
        );
        let directory = Backing {
            directory: true,
            ..FILE
        };
        assert_eq!(
            plan(None, PAGE_EXECUTE, image, Some(directory)),
            Err(STATUS_INVALID_HANDLE)
        );
        let unreadable = Backing {
            read: false,
            ..FILE
        };
        assert_eq!(
            plan(None, PAGE_EXECUTE, image, Some(unreadable)),
            Err(STATUS_ACCESS_DENIED)
        );
        let empty = Backing { size: 0, ..FILE };
        assert_eq!(
            plan(None, PAGE_EXECUTE, image, Some(empty)),
            Err(STATUS_MAPPED_FILE_SIZE_ZERO)
        );
    }
}
