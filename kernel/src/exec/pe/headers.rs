//! The headers' parse: the DOS and NT headers, read whole and checked, then the section table's
//! rows, which must tile the image from the header region's end; the view an [`Image`] keeps of
//! them, and what it answers about them.

use core::mem::{offset_of, size_of};

#[cfg(test)]
use rtl::image::data_directory;
use rtl::image::{
    ImageDataDirectory,
    ImageDosHeader,
    ImageNtHeaders32,
    ImageOptionalHeader32,
    ImageSectionHeader,
    DOS_MAGIC,
    FILE_DLL,
    MACHINE_I386,
    NT_SIGNATURE,
    NUMBER_OF_DIRECTORIES,
    PE32_MAGIC,
    SCN_MEM_EXECUTE,
    SCN_MEM_READ,
    SCN_MEM_WRITE,
};
use rtl::pod::Pod;

use super::identity::check_identity;
use super::{fits, read_struct, round_up, span, Image, Protection, Reject, Section, MAX_SECTIONS};

impl From<ImageSectionHeader> for Section {
    fn from(row: ImageSectionHeader) -> Section {
        Section {
            name: row.name,
            virtual_size: row.virtual_size,
            virtual_address: row.virtual_address,
            raw_size: row.size_of_raw_data,
            raw_offset: if row.size_of_raw_data == 0 {
                0
            } else {
                row.pointer_to_raw_data
            },
            characteristics: row.characteristics,
        }
    }
}

impl Section {
    /// The section name; an 8-byte name has no terminator, by format.
    #[cfg(test)]
    pub fn name_str(&self) -> &str {
        let len = self.name.iter().position(|&b| b == 0).unwrap_or(8);
        core::str::from_utf8(&self.name[..len]).unwrap_or_else(|_| {
            panic!("section name is not valid UTF-8");
        })
    }

    /// The size that counts for mapping: the virtual size, or the raw size when the virtual size is
    /// zero.
    pub(super) fn effective_vsize(&self) -> u32 {
        if self.virtual_size == 0 {
            self.raw_size
        } else {
            self.virtual_size
        }
    }

    /// The section's footprint in the image, rounded up to the section alignment.
    pub(super) fn extent(&self, section_alignment: u32) -> u64 {
        round_up(self.effective_vsize().max(self.raw_size), section_alignment)
    }

    /// How many raw bytes the mapping copies for this section: the raw data, capped at the
    /// rounded-up virtual size (so never more than the raw size).
    pub(super) fn copy_len(&self, section_alignment: u32) -> u32 {
        let capped = round_up(self.effective_vsize(), section_alignment).min(self.raw_size.into());
        capped as u32
    }

    /// The access this section maps with.
    pub fn protection(&self) -> Protection {
        Protection {
            read: self.characteristics & SCN_MEM_READ != 0,
            write: self.characteristics & SCN_MEM_WRITE != 0,
            execute: self.characteristics & SCN_MEM_EXECUTE != 0,
        }
    }
}

/// The alignment bundle: a nonzero power-of-two file alignment, a multiple of 512 unless it equals
/// the section alignment, which is at least as large.
fn check_alignment(optional: &ImageOptionalHeader32) -> Result<(), Reject> {
    let (file, section) = (optional.file_alignment, optional.section_alignment);
    if file == 0
        || (!file.is_multiple_of(512) && file != section)
        || !file.is_power_of_two()
        || section < file
    {
        return Err(Reject::BadAlignment);
    }
    Ok(())
}

/// The rows of the section table `table`, in order (whole rows only).
fn sections(table: &[u8]) -> impl Iterator<Item = Section> + '_ {
    table
        .as_chunks::<{ size_of::<ImageSectionHeader>() }>()
        .0
        .iter()
        .filter_map(|row| ImageSectionHeader::from_bytes(row))
        .map(Section::from)
}

impl<'a> Image<'a> {
    /// Parse and validate a PE32 executable.
    ///
    /// `Err` means the bytes are not an image this loader accepts, a truncated one included.
    pub fn parse(file: &'a [u8]) -> Result<Image<'a>, Reject> {
        Image::parse_headers(file, file.len())
    }

    /// Parse and validate a PE32 kernel module (a `.sys` image): a native-subsystem or DLL-flagged
    /// image with an entry point (DriverEntry), whose preferred base is a 64 KiB multiple anywhere
    /// (the DDK links drivers at 0x10000) and whose extent ends at or below 4 GiB. The user-space
    /// rules of [`Image::parse`] do not apply — a module maps in the kernel half, at a base the
    /// kernel-side loader picks.
    pub fn parse_kernel_module(file: &'a [u8]) -> Result<Image<'a>, Reject> {
        Image::parse_inner(file, file.len(), true)
    }

    /// Parse and validate a PE32 image from its first bytes, `headers` (the header region at
    /// least: the DOS and NT headers and the section table), the whole file being `file_len`
    /// bytes long: its sections' raw data must lie inside the file, not inside `headers`.
    pub fn parse_headers(headers: &'a [u8], file_len: usize) -> Result<Image<'a>, Reject> {
        Image::parse_inner(headers, file_len, false)
    }

    /// The parse both entry points share; `kernel_module` selects the identity rules (below).
    fn parse_inner(
        headers: &'a [u8],
        file_len: usize,
        kernel_module: bool,
    ) -> Result<Image<'a>, Reject> {
        let dos: ImageDosHeader = read_struct(headers, 0)?;
        if dos.e_magic != DOS_MAGIC {
            return Err(Reject::NotDos);
        }
        // e_lfanew, unsigned: a negative offset lies past any bytes. The NT headers are read whole:
        // bytes that end inside them are a truncated image.
        let at = dos.e_lfanew as u32 as usize;
        let nt: ImageNtHeaders32 = read_struct(headers, at)?;
        if nt.signature != NT_SIGNATURE {
            return Err(Reject::NotPe);
        }
        if nt.file_header.machine != MACHINE_I386 {
            return Err(Reject::WrongMachine);
        }
        let optional = &nt.optional_header;
        if optional.magic != PE32_MAGIC {
            return Err(Reject::NotPe32);
        }
        let directories = optional.number_of_rva_and_sizes as usize;
        if directories > NUMBER_OF_DIRECTORIES {
            return Err(Reject::TooManyDirectories);
        }
        let size_optional = nt.file_header.size_of_optional_header as usize;
        let directories_end = offset_of!(ImageOptionalHeader32, data_directory)
            + directories * size_of::<ImageDataDirectory>();
        if directories_end > size_optional {
            return Err(Reject::OptionalHeaderTooSmall);
        }
        let optional_at = at + offset_of!(ImageNtHeaders32, optional_header);
        fits(headers, optional_at, size_optional)?;

        check_identity(&nt, kernel_module)?;
        check_alignment(optional)?;

        // Section table: it lives inside the header region, which lives inside the image.
        let table_at = optional_at + size_optional;
        let count = nt.file_header.number_of_sections as usize;
        let table = span(headers, table_at, count * size_of::<ImageSectionHeader>())
            .ok_or(Reject::Truncated)?;
        if count > MAX_SECTIONS {
            return Err(Reject::TooManySections);
        }
        let size_of_headers = optional.size_of_headers;
        if table_at + table.len() > size_of_headers as usize {
            return Err(Reject::TableOutsideHeaders);
        }
        if size_of_headers >= optional.size_of_image {
            return Err(Reject::HeadersOutsideImage);
        }
        if size_of_headers as usize > file_len {
            return Err(Reject::Truncated);
        }

        // An image without an import directory is legal: it imports nothing and must end by fault
        // (the fault-containment fixture) — the loader snaps zero imports.
        let image = Image { nt, table };
        image.check_sections(file_len)?;
        Ok(image)
    }

    /// The section table's contracts, against a file of `file_len` bytes: each section's raw data
    /// in the file and inside its extent; the sections tiling the image from the header region's
    /// end, contiguously and in order, up to SizeOfImage; the entry point, when there is one,
    /// inside an executable section.
    fn check_sections(&self, file_len: usize) -> Result<(), Reject> {
        let alignment = self.section_alignment();
        // The header region ends at the first section.
        let mut running_va = round_up(self.size_of_headers(), alignment);
        for section in self.sections() {
            // The raw range must not wrap and must exist in the file.
            match section.raw_offset.checked_add(section.raw_size) {
                Some(end) if end as usize <= file_len => {}
                _ => return Err(Reject::Truncated),
            }
            let extent = section.extent(alignment);
            if extent == 0 {
                return Err(Reject::ZeroExtent);
            }
            if round_up(section.effective_vsize(), alignment) < u64::from(section.raw_size) {
                return Err(Reject::RawBeyondExtent);
            }
            if u64::from(section.virtual_address) != running_va {
                return Err(Reject::SectionDiscontiguous);
            }
            running_va += extent;
        }

        // SizeOfImage is the rounded-up end of the last section.
        let size_of_image = self.size_of_image();
        if !size_of_image.is_multiple_of(alignment) || running_va != u64::from(size_of_image) {
            return Err(Reject::SizeOfImageMismatch);
        }

        let entry = self.entry_rva();
        let entry_covered = entry == 0
            || self.sections().any(|s| {
                let start = u64::from(s.virtual_address);
                (start..start + s.extent(alignment)).contains(&u64::from(entry))
                    && s.protection().execute
            });
        if !entry_covered {
            return Err(Reject::EntryNotExecutable);
        }
        Ok(())
    }

    /// Parse an image that must be a program: a DLL is refused.
    pub fn parse_program(file: &'a [u8]) -> Result<Image<'a>, Reject> {
        let image = Image::parse(file)?;
        if image.is_dll() {
            return Err(Reject::NotAProgram);
        }
        Ok(image)
    }

    /// The image's NT headers, as its file holds them.
    pub fn nt_headers(&self) -> &ImageNtHeaders32 {
        &self.nt
    }

    /// The entry point's RVA (zero for a DLL without one).
    pub fn entry_rva(&self) -> u32 {
        self.nt.optional_header.address_of_entry_point
    }

    /// The preferred base: where the image maps.
    pub fn image_base(&self) -> u32 {
        self.nt.optional_header.image_base
    }

    /// The image's size as mapped (SizeOfImage).
    pub fn size_of_image(&self) -> u32 {
        self.nt.optional_header.size_of_image
    }

    /// The header region's size: the headers the mapping copies verbatim.
    pub fn size_of_headers(&self) -> u32 {
        self.nt.optional_header.size_of_headers
    }

    /// The alignment of the sections in memory.
    pub fn section_alignment(&self) -> u32 {
        self.nt.optional_header.section_alignment
    }

    /// The subsystem the image runs in.
    pub fn subsystem(&self) -> u16 {
        self.nt.optional_header.subsystem
    }

    /// The subsystem version the image was linked for (major, minor).
    pub fn subsystem_version(&self) -> (u16, u16) {
        let optional = &self.nt.optional_header;
        (
            optional.major_subsystem_version,
            optional.minor_subsystem_version,
        )
    }

    /// The file header's characteristics (the DLL flag among them).
    pub fn characteristics(&self) -> u16 {
        self.nt.file_header.characteristics
    }

    /// Whether the image is a DLL (the file header's DLL flag, not the subsystem, decides).
    pub fn is_dll(&self) -> bool {
        self.characteristics() & FILE_DLL != 0
    }

    /// The section table's rows, in order, read from the header bytes.
    pub fn sections(&self) -> impl Iterator<Item = Section> + 'a {
        sections(self.table)
    }

    /// The section's footprint in the image: its sizes rounded up to the section alignment. The
    /// parse bounded every section's by SizeOfImage, so it fits.
    pub fn extent(&self, section: &Section) -> u32 {
        section.extent(self.section_alignment()) as u32
    }

    /// The section table's row `index`.
    #[cfg(test)]
    pub fn section(&self, index: usize) -> Section {
        self.sections()
            .nth(index)
            .unwrap_or_else(|| panic!("the image has no section {index}"))
    }

    #[cfg(test)]
    pub fn num_sections(&self) -> usize {
        self.sections().count()
    }

    /// The section whose raw data backs `rva`, if any. The bound is the raw size: file-mode lookups
    /// can only find bytes that exist in the file.
    #[cfg(test)]
    pub fn section_for_rva(&self, rva: u32) -> Option<usize> {
        self.sections()
            .position(|s| rva >= s.virtual_address && rva < s.virtual_address + s.raw_size)
    }

    /// File-mode RVA to file offset: header-region RVAs resolve directly, others through the
    /// section table.
    #[cfg(test)]
    pub fn rva_to_offset(&self, rva: u32) -> Option<usize> {
        if rva < self.size_of_headers() {
            return Some(rva as usize);
        }
        let s = self.section(self.section_for_rva(rva)?);
        Some((rva - s.virtual_address + s.raw_offset) as usize)
    }

    /// A data directory, if the image has it. A directory whose RVA points outside the image is
    /// malformed bytes, not an absent directory.
    #[cfg(test)]
    pub fn directory(&self, index: usize) -> Option<(u32, u32)> {
        let d = data_directory(&self.nt, index)?;
        assert!(
            d.virtual_address < self.size_of_image(),
            "directory {index} RVA 0x{:x} is outside the image 0x{:x}",
            d.virtual_address,
            self.size_of_image()
        );
        Some((d.virtual_address, d.size))
    }

    /// The footprint in the image of section `index`.
    #[cfg(test)]
    pub fn section_extent(&self, index: usize) -> u32 {
        self.extent(&self.section(index))
    }

    /// How many raw bytes the mapping copies for section `index`.
    #[cfg(test)]
    pub fn section_copy_len(&self, index: usize) -> u32 {
        self.section(index).copy_len(self.section_alignment())
    }

    /// The entry point's virtual address.
    pub fn entry_va(&self) -> u32 {
        self.image_base() + self.entry_rva()
    }
}

#[cfg(test)]
mod tests {
    use rtl::image::{DIRECTORY_BASERELOC, DIRECTORY_IAT, DIRECTORY_IMPORT};

    use super::*;
    use crate::exec::pe::testing::*;

    #[test]
    fn fixtures_parse_with_expected_headers() {
        let e = parse_ok(EXIT0);
        assert_eq!(e.entry_rva(), 0x1000);
        assert_eq!(e.image_base(), 0x400000);
        assert_eq!(e.section_alignment(), 0x1000);
        assert_eq!(e.nt_headers().optional_header.file_alignment, 0x1000);
        assert_eq!(e.size_of_image(), 0x3000);
        assert_eq!(e.size_of_headers(), 0x1000);
        assert_eq!(e.subsystem(), 3);
        assert_eq!(e.subsystem_version(), (4, 0), "MSVC 6's link default");
        assert_eq!(e.num_sections(), 2);
        assert_eq!(e.entry_va(), 0x401000);

        let r = parse_ok(RET0);
        assert_eq!(r.entry_rva(), 0x1007);
        assert_eq!(r.image_base(), 0x400000);
        assert_eq!(r.section_alignment(), 0x1000);
        assert_eq!(r.nt_headers().optional_header.file_alignment, 0x1000);
        assert_eq!(r.size_of_image(), 0x6000);
        assert_eq!(r.size_of_headers(), 0x1000);
        assert_eq!(r.subsystem(), 3);
        assert_eq!(r.num_sections(), 3);
        assert_eq!(r.entry_va(), 0x401007);
    }

    #[test]
    fn dos_magic_rejects() {
        for src in [EXIT0, RET0] {
            let bad = patched(src, |b| b[0] = 0x4e);
            assert_eq!(Image::parse(&bad), Err(Reject::NotDos));
        }
    }

    #[test]
    fn lfanew_straddling_eof_is_truncated() {
        let bad = patched(EXIT0, |b| w32(b, 0x3c, (b.len() - 1) as u32));
        assert_eq!(Image::parse(&bad), Err(Reject::Truncated));
    }

    #[test]
    fn lfanew_wrapping_is_truncated() {
        let bad = patched(EXIT0, |b| w32(b, 0x3c, 0xffff_fff0));
        assert_eq!(Image::parse(&bad), Err(Reject::Truncated));
    }

    #[test]
    fn lfanew_without_signature_rejects() {
        // 0x100 is inside the file but in the DOS stub: the offset is readable, the content is not
        // a PE signature. A clean reject, not a bounds panic.
        let bad = patched(EXIT0, |b| w32(b, 0x3c, 0x100));
        assert_eq!(Image::parse(&bad), Err(Reject::NotPe));
    }

    #[test]
    fn pe_signature_rejects() {
        let bad = patched(EXIT0, |b| b[off_nt(b) + 3] = 1);
        assert_eq!(Image::parse(&bad), Err(Reject::NotPe));
    }

    #[test]
    fn non_i386_machine_rejects() {
        let bad = patched(EXIT0, |b| w16(b, off_nt(b) + 4, 0x8664));
        assert_eq!(Image::parse(&bad), Err(Reject::WrongMachine));
    }

    #[test]
    fn pe32plus_rejects() {
        let bad = patched(EXIT0, |b| w16(b, off_opt(b), 0x20b));
        assert_eq!(Image::parse(&bad), Err(Reject::NotPe32));
    }

    #[test]
    fn section_table_offset_is_honored() {
        // The table follows SizeOfOptionalHeader, not a fixed offset: exit0 0x1b8, ret0 0x1c8, each
        // starting with ".text".
        let e = parse_ok(EXIT0);
        assert_eq!(e.section(0).name_str(), ".text");
        assert_eq!(off_table(EXIT0), 0x1b8);
        let r = parse_ok(RET0);
        assert_eq!(r.section(0).name_str(), ".text");
        assert_eq!(off_table(RET0), 0x1c8);
    }

    #[test]
    fn no_sections_rejects() {
        let bad = patched(EXIT0, |b| w16(b, off_nt(b) + 6, 0));
        assert_eq!(Image::parse(&bad), Err(Reject::NoSections));
    }

    #[test]
    fn section_table_beyond_file_is_truncated() {
        let bad = patched(EXIT0, |b| w16(b, off_nt(b) + 6, 0x200));
        assert_eq!(Image::parse(&bad), Err(Reject::Truncated));
    }

    #[test]
    fn section_table_outside_headers_rejects() {
        // 96 sections still fit the file, but not the header region.
        let bad = patched(EXIT0, |b| w16(b, off_nt(b) + 6, 96));
        assert_eq!(Image::parse(&bad), Err(Reject::TableOutsideHeaders));
    }

    #[test]
    fn optional_header_too_small_rejects() {
        // 0xd8 cannot hold the standard fields plus 16 directories.
        let bad = patched(EXIT0, |b| w16(b, off_nt(b) + 20, 0xd8));
        assert_eq!(Image::parse(&bad), Err(Reject::OptionalHeaderTooSmall));
    }

    #[test]
    fn entry_point_outside_image_rejects() {
        let bad = patched(EXIT0, |b| w32(b, off_opt(b) + 16, 0x3000));
        assert_eq!(Image::parse(&bad), Err(Reject::EntryNotExecutable));
    }

    #[test]
    fn bad_alignment_bundle_rejects() {
        let not_pow2 = patched(EXIT0, |b| w32(b, off_opt(b) + 36, 0x801));
        assert_eq!(Image::parse(&not_pow2), Err(Reject::BadAlignment));
        let zero = patched(EXIT0, |b| w32(b, off_opt(b) + 36, 0));
        assert_eq!(Image::parse(&zero), Err(Reject::BadAlignment));
        let small = patched(EXIT0, |b| w32(b, off_opt(b) + 32, 0x200));
        assert_eq!(Image::parse(&small), Err(Reject::BadAlignment));
    }

    #[test]
    fn size_of_image_mismatch_rejects() {
        let shrunk = patched(EXIT0, |b| w32(b, off_opt(b) + 56, 0x2000));
        assert_eq!(Image::parse(&shrunk), Err(Reject::SizeOfImageMismatch));
        let unaligned = patched(EXIT0, |b| w32(b, off_opt(b) + 56, 0x3001));
        assert_eq!(Image::parse(&unaligned), Err(Reject::SizeOfImageMismatch));
    }

    #[test]
    fn headers_region_contract_rejects() {
        let small = patched(EXIT0, |b| w32(b, off_opt(b) + 60, 0x100));
        assert_eq!(Image::parse(&small), Err(Reject::TableOutsideHeaders));
        let huge = patched(EXIT0, |b| w32(b, off_opt(b) + 60, 0x3000));
        assert_eq!(Image::parse(&huge), Err(Reject::HeadersOutsideImage));
    }

    #[test]
    fn section_fields_parse() {
        let e = parse_ok(EXIT0);
        let text = e.section(0);
        assert_eq!(text.name_str(), ".text");
        assert_eq!(text.virtual_size, 0xd);
        assert_eq!(text.virtual_address, 0x1000);
        assert_eq!(text.raw_size, 0x1000);
        assert_eq!(text.raw_offset, 0x1000);
        assert_eq!(text.characteristics, 0x6000_0020);
        let rdata = e.section(1);
        assert_eq!(rdata.name_str(), ".rdata");
        assert_eq!(rdata.virtual_size, 0x54);
        assert_eq!(rdata.virtual_address, 0x2000);
        assert_eq!(rdata.raw_size, 0x1000);
        assert_eq!(rdata.raw_offset, 0x2000);
        assert_eq!(rdata.characteristics, 0x4000_0040);

        let r = parse_ok(RET0);
        let text = r.section(0);
        assert_eq!(text.name_str(), ".text");
        assert_eq!(text.virtual_size, 0x27ce);
        assert_eq!(text.virtual_address, 0x1000);
        assert_eq!(text.raw_size, 0x3000);
        assert_eq!(text.raw_offset, 0x1000);
        assert_eq!(text.characteristics, 0x6000_0020);
        let rdata = r.section(1);
        assert_eq!(rdata.name_str(), ".rdata");
        assert_eq!(rdata.virtual_size, 0x716);
        assert_eq!(rdata.virtual_address, 0x4000);
        assert_eq!(rdata.raw_size, 0x1000);
        assert_eq!(rdata.raw_offset, 0x4000);
        assert_eq!(rdata.characteristics, 0x4000_0040);
        let data = r.section(2);
        assert_eq!(data.name_str(), ".data");
        assert_eq!(data.virtual_size, 0x79c);
        assert_eq!(data.virtual_address, 0x5000);
        assert_eq!(data.raw_size, 0x1000);
        assert_eq!(data.raw_offset, 0x5000);
        assert_eq!(data.characteristics, 0xc000_0040);
    }

    #[test]
    fn eight_byte_section_name_has_no_terminator() {
        let bad = patched(EXIT0, |b| {
            let at = off_sec(b, 0) + S_NAME;
            b[at..at + 8].copy_from_slice(b"longtext");
        });
        let image = parse_ok(&bad);
        assert_eq!(image.section(0).name_str(), "longtext");
    }

    #[test]
    fn section_extents_and_copy_lengths() {
        let e = parse_ok(EXIT0);
        assert_eq!(e.section_extent(0), 0x1000);
        assert_eq!(e.section_copy_len(0), 0x1000);
        assert_eq!(e.section_extent(1), 0x1000);
        assert_eq!(e.section_copy_len(1), 0x1000);

        let r = parse_ok(RET0);
        assert_eq!(r.section_extent(0), 0x3000);
        assert_eq!(r.section_copy_len(0), 0x3000);
        assert_eq!(r.section_extent(1), 0x1000);
        assert_eq!(r.section_copy_len(1), 0x1000);
        assert_eq!(r.section_extent(2), 0x1000);
        assert_eq!(r.section_copy_len(2), 0x1000);
    }

    #[test]
    fn section_order_swap_rejects() {
        let bad = patched(EXIT0, |b| {
            w32(b, off_sec(b, 0) + S_VADDR, 0x2000);
            w32(b, off_sec(b, 1) + S_VADDR, 0x1000);
        });
        assert_eq!(Image::parse(&bad), Err(Reject::SectionDiscontiguous));
    }

    /// The parse from the headers alone, given the file's length: the same image; a file shorter
    /// than its headers or its sections' raw data is truncated.
    #[test]
    fn the_headers_parse_alone() {
        for src in [EXIT0, RET0] {
            assert_eq!(
                Image::parse_headers(&src[..0x1000], src.len()),
                Image::parse(src)
            );
            assert_eq!(
                Image::parse_headers(&src[..0x1000], 0xFFF),
                Err(Reject::Truncated)
            );
        }
        // exit0's last section's raw data ends the file.
        assert_eq!(
            Image::parse_headers(&EXIT0[..0x1000], EXIT0.len() - 1),
            Err(Reject::Truncated)
        );
    }

    #[test]
    fn raw_range_wrap_is_truncated() {
        let bad = patched(EXIT0, |b| {
            w32(b, off_sec(b, 0) + S_RAWOFF, 0xffff_f000);
        });
        assert_eq!(Image::parse(&bad), Err(Reject::Truncated));
    }

    #[test]
    fn raw_data_past_eof_is_truncated() {
        let bad = patched(EXIT0, |b| w32(b, off_sec(b, 1) + S_RAWSIZE, 0x2000));
        assert_eq!(Image::parse(&bad), Err(Reject::Truncated));
    }

    #[test]
    fn raw_data_beyond_extent_rejects() {
        let bad = patched(RET0, |b| w32(b, off_sec(b, 0) + S_VSIZE, 0x2000));
        assert_eq!(Image::parse(&bad), Err(Reject::RawBeyondExtent));
    }

    /// A virtual size whose rounding up would wrap 32 bits is refused as a layout that does not
    /// tile the image, not a panic: the last section's then overruns SizeOfImage, and an earlier
    /// one's leaves the next section discontiguous.
    #[test]
    fn a_virtual_size_near_the_top_rejects() {
        let last = patched(EXIT0, |b| w32(b, off_sec(b, 1) + S_VSIZE, 0xFFFF_F001));
        assert_eq!(Image::parse(&last), Err(Reject::SizeOfImageMismatch));
        let first = patched(EXIT0, |b| w32(b, off_sec(b, 0) + S_VSIZE, u32::MAX));
        assert_eq!(Image::parse(&first), Err(Reject::SectionDiscontiguous));
    }

    #[test]
    fn protections_follow_characteristics() {
        let access = |read, write, execute| Protection {
            read,
            write,
            execute,
        };
        let e = parse_ok(EXIT0);
        assert_eq!(e.section(0).protection(), access(true, false, true));
        assert_eq!(e.section(1).protection(), access(true, false, false));
        let r = parse_ok(RET0);
        assert_eq!(r.section(2).protection(), access(true, true, false));
        let mut shared = e.section(1).protection();
        shared |= r.section(2).protection();
        assert_eq!(shared, access(true, true, false), "a shared page's union");
    }

    #[test]
    fn discardable_bit_does_not_change_the_plan() {
        let bad = patched(EXIT0, |b| {
            let chars = r32(b, off_sec(b, 0) + S_CHARS);
            w32(b, off_sec(b, 0) + S_CHARS, chars | 0x0200_0000);
        });
        let image = parse_ok(&bad);
        assert_eq!(image.section_copy_len(0), 0x1000);
    }

    #[test]
    fn section_lookup_by_rva() {
        let e = parse_ok(EXIT0);
        assert_eq!(e.section_for_rva(0x1000), Some(0));
        assert_eq!(e.section_for_rva(0x2008), Some(1));
        assert_eq!(e.section_for_rva(0x2030), Some(1));
        assert_eq!(e.section_for_rva(0x2fff), Some(1));
        assert_eq!(e.section_for_rva(0x3000), None);

        let r = parse_ok(RET0);
        assert_eq!(r.section_for_rva(0x1007), Some(0));
        assert_eq!(r.section_for_rva(0x43f4), Some(1));
        assert_eq!(r.section_for_rva(0x441c), Some(1));
        assert_eq!(r.section_for_rva(0x4000), Some(1));
        assert_eq!(r.section_for_rva(0x5000), Some(2));
        assert_eq!(r.section_for_rva(0x6000), None);
        assert_eq!(r.section_for_rva(0x5fff), Some(2));
    }

    #[test]
    fn header_region_rvas_resolve_directly() {
        let e = parse_ok(EXIT0);
        assert_eq!(e.rva_to_offset(0x100), Some(0x100));
        // 0xfff is below the first section: no section backs it, but the header region resolves it
        // directly.
        assert_eq!(e.section_for_rva(0xfff), None);
        assert_eq!(e.rva_to_offset(0xfff), Some(0xfff));
    }

    #[test]
    fn section_rvas_resolve_through_the_table() {
        let e = parse_ok(EXIT0);
        assert_eq!(e.rva_to_offset(0x2008), Some(0x2008));
        assert_eq!(e.rva_to_offset(0x2038), Some(0x2038));
        let r = parse_ok(RET0);
        assert_eq!(r.rva_to_offset(0x441c), Some(0x441c));
        assert_eq!(r.rva_to_offset(0x4708), Some(0x4708));
    }

    #[test]
    fn raw_tail_rva_resolves_file_mode() {
        // 0x100d is past .text's virtual size but inside its raw data: the file-mode bound is the
        // raw size.
        let e = parse_ok(EXIT0);
        assert_eq!(e.rva_to_offset(0x100d), Some(0x100d));
    }

    #[test]
    fn zero_tail_rva_has_no_file_backing() {
        let bad = patched(EXIT0, |b| {
            w32(b, off_sec(b, 1) + S_VSIZE, 0x2000);
            w32(b, off_opt(b) + 56, 0x4000);
        });
        let image = parse_ok(&bad);
        // 0x3000 is inside the section extent but past the raw data: valid zero memory in the
        // image, no file backing.
        assert_eq!(image.section_for_rva(0x3000), None);
        assert_eq!(image.rva_to_offset(0x3000), None);
        let mut mapped = vec![0u8; image.size_of_image() as usize];
        image.map_into(&bad, &mut mapped).unwrap();
        assert!(mapped[0x3000..0x4000].iter().all(|&b| b == 0));
    }

    #[test]
    fn directories_parse() {
        let e = parse_ok(EXIT0);
        assert_eq!(e.directory(DIRECTORY_IMPORT), Some((0x2008, 0x28)));
        assert_eq!(e.directory(DIRECTORY_IAT), Some((0x2000, 8)));
        assert_eq!(e.directory(DIRECTORY_BASERELOC), None);
        let r = parse_ok(RET0);
        assert_eq!(r.directory(DIRECTORY_IMPORT), Some((0x43f4, 0x28)));
        assert_eq!(r.directory(DIRECTORY_IAT), Some((0x4000, 0x90)));
        assert_eq!(r.directory(DIRECTORY_BASERELOC), None);
    }

    #[test]
    fn fixtures_have_no_reloc_section() {
        for src in [EXIT0, RET0] {
            let image = parse_ok(src);
            for i in 0..image.num_sections() {
                assert_ne!(image.section(i).name_str(), ".reloc");
            }
        }
    }

    #[test]
    fn directory_count_bounds_lookups() {
        // Twelve directories: the IAT slot (index 12) reads as absent even though its bytes are
        // still in the file.
        let bad = patched(EXIT0, |b| w32(b, off_opt(b) + 92, 12));
        let image = parse_ok(&bad);
        assert_eq!(image.directory(DIRECTORY_IAT), None);
        assert_eq!(image.directory(DIRECTORY_IMPORT), Some((0x2008, 0x28)));
    }

    #[test]
    #[should_panic(expected = "outside the image")]
    fn import_directory_outside_image_panics() {
        let bad = patched(EXIT0, |b| w32(b, off_dir(b, DIRECTORY_IMPORT), 0x5000));
        let image = parse_ok(&bad);
        let _ = image.directory(DIRECTORY_IMPORT);
    }

    #[test]
    fn header_region_directory_resolves_directly() {
        let bad = patched(EXIT0, |b| w32(b, off_dir(b, DIRECTORY_IMPORT), 0x200));
        let image = parse_ok(&bad);
        assert_eq!(image.directory(DIRECTORY_IMPORT), Some((0x200, 0x28)));
        assert_eq!(image.rva_to_offset(0x200), Some(0x200));
    }

    #[test]
    fn unconsumed_directories_are_enumerated_but_not_interpreted() {
        let bad = patched(EXIT0, |b| {
            w32(b, off_dir(b, 10), 0x2100);
            w32(b, off_dir(b, 10) + 4, 0x40);
        });
        let image = parse_ok(&bad);
        assert_eq!(image.directory(10), Some((0x2100, 0x40)));
    }

    #[test]
    fn file_cut_to_headers_is_truncated() {
        assert_eq!(Image::parse(&EXIT0[..0x1000]), Err(Reject::Truncated));
    }

    #[test]
    fn file_cut_to_dos_header_is_truncated() {
        assert_eq!(Image::parse(&EXIT0[..0x40]), Err(Reject::Truncated));
    }

    #[test]
    fn file_missing_last_raw_byte_is_truncated() {
        assert_eq!(
            Image::parse(&EXIT0[..EXIT0.len() - 1]),
            Err(Reject::Truncated)
        );
    }
}
