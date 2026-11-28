//! NtQuerySection: its classes, SECTION_BASIC_INFORMATION and SECTION_IMAGE_INFORMATION (the
//! latter from the image's headers), and the class, length and access rules.

use rtl::pod::Pod;

use super::*;

info_class! {
    /// The classes NtQuerySection answers (SECTION_INFORMATION_CLASS).
    pub enum SectionClass {
        /// SECTION_BASIC_INFORMATION.
        Basic = 0,
        /// SECTION_IMAGE_INFORMATION.
        Image = 1,
    }
}

impl SectionClass {
    /// The class's structure's size.
    pub fn size(self) -> u32 {
        (match self {
            SectionClass::Basic => size_of::<SectionBasicInformation>(),
            SectionClass::Image => size_of::<SectionImageInformation>(),
        }) as u32
    }
}

/// SECTION_BASIC_INFORMATION: a section's base (zero for every section on Windows 2000, an image
/// section's included: a section has no base of its own, only its views do), its allocation
/// attributes and its size (a LARGE_INTEGER).
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SectionBasicInformation {
    pub base_address: u32,
    pub allocation_attributes: u32,
    pub maximum_size: u64,
}

const _: () = assert!(size_of::<SectionBasicInformation>() == 16);

// SAFETY: two u32s and a u64 at offset 8, 16 bytes without padding (asserted above, on every
// target); any bits make a value.
unsafe impl Pod for SectionBasicInformation {}

/// What a section is made of, as its basic information names it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SectionKind {
    /// An image section (SEC_IMAGE | SEC_FILE).
    Image,
    /// A file's data section (SEC_FILE).
    File,
    /// The paging file's, created SEC_COMMIT or SEC_RESERVE.
    PagingFile { reserve: bool },
}

impl SectionBasicInformation {
    /// A section's: its kind's attributes and its size (an image's SizeOfImage, a data
    /// section's maximum size).
    pub fn of(kind: SectionKind, size: u32) -> Self {
        let allocation_attributes = match kind {
            SectionKind::Image => SEC_IMAGE | SEC_FILE,
            SectionKind::File => SEC_FILE,
            SectionKind::PagingFile { reserve: true } => SEC_RESERVE,
            SectionKind::PagingFile { reserve: false } => SEC_COMMIT,
        };
        SectionBasicInformation {
            base_address: 0,
            allocation_attributes,
            maximum_size: size as u64,
        }
    }
}

/// SECTION_IMAGE_INFORMATION as Windows 2000 (NT 5.0) lays it out, 0x30 bytes: what the image's
/// headers say of its first thread and its subsystem, for kernel32's CreateProcess.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SectionImageInformation {
    /// The entry point's address, at the image's preferred base.
    pub transfer_address: u32,
    /// The zero bits of the image's base: none asked.
    pub zero_bits: u32,
    /// The stack reservation and commit the headers ask for its threads.
    pub maximum_stack_size: u32,
    pub committed_stack_size: u32,
    /// The subsystem, and the subsystem version it was linked for (minor, then major).
    pub subsystem_type: u32,
    pub subsystem_minor_version: u16,
    pub subsystem_major_version: u16,
    /// The global pointer: none on x86.
    pub gp_value: u32,
    /// The file header's characteristics, the optional header's DLL characteristics, and the
    /// machine.
    pub image_characteristics: u16,
    pub dll_characteristics: u16,
    pub machine: u16,
    /// Whether the image holds code (its headers' code size is not zero).
    pub image_contains_code: u8,
    pub spare1: u8,
    /// The optional header's loader flags.
    pub loader_flags: u32,
    pub reserved: [u32; 2],
}

const _: () = {
    use core::mem::offset_of;
    // Windows 2000's size and offsets.
    assert!(size_of::<SectionImageInformation>() == 0x30);
    assert!(offset_of!(SectionImageInformation, subsystem_minor_version) == 0x14);
    assert!(offset_of!(SectionImageInformation, gp_value) == 0x18);
    assert!(offset_of!(SectionImageInformation, image_characteristics) == 0x1C);
    assert!(offset_of!(SectionImageInformation, machine) == 0x20);
    assert!(offset_of!(SectionImageInformation, image_contains_code) == 0x22);
    assert!(offset_of!(SectionImageInformation, loader_flags) == 0x24);
    assert!(offset_of!(SectionImageInformation, reserved) == 0x28);
};

// SAFETY: integers and an array of them, 0x30 bytes without padding (the size and offsets asserted
// above are the fields' sums); any bits make a value.
unsafe impl Pod for SectionImageInformation {}

/// An image's SECTION_IMAGE_INFORMATION, from its first bytes `headers` (up to [`IMAGE_HEADERS`])
/// in a file of `file_size` bytes: the loader's parse, and the header fields it reports beyond
/// it (the stack sizes, the DLL characteristics, the machine, whether there is code, the loader
/// flags). STATUS_INVALID_IMAGE_FORMAT for a file the loader's parse refuses (an image section's
/// file never is: its creation parsed it).
pub fn image_information(
    headers: &[u8],
    file_size: u32,
) -> Result<SectionImageInformation, NtStatus> {
    let image = crate::exec::pe::Image::parse_headers(headers, file_size as usize)
        .map_err(|_| STATUS_INVALID_IMAGE_FORMAT)?;
    let nt = image.nt_headers();
    let optional = &nt.optional_header;
    let (major, minor) = image.subsystem_version();
    Ok(SectionImageInformation {
        transfer_address: image.image_base().wrapping_add(image.entry_rva()),
        zero_bits: 0,
        maximum_stack_size: optional.size_of_stack_reserve,
        committed_stack_size: optional.size_of_stack_commit,
        subsystem_type: image.subsystem() as u32,
        subsystem_minor_version: minor,
        subsystem_major_version: major,
        gp_value: 0,
        image_characteristics: image.characteristics(),
        dll_characteristics: optional.dll_characteristics,
        machine: nt.file_header.machine,
        image_contains_code: (optional.size_of_code != 0) as u8,
        spare1: 0,
        loader_flags: optional.loader_flags,
        reserved: [0; 2],
    })
}

/// NtQuerySection's class and length rules: the class, and its structure's size, which the buffer
/// must hold at least. STATUS_INVALID_INFO_CLASS for another class, STATUS_INFO_LENGTH_MISMATCH for
/// a shorter buffer.
pub fn query_size(class: u32, length: u32) -> Result<(SectionClass, u32), NtStatus> {
    let class = SectionClass::try_from(class)?;
    let size = class.size();
    if length < size {
        return Err(STATUS_INFO_LENGTH_MISMATCH);
    }
    Ok((class, size))
}

/// Whether a handle granted `access` may query its section (SECTION_QUERY, its generic rights
/// mapped): STATUS_ACCESS_DENIED otherwise.
pub fn query_access(access: u32) -> Result<(), NtStatus> {
    if section_access(access) & SECTION_QUERY == 0 {
        return Err(STATUS_ACCESS_DENIED);
    }
    Ok(())
}

#[cfg(target_arch = "x86")]
pub use target::*;

#[cfg(target_arch = "x86")]
mod target {
    use super::*;
    use crate::nt::call::{Handle, NtCall, NtResult, UserAddr, UserPtr};
    use crate::ob;

    /// NtQuerySection(SectionHandle, Class, Information, Length, ResultLength): a section's basic
    /// information (see [`SectionBasicInformation::of`]), or an image section's image information,
    /// read from its image's headers (see [`image_information`]): the segment's header page (see
    /// [`segment_headers`]), inside a critical region. The class and the length are checked first
    /// (see [`query_size`]), then the buffers are probed for writing, then the handle — a section
    /// handle granted SECTION_QUERY (see [`query_access`]) — and last whether a data section is
    /// asked its image information (STATUS_SECTION_NOT_IMAGE). The structure's size goes into
    /// ResultLength.
    pub fn query_section(
        _call: &mut NtCall,
        section: Handle,
        class: u32,
        information: UserAddr,
        length: u32,
        result_length: UserPtr<u32>,
    ) -> NtResult {
        let (class, size) = query_size(class, length)?;
        information.probe(size)?;
        result_length.addr().probe(4)?;
        let (object, access) = section_of(section.raw())?;
        query_access(access)?;
        let record = object.section();
        match class {
            SectionClass::Basic => {
                let kind = if record.segment.is_some() {
                    SectionKind::Image
                } else if record.data.is_some() {
                    SectionKind::File
                } else {
                    SectionKind::PagingFile {
                        reserve: record.reserve,
                    }
                };
                information
                    .cast()
                    .write(SectionBasicInformation::of(kind, record.size))?;
            }
            SectionClass::Image => {
                let segment = record.segment.ok_or(STATUS_SECTION_NOT_IMAGE)?;
                let file_record = ob::locked(|directory| {
                    let file_object = directory
                        .segment(segment)
                        .expect("an image section holds its segment")
                        .file_object;
                    mapped_record(
                        directory
                            .file(file_object)
                            .expect("an image segment holds its file object"),
                    )
                });
                let file = crate::fs::io::file_at(file_record);
                let info = crate::process::threads::critical_region(|| {
                    let (page, length) = segment_headers(segment, &file)?;
                    image_information(&page[..length], file.size)
                })?;
                information.cast().write(info)?;
            }
        }
        result_length.write_optional(size)?;
        Ok(STATUS_SUCCESS)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// SECTION_IMAGE_INFORMATION from an image's headers: the entry point at the preferred base,
    /// the stack sizes, the subsystem and its version, the characteristics and the machine, as
    /// the file's headers hold them; a file the parse refuses is no image.
    #[test]
    fn the_image_information_is_the_headers() {
        let size = EXIT0.len() as u32;
        let info = image_information(&EXIT0[..IMAGE_HEADERS], size).unwrap();
        let image = crate::exec::pe::Image::parse(EXIT0).unwrap();
        let header = |at: usize| u32::from_le_bytes(EXIT0[at..at + 4].try_into().unwrap());
        let optional = header(0x3C) as usize + 24;
        assert_eq!(info.transfer_address, 0x0040_0000 + image.entry_rva());
        assert_eq!(
            (info.maximum_stack_size, info.committed_stack_size),
            (header(optional + 72), header(optional + 76))
        );
        assert_eq!(info.subsystem_type, 3, "a console image");
        assert_eq!(
            (info.subsystem_major_version, info.subsystem_minor_version),
            image.subsystem_version()
        );
        assert_eq!(info.machine, 0x14C);
        assert_eq!(info.image_characteristics, image.characteristics());
        assert_eq!(info.image_contains_code, 1);
        assert_eq!(
            (info.zero_bits, info.gp_value, info.reserved),
            (0, 0, [0, 0])
        );
        let bytes = info.as_bytes();
        assert_eq!(bytes.len(), 0x30);
        assert_eq!(&bytes[0..4], &info.transfer_address.to_le_bytes());
        assert_eq!(
            &bytes[0x14..0x16],
            &info.subsystem_minor_version.to_le_bytes()
        );
        assert_eq!(
            &bytes[0x16..0x18],
            &info.subsystem_major_version.to_le_bytes()
        );
        assert_eq!(&bytes[0x20..0x23], &[0x4C, 0x01, 1]);
        assert_eq!(
            image_information(b"plain text, not an image", 24),
            Err(STATUS_INVALID_IMAGE_FORMAT)
        );
    }

    /// SECTION_BASIC_INFORMATION (memory/query's): no base for any section, an image's
    /// included; an image is SEC_IMAGE | SEC_FILE, a file's data section SEC_FILE, the paging
    /// file's SEC_COMMIT or SEC_RESERVE as created; the size a LARGE_INTEGER.
    #[test]
    fn the_basic_information_names_the_section_kind() {
        let image = SectionBasicInformation::of(SectionKind::Image, 0x3000);
        assert_eq!(
            (
                image.base_address,
                image.allocation_attributes,
                image.maximum_size
            ),
            (0, 0x0180_0000, 0x3000)
        );
        let data = SectionBasicInformation::of(SectionKind::File, 0x1234);
        assert_eq!(
            (data.base_address, data.allocation_attributes),
            (0, 0x0080_0000)
        );
        let commit = SectionBasicInformation::of(SectionKind::PagingFile { reserve: false }, 1);
        assert_eq!(commit.allocation_attributes, 0x0800_0000);
        let reserve = SectionBasicInformation::of(SectionKind::PagingFile { reserve: true }, 1);
        assert_eq!(reserve.allocation_attributes, 0x0400_0000);
        let bytes = image.as_bytes();
        assert_eq!(&bytes[..4], &0u32.to_le_bytes());
        assert_eq!(&bytes[4..8], &(SEC_IMAGE | SEC_FILE).to_le_bytes());
        assert_eq!(&bytes[8..16], &0x3000u64.to_le_bytes());
    }

    /// NtQuerySection's classes and lengths, and its access: SECTION_QUERY, or a generic right
    /// that maps to it.
    #[test]
    fn the_query_rules() {
        assert_eq!(query_size(0, 16), Ok((SectionClass::Basic, 16)));
        assert_eq!(query_size(1, 0x30), Ok((SectionClass::Image, 0x30)));
        assert_eq!(query_size(1, 0x40), Ok((SectionClass::Image, 0x30)));
        assert_eq!(query_size(1, 0x2C), Err(STATUS_INFO_LENGTH_MISMATCH));
        assert_eq!(query_size(2, 0x100), Err(STATUS_INVALID_INFO_CLASS));
        assert_eq!(query_access(SECTION_QUERY), Ok(()));
        assert_eq!(query_access(GENERIC_READ), Ok(()));
        assert_eq!(query_access(crate::ob::SECTION_ALL_ACCESS), Ok(()));
        assert_eq!(query_access(SECTION_MAP_READ), Err(STATUS_ACCESS_DENIED));
        assert_eq!(error(query_access(SECTION_MAP_WRITE)), 5);
    }
}
