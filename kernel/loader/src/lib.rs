//! The boot loader's work on the kernel's image, apart from the machine: what the loader does to
//! ntoskrnl.exe between the Multiboot loader's hand-off and the kernel's entry, the way Windows
//! 2000's loader readies its kernel. Host-tested; the loader binary (`main.rs`) runs it over
//! physical memory with paging off.
//!
//! The image arrives as its file, at the physical address where it is to run ([`Image::parse`]
//! reads its headers there). [`Image::map_in_place`] turns the file into the mapped image where it
//! lies: each section's contents moved from its file offset up to its RVA (with page alignment for
//! file and sections, only the sections the image keeps past its uninitialized data move), and
//! everything the file does not carry zeroed. [`Image::relocate`] applies the image's base
//! relocations for a load away from its base.
//!
//! Before it writes anything, the loader checks that the Multiboot loader's modules (the test
//! boots' disk image, which the kernel reads in place) lie clear of the memory it writes
//! ([`module_list`], [`module_overlapping`]).

#![cfg_attr(not(test), no_std)]

/// The Multiboot 2 hand-off: the information copied, the image placed.
pub mod multiboot2;

use core::mem::size_of;
use core::ops::Range;

use rtl::image::{
    data_directory,
    nt_headers_offset,
    ImageBaseRelocation,
    ImageDataDirectory,
    ImageNtHeaders32,
    ImageSectionHeader,
    DIRECTORY_BASERELOC,
    MACHINE_I386,
    NT_SIGNATURE,
    PE32_MAGIC,
    REL_BASED_ABSOLUTE,
    REL_BASED_HIGHLOW,
    SUBSYSTEM_NATIVE,
};
use rtl::pod::Pod;

/// Why the loader refuses an image.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refusal {
    /// No MZ header, or no PE32 headers where it points.
    NotPe32,
    /// Not an i386 image of the native subsystem.
    NotKernel,
    /// The headers or a section run past the file, or a section past the image.
    Truncated,
    /// The sections are out of order, overlap, or lie in the file past where they map: the image
    /// cannot be mapped where its file lies.
    Misplaced,
    /// The image does not fit the memory it is to run in.
    TooLarge,
    /// The image must move and has no base relocations.
    NotRelocatable,
    /// A base relocation of a type the loader does not apply, or outside the image.
    BadRelocation,
    /// A Multiboot module lies in memory the loader writes: its own, or the kernel image's.
    ModuleInTheWay,
}

impl Refusal {
    /// What the loader reports.
    pub fn text(self) -> &'static str {
        match self {
            Refusal::NotPe32 => "the kernel image is not a PE32 image",
            Refusal::NotKernel => "the kernel image is not an i386 native image",
            Refusal::Truncated => "the kernel image is truncated",
            Refusal::Misplaced => "the kernel image's sections cannot be mapped in place",
            Refusal::TooLarge => "the kernel image outgrows its memory",
            Refusal::NotRelocatable => "the kernel image must move and has no base relocations",
            Refusal::BadRelocation => "the kernel image has a base relocation the loader refuses",
            Refusal::ModuleInTheWay => {
                "a boot module lies in the loader's or the kernel image's memory"
            }
        }
    }
}

/// The Multiboot information's flag saying its module list is valid.
pub const MULTIBOOT_MODS: u32 = 1 << 3;
/// The bytes of the Multiboot information the loader reads: `flags` through `mods_addr`.
pub const MULTIBOOT_INFO_LEN: usize = 28;
/// The offsets of `flags`, `mods_count` and `mods_addr` in the Multiboot information.
const INFO_FLAGS: usize = 0;
const INFO_MODS_COUNT: usize = 20;
const INFO_MODS_ADDR: usize = 24;
/// A module record's size (`mod_start`, `mod_end`, `string`, reserved).
pub const MODULE_RECORD: usize = 16;
/// The module records the loader checks: a list claiming more is checked this far (a loader's
/// list is a few records).
pub const MODULE_LIMIT: usize = 64;

/// The module list the Multiboot information `info` (its first [`MULTIBOOT_INFO_LEN`] bytes)
/// offers: its physical address and its record count, at most [`MODULE_LIMIT`]. None when its flag
/// is clear.
pub fn module_list(info: &[u8]) -> Option<(u32, usize)> {
    if u32::read_from(info, INFO_FLAGS)? & MULTIBOOT_MODS == 0 {
        return None;
    }
    let count = u32::read_from(info, INFO_MODS_COUNT)? as usize;
    Some((
        u32::read_from(info, INFO_MODS_ADDR)?,
        count.min(MODULE_LIMIT),
    ))
}

/// The first module of the module list `list` (its records' bytes) whose bytes overlap any of
/// `written`, as its physical range. A module holding no bytes overlaps nothing.
pub fn module_overlapping(list: &[u8], written: &[Range<u32>]) -> Option<Range<u32>> {
    list.as_chunks::<MODULE_RECORD>()
        .0
        .iter()
        .filter_map(|record| Some(u32::read_from(record, 0)?..u32::read_from(record, 4)?))
        .find(|module| {
            !module.is_empty()
                && written
                    .iter()
                    .any(|memory| module.start < memory.end && memory.start < module.end)
        })
}

/// A section as the loader places it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Placement {
    /// Where its contents lie in the file, and how many bytes of them the image keeps.
    file_offset: usize,
    contents: usize,
    /// Where it lies in the image, and its extent there (its size in memory, section-aligned).
    rva: usize,
    extent: usize,
}

/// A kernel image's headers, read from its file: what the loader needs to map it and enter it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Image {
    nt: ImageNtHeaders32,
    /// The section table's offset in the file, and its rows.
    sections_at: usize,
    sections: usize,
}

impl Image {
    /// The headers of the image whose file is `file`: a PE32 image for the i386 of the native
    /// subsystem, whose sections lie in the file and in the image, in order and apart, each in the
    /// file at or below where it maps (so it can be mapped where its file lies).
    pub fn parse(file: &[u8]) -> Result<Image, Refusal> {
        let offset = nt_headers_offset(&Pod::from_bytes(file).ok_or(Refusal::Truncated)?)
            .ok_or(Refusal::NotPe32)?;
        let nt: ImageNtHeaders32 = Pod::from_bytes(file.get(offset..).ok_or(Refusal::Truncated)?)
            .ok_or(Refusal::Truncated)?;
        if nt.signature != NT_SIGNATURE || nt.optional_header.magic != PE32_MAGIC {
            return Err(Refusal::NotPe32);
        }
        if nt.file_header.machine != MACHINE_I386
            || nt.optional_header.subsystem != SUBSYSTEM_NATIVE
        {
            return Err(Refusal::NotKernel);
        }
        // The section table follows the optional header, whatever its declared size.
        let sections_at = offset
            + 4
            + size_of::<rtl::image::ImageFileHeader>()
            + nt.file_header.size_of_optional_header as usize;
        let image = Image {
            nt,
            sections_at,
            sections: nt.file_header.number_of_sections as usize,
        };
        let headers = image.size_of_headers();
        let table_end = sections_at + image.sections * size_of::<ImageSectionHeader>();
        if headers > file.len() || table_end > headers {
            return Err(Refusal::Truncated);
        }
        let alignment = nt.optional_header.section_alignment as usize;
        if alignment == 0 || !alignment.is_power_of_two() {
            return Err(Refusal::Misplaced);
        }
        // In order and apart, in the image and in the file; each section's contents in the file
        // at or below where they map.
        let (mut next_rva, mut next_offset) = (headers, 0);
        for index in 0..image.sections {
            let section = image.placement(file, index)?;
            if section.rva < next_rva {
                return Err(Refusal::Misplaced);
            }
            if section.rva + section.extent > image.size_of_image() {
                return Err(Refusal::Truncated);
            }
            if section.contents > 0 {
                if section.file_offset < next_offset.max(headers)
                    || section.file_offset > section.rva
                {
                    return Err(Refusal::Misplaced);
                }
                if section.file_offset + section.contents > file.len() {
                    return Err(Refusal::Truncated);
                }
                next_offset = section.file_offset + section.contents;
            }
            next_rva = section.rva + section.extent;
        }
        Ok(image)
    }

    /// Section `index`'s placement, from its row of the table in `headers` (the image's first
    /// SizeOfHeaders bytes, file or mapped alike).
    fn placement(&self, headers: &[u8], index: usize) -> Result<Placement, Refusal> {
        let at = self.sections_at + index * size_of::<ImageSectionHeader>();
        let row: ImageSectionHeader = Pod::from_bytes(headers.get(at..).ok_or(Refusal::Truncated)?)
            .ok_or(Refusal::Truncated)?;
        let alignment = self.nt.optional_header.section_alignment as usize;
        let extent = (row.virtual_size as usize)
            .checked_next_multiple_of(alignment)
            .ok_or(Refusal::Truncated)?;
        Ok(Placement {
            file_offset: row.pointer_to_raw_data as usize,
            contents: (row.size_of_raw_data as usize).min(extent),
            rva: row.virtual_address as usize,
            extent,
        })
    }

    /// The address the image is linked at (ImageBase).
    pub fn image_base(&self) -> u32 {
        self.nt.optional_header.image_base
    }

    /// Its entry point's RVA (AddressOfEntryPoint).
    pub fn entry(&self) -> u32 {
        self.nt.optional_header.address_of_entry_point
    }

    /// The image's size in memory (SizeOfImage).
    pub fn size_of_image(&self) -> usize {
        self.nt.optional_header.size_of_image as usize
    }

    fn size_of_headers(&self) -> usize {
        self.nt.optional_header.size_of_headers as usize
    }

    /// Turn the image's file into the mapped image where it lies: `image` is the image's memory
    /// ([`Image::size_of_image`] bytes), whose first `file_len` bytes hold the file this image's
    /// headers were parsed from. Each section's contents move from their file offset up to their
    /// RVA, the last section first, so no move overwrites contents still to move (each lies in the
    /// file at or below where it maps, in order: [`Image::parse`]); then every byte of a section
    /// the file does not carry is zeroed. The headers stay where they are.
    pub fn map_in_place(&self, image: &mut [u8], file_len: usize) -> Result<(), Refusal> {
        if image.len() != self.size_of_image() {
            return Err(Refusal::TooLarge);
        }
        if file_len < self.size_of_headers() {
            return Err(Refusal::Truncated);
        }
        for index in (0..self.sections).rev() {
            let section = self.placement(image, index)?;
            if section.contents > 0 && section.file_offset != section.rva {
                let from = section.file_offset..section.file_offset + section.contents;
                image.copy_within(from, section.rva);
            }
        }
        for index in 0..self.sections {
            let section = self.placement(image, index)?;
            image[section.rva + section.contents..section.rva + section.extent].fill(0);
        }
        Ok(())
    }

    /// Apply the mapped image's base relocations for a load `delta` bytes from its base: each
    /// HIGHLOW fixup's dword gets `delta` added (wrapping, as the address arithmetic does).
    /// `image` is the mapped image ([`Image::map_in_place`]).
    pub fn relocate(&self, image: &mut [u8], delta: u32) -> Result<(), Refusal> {
        let ImageDataDirectory {
            virtual_address,
            size,
        } = data_directory(&self.nt, DIRECTORY_BASERELOC).ok_or(Refusal::NotRelocatable)?;
        let (start, end) = (
            virtual_address as usize,
            virtual_address as usize + size as usize,
        );
        if end > image.len() {
            return Err(Refusal::BadRelocation);
        }
        let mut at = start;
        while at < end {
            let block: ImageBaseRelocation =
                Pod::from_bytes(&image[at..end]).ok_or(Refusal::BadRelocation)?;
            let length = block.size_of_block as usize;
            if length < size_of::<ImageBaseRelocation>()
                || !length.is_multiple_of(2)
                || at + length > end
            {
                return Err(Refusal::BadRelocation);
            }
            let page = block.virtual_address as usize;
            for entry in (at + size_of::<ImageBaseRelocation>()..at + length).step_by(2) {
                let entry = u16::read_from(image, entry).ok_or(Refusal::BadRelocation)?;
                match entry >> 12 {
                    REL_BASED_ABSOLUTE => {}
                    REL_BASED_HIGHLOW => {
                        let site = page + (entry & 0xFFF) as usize;
                        let word = image
                            .get_mut(site..site + 4)
                            .ok_or(Refusal::BadRelocation)?;
                        let value = u32::from_le_bytes([word[0], word[1], word[2], word[3]]);
                        word.copy_from_slice(&value.wrapping_add(delta).to_le_bytes());
                    }
                    _ => return Err(Refusal::BadRelocation),
                }
            }
            at += length;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use exportgen::pe::{self, Linked, LinkedSection, LinkedSymbol, SectionKind};

    use super::*;

    /// The Multiboot information's first fields: `flags`, then `mods_count` and `mods_addr`.
    fn info(flags: u32, count: u32, addr: u32) -> Vec<u8> {
        let mut info = vec![0u8; MULTIBOOT_INFO_LEN];
        info[..4].copy_from_slice(&flags.to_le_bytes());
        info[20..24].copy_from_slice(&count.to_le_bytes());
        info[24..28].copy_from_slice(&addr.to_le_bytes());
        info
    }

    /// Module records, each `[start, end)`.
    fn modules(runs: &[Range<u32>]) -> Vec<u8> {
        runs.iter()
            .flat_map(|run| [run.start, run.end, 0x9000, 0])
            .flat_map(u32::to_le_bytes)
            .collect()
    }

    /// The module list is offered only under its flag, its count capped.
    #[test]
    fn the_module_list_needs_its_flag() {
        assert_eq!(module_list(&info(0, 1, 0x9000)), None);
        assert_eq!(
            module_list(&info(MULTIBOOT_MODS | 0x41, 1, 0x9000)),
            Some((0x9000, 1))
        );
        assert_eq!(
            module_list(&info(MULTIBOOT_MODS, u32::MAX, 0x9000)),
            Some((0x9000, MODULE_LIMIT))
        );
        assert_eq!(module_list(&info(MULTIBOOT_MODS, 1, 0x9000)[..24]), None);
    }

    /// A module touching any written run by a byte is in the way; one beside it, or empty, is not.
    #[test]
    fn a_module_in_written_memory_is_found() {
        let written = [0x10_0000..0x12_0000, 0x40_0000..0xCC_5000];
        let clear = modules(&[
            0x12_0000..0x40_0000,
            0xCC_5000..0x4CC_5000,
            0x40_1000..0x40_1000,
        ]);
        assert_eq!(module_overlapping(&clear, &written), None);
        let list = modules(&[0xCC_5000..0x4CC_5000, 0xCC_4FFF..0xCC_6000]);
        assert_eq!(
            module_overlapping(&list, &written),
            Some(0xCC_4FFF..0xCC_6000)
        );
        let list = modules(&[0x11_F000..0x13_0000]);
        assert_eq!(
            module_overlapping(&list, &written),
            Some(0x11_F000..0x13_0000)
        );
        assert_eq!(module_overlapping(&list[..12], &written), None, "partial");
    }

    const BASE: u32 = 0x8040_0000;

    /// A link of the four sections, its code and data holding absolute addresses of the image at
    /// its fixups, then the image exportgen emits from it (the kernel's own spec: nothing
    /// implemented, an empty export directory).
    fn emitted() -> (Linked, Vec<u8>) {
        let mut text: Vec<u8> = (0..0x1800).map(|i| (i * 7) as u8).collect();
        text[0x10..0x14].copy_from_slice(&(BASE + 0x3000).to_le_bytes());
        text[0x1100..0x1104].copy_from_slice(&(BASE + 0x6008).to_le_bytes());
        let mut data = vec![0x44; 0x1004];
        data[0x20..0x24].copy_from_slice(&(BASE + 0x1000).to_le_bytes());
        let linked = Linked {
            image_base: BASE,
            entry: 0x1000,
            sections: vec![
                LinkedSection {
                    name: ".text".into(),
                    kind: SectionKind::Code,
                    rva: 0x1000,
                    size: 0x1800,
                    data: text,
                },
                LinkedSection {
                    name: ".rdata".into(),
                    kind: SectionKind::ReadOnly,
                    rva: 0x3000,
                    size: 0x10,
                    data: vec![0x52; 0x10],
                },
                LinkedSection {
                    name: ".data".into(),
                    kind: SectionKind::Data,
                    rva: 0x4000,
                    size: 0x1004,
                    data,
                },
                LinkedSection {
                    name: ".bss".into(),
                    kind: SectionKind::Uninitialized,
                    rva: 0x6000,
                    size: 0x2800,
                    data: Vec::new(),
                },
            ],
            fixups: vec![0x1010, 0x2100, 0x4020],
            symbols: vec![LinkedSymbol {
                name: "_start".into(),
                rva: 0x1000,
                size: 4,
                kind: exportgen::elf::STT_FUNC,
            }],
        };
        let spec = exportgen::parse_spec("[[export]]\nname = \"KeBugCheckEx\"\n").unwrap();
        let file = pe::emit(&linked, &spec, "ntoskrnl.exe").unwrap();
        (linked, file)
    }

    /// The image's memory as the Multiboot loader leaves it: the file at its start, garbage past
    /// it (the loader zeroes nothing the loader binary does not ask it to).
    fn loaded(file: &[u8], size: usize) -> Vec<u8> {
        let mut memory = vec![0xCC; size];
        memory[..file.len()].copy_from_slice(file);
        memory
    }

    /// Mapped where it lies, the image holds its headers, each section's contents at its RVA, and
    /// zeros wherever the file carries nothing: .bss, the sections' tails, and where the moved
    /// sections' file contents lay. The export directory and base relocations, which follow .bss,
    /// moved up from the file to their RVAs.
    #[test]
    fn the_file_becomes_the_image_where_it_lies() {
        let (linked, file) = emitted();
        let image = Image::parse(&file).unwrap();
        assert_eq!(image.image_base(), BASE);
        assert_eq!(image.entry(), 0x1000);
        let read = pe::read(&file).unwrap();
        assert_eq!(image.size_of_image(), read.size_of_image as usize);
        let mut memory = loaded(&file, image.size_of_image());
        image.map_in_place(&mut memory, file.len()).unwrap();
        assert_eq!(&memory[..0x1000], &file[..0x1000], "the headers stay");
        for section in &linked.sections {
            let at = section.rva as usize;
            let extent = (section.size as usize).next_multiple_of(0x1000);
            if section.kind == SectionKind::Uninitialized {
                assert!(
                    memory[at..at + extent].iter().all(|&b| b == 0),
                    "{}",
                    section.name
                );
            } else {
                assert_eq!(
                    &memory[at..at + section.data.len()],
                    &section.data[..],
                    "{}",
                    section.name
                );
                assert!(memory[at + section.data.len()..at + extent]
                    .iter()
                    .all(|&b| b == 0));
            }
        }
        for moved in &read.sections[4..] {
            let (rva, offset) = (moved.virtual_address as usize, moved.raw_offset as usize);
            assert!(offset < rva, "{} moves up", moved.name);
            let size = moved.virtual_size as usize;
            assert_eq!(
                &memory[rva..rva + size],
                &file[offset..offset + size],
                "{}",
                moved.name
            );
        }
        // Mapped, the image reads back as its file does: its export directory and relocations
        // where the headers say.
        let mapped = Image::parse(&memory).unwrap();
        assert_eq!(mapped, image);
    }

    /// Relocated by a delta, every fixup's dword is moved by it and nothing else changes; by the
    /// opposite delta, the image is back as it was mapped.
    #[test]
    fn relocation_moves_every_fixup_by_the_delta() {
        let (linked, file) = emitted();
        let image = Image::parse(&file).unwrap();
        let mut memory = loaded(&file, image.size_of_image());
        image.map_in_place(&mut memory, file.len()).unwrap();
        let mapped = memory.clone();
        let delta = 0x0010_0000u32.wrapping_neg(); // a load 1 MiB below the base
        image.relocate(&mut memory, delta).unwrap();
        let word = |memory: &[u8], rva: u32| u32::read_from(memory, rva as usize).unwrap();
        for &fixup in &linked.fixups {
            assert_eq!(
                word(&memory, fixup),
                word(&mapped, fixup).wrapping_add(delta)
            );
        }
        assert_eq!(word(&memory, 0x1010), BASE - 0x10_0000 + 0x3000);
        let changed: Vec<usize> = (0..memory.len())
            .filter(|&i| memory[i] != mapped[i])
            .collect();
        assert!(changed.iter().all(|&i| linked
            .fixups
            .iter()
            .any(|&f| (f as usize..f as usize + 4).contains(&i))));
        image.relocate(&mut memory, delta.wrapping_neg()).unwrap();
        assert_eq!(memory, mapped);
    }

    /// What cannot be loaded is refused: not a PE32 image, not a native i386 one, truncated, a
    /// section lying in the file past where it maps, an image larger than its memory, a move
    /// without base relocations.
    #[test]
    fn what_cannot_be_loaded_is_refused() {
        let (linked, file) = emitted();
        let lfanew = u32::from_le_bytes(file[0x3C..0x40].try_into().unwrap()) as usize;
        let mut not_mz = file.clone();
        not_mz[0] = b'N';
        assert_eq!(Image::parse(&not_mz), Err(Refusal::NotPe32));
        let mut not_pe = file.clone();
        not_pe[lfanew] = b'N';
        assert_eq!(Image::parse(&not_pe), Err(Refusal::NotPe32));
        let mut windows = file.clone();
        windows[lfanew + 4 + 20 + 0x44] = 2; // IMAGE_SUBSYSTEM_WINDOWS_GUI
        assert_eq!(Image::parse(&windows), Err(Refusal::NotKernel));
        assert_eq!(Image::parse(&file[..0x800]), Err(Refusal::Truncated));
        assert_eq!(
            Image::parse(&file[..file.len() - 0x1000]),
            Err(Refusal::Truncated)
        );
        // .text's file offset (the first section row's PointerToRawData) past its RVA.
        let row = lfanew + 4 + 20 + 0xE0;
        let mut misplaced = file.clone();
        misplaced[row + 0x14..row + 0x18].copy_from_slice(&0x2000u32.to_le_bytes());
        assert_eq!(Image::parse(&misplaced), Err(Refusal::Misplaced));

        let image = Image::parse(&file).unwrap();
        let mut short = loaded(&file, image.size_of_image() - 0x1000);
        assert_eq!(
            image.map_in_place(&mut short, file.len()),
            Err(Refusal::TooLarge)
        );

        let mut bare = linked.clone();
        bare.fixups.clear();
        let spec = exportgen::parse_spec("").unwrap();
        let stripped = pe::emit(&bare, &spec, "ntoskrnl.exe").unwrap();
        let image = Image::parse(&stripped).unwrap();
        let mut memory = loaded(&stripped, image.size_of_image());
        image.map_in_place(&mut memory, stripped.len()).unwrap();
        assert_eq!(
            image.relocate(&mut memory, 0x1000),
            Err(Refusal::NotRelocatable)
        );
    }

    /// The generator writes the kernel's image with a copy of the format's constants (it cannot
    /// depend on the runtime library, whose build runs it): each is the runtime library's.
    #[test]
    fn the_generator_s_constants_are_the_runtime_library_s() {
        use core::mem::offset_of;

        use rtl::image::{
            self as rtl_image,
            ImageExportDirectory,
            ImageOptionalHeader32,
            ImageSectionHeader,
        };

        assert_eq!(pe::DOS_MAGIC, rtl_image::DOS_MAGIC);
        assert_eq!(pe::NT_SIGNATURE, rtl_image::NT_SIGNATURE);
        assert_eq!(pe::PE32_MAGIC, rtl_image::PE32_MAGIC);
        assert_eq!(pe::MACHINE_I386, rtl_image::MACHINE_I386);
        assert_eq!(pe::SUBSYSTEM_NATIVE, rtl_image::SUBSYSTEM_NATIVE);
        assert_eq!(pe::FILE_RELOCS_STRIPPED, rtl_image::FILE_RELOCS_STRIPPED);
        assert_eq!(pe::FILE_EXECUTABLE_IMAGE, rtl_image::FILE_EXECUTABLE_IMAGE);
        assert_eq!(pe::FILE_32BIT_MACHINE, rtl_image::FILE_32BIT_MACHINE);
        assert_eq!(pe::SCN_CNT_CODE, rtl_image::SCN_CNT_CODE);
        assert_eq!(
            pe::SCN_CNT_INITIALIZED_DATA,
            rtl_image::SCN_CNT_INITIALIZED_DATA
        );
        assert_eq!(
            pe::SCN_CNT_UNINITIALIZED_DATA,
            rtl_image::SCN_CNT_UNINITIALIZED_DATA
        );
        assert_eq!(pe::SCN_MEM_DISCARDABLE, rtl_image::SCN_MEM_DISCARDABLE);
        assert_eq!(pe::SCN_MEM_EXECUTE, rtl_image::SCN_MEM_EXECUTE);
        assert_eq!(pe::SCN_MEM_READ, rtl_image::SCN_MEM_READ);
        assert_eq!(pe::SCN_MEM_WRITE, rtl_image::SCN_MEM_WRITE);
        assert_eq!(pe::DIRECTORY_EXPORT, rtl_image::DIRECTORY_EXPORT);
        assert_eq!(pe::DIRECTORY_BASERELOC, rtl_image::DIRECTORY_BASERELOC);
        assert_eq!(pe::NUMBER_OF_DIRECTORIES, rtl_image::NUMBER_OF_DIRECTORIES);
        assert_eq!(pe::REL_BASED_ABSOLUTE, rtl_image::REL_BASED_ABSOLUTE);
        assert_eq!(pe::REL_BASED_HIGHLOW, rtl_image::REL_BASED_HIGHLOW);
        assert_eq!(pe::DOS_HEADER_SIZE, size_of::<rtl_image::ImageDosHeader>());
        assert_eq!(
            pe::FILE_HEADER_SIZE,
            size_of::<rtl_image::ImageFileHeader>()
        );
        assert_eq!(pe::OPTIONAL_HEADER_SIZE, size_of::<ImageOptionalHeader32>());
        assert_eq!(pe::EXPORT_DIRECTORY_SIZE, size_of::<ImageExportDirectory>());
        assert_eq!(pe::SECTION_HEADER_SIZE, size_of::<ImageSectionHeader>());
        assert_eq!(
            pe::CHECKSUM_FIELD,
            offset_of!(ImageOptionalHeader32, check_sum)
        );
    }
}
