//! Reading a PE32 image back: its headers, its section table, its export directory, its import
//! directory (a driver image's), and its base relocations — and [`check`], which holds an
//! emitted image to what it was emitted from.

use super::*;
use crate::bytes::Fields;
use crate::Spec;

/// An import thunk's high bit: the low 16 bits are then the entry point's ordinal.
const ORDINAL_FLAG: u32 = 0x8000_0000;

/// One import of a module: an entry point by name, or by ordinal (the thunk's high bit set).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ImportEntry {
    Name(String),
    Ordinal(u16),
}

/// One module an image imports, with its entries in the thunk arrays' order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Imported {
    pub module: String,
    pub entries: Vec<ImportEntry>,
}

/// An image read back: what its headers say, its export directory, its import directory, its base
/// relocations.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Image {
    pub machine: u16,
    pub characteristics: u16,
    pub image_base: u32,
    pub entry: u32,
    pub section_alignment: u32,
    pub file_alignment: u32,
    pub size_of_image: u32,
    pub size_of_headers: u32,
    pub subsystem: u16,
    pub subsystem_version: (u16, u16),
    pub checksum: u32,
    /// The checksum field's offset in the file.
    pub checksum_field: usize,
    /// The data directories: (RVA, size).
    pub directories: Vec<(u32, u32)>,
    pub sections: Vec<ImageSection>,
    /// The export directory's module name, and its exports, by ordinal.
    pub module: String,
    pub exports: Vec<Exported>,
    /// The import directory's modules and their entries (none for an image that imports nothing).
    pub imports: Vec<Imported>,
    /// The HIGHLOW fixups' RVAs, ascending.
    pub fixups: Vec<u32>,
}

impl Image {
    /// The file offset of `rva`, through the section holding it in the file.
    pub fn offset_of(&self, rva: u32) -> Option<usize> {
        if rva < self.size_of_headers {
            return Some(rva as usize);
        }
        self.sections
            .iter()
            .find(|s| (s.virtual_address..s.virtual_address + s.raw_size).contains(&rva))
            .map(|s| (rva - s.virtual_address + s.raw_offset) as usize)
    }
}

/// Read `file` as a PE32 image.
pub fn read(file: &[u8]) -> Result<Image, String> {
    let mut dos = Fields::at(file, 0, DOS_HEADER_SIZE, "the DOS header")?;
    if dos.u16() != DOS_MAGIC {
        return Err("no MZ signature".into());
    }
    let _stub: [u8; 0x3A] = dos.take();
    let lfanew = dos.u32() as usize;
    // The signature, the file header, and the optional header up to its data directories.
    let fixed = OPTIONAL_HEADER_SIZE - 8 * NUMBER_OF_DIRECTORIES;
    let mut nt = Fields::at(file, lfanew, 4 + FILE_HEADER_SIZE + fixed, "the NT headers")?;
    if nt.u32() != NT_SIGNATURE {
        return Err("no PE signature".into());
    }
    let machine = nt.u16();
    let section_count = nt.u16() as usize;
    let _timestamp = nt.u32();
    let _symbols = nt.u32();
    let _symbol_count = nt.u32();
    let optional_size = nt.u16() as usize;
    let characteristics = nt.u16();
    let optional = lfanew + 4 + FILE_HEADER_SIZE;
    if nt.u16() != PE32_MAGIC {
        return Err("not a PE32 optional header".into());
    }
    let _linker: [u8; 2] = nt.take();
    let _code = nt.u32();
    let _initialized = nt.u32();
    let _uninitialized = nt.u32();
    let entry = nt.u32();
    let _base_of_code = nt.u32();
    let _base_of_data = nt.u32();
    let image_base = nt.u32();
    let section_alignment = nt.u32();
    let file_alignment = nt.u32();
    let _os: [u8; 4] = nt.take();
    let _image_version: [u8; 4] = nt.take();
    let subsystem_version = (nt.u16(), nt.u16());
    let _win32 = nt.u32();
    let size_of_image = nt.u32();
    let size_of_headers = nt.u32();
    let checksum = nt.u32();
    let subsystem = nt.u16();
    let _dll_characteristics = nt.u16();
    let _reservations: [u8; 16] = nt.take();
    let _loader_flags = nt.u32();
    let directory_count = (nt.u32() as usize).min(NUMBER_OF_DIRECTORIES);
    let mut table = Fields::at(
        file,
        optional + fixed,
        8 * directory_count,
        "the data directories",
    )?;
    let directories = (0..directory_count)
        .map(|_| (table.u32(), table.u32()))
        .collect();
    let mut table = Fields::at(
        file,
        optional + optional_size,
        SECTION_HEADER_SIZE * section_count,
        "the section table",
    )?;
    let mut sections = Vec::new();
    for _ in 0..section_count {
        let name: [u8; 8] = table.take();
        let end = name.iter().position(|&b| b == 0).unwrap_or(8);
        let section = ImageSection {
            name: String::from_utf8_lossy(&name[..end]).into_owned(),
            virtual_size: table.u32(),
            virtual_address: table.u32(),
            raw_size: table.u32(),
            raw_offset: table.u32(),
            characteristics: {
                let _rest: [u8; 12] = table.take();
                table.u32()
            },
        };
        sections.push(section);
    }
    let mut image = Image {
        machine,
        characteristics,
        image_base,
        entry,
        section_alignment,
        file_alignment,
        size_of_image,
        size_of_headers,
        subsystem,
        subsystem_version,
        checksum,
        checksum_field: optional + CHECKSUM_FIELD,
        directories,
        sections,
        module: String::new(),
        exports: Vec::new(),
        imports: Vec::new(),
        fixups: Vec::new(),
    };
    let string_at = |image: &Image, rva: u32| -> Result<String, String> {
        let offset = image.offset_of(rva).ok_or("a name outside the file")?;
        let tail = file.get(offset..).ok_or("a name outside the file")?;
        let end = tail
            .iter()
            .position(|&b| b == 0)
            .ok_or("an unterminated name")?;
        Ok(String::from_utf8_lossy(&tail[..end]).into_owned())
    };
    let word_at = |image: &Image, rva: u32| -> Result<u32, String> {
        let offset = image.offset_of(rva).ok_or("a table outside the file")?;
        Ok(u32::from_le_bytes(
            file.get(offset..offset + 4)
                .ok_or("a table outside the file")?
                .try_into()
                .unwrap(),
        ))
    };
    if let Some(&(rva, _)) = image.directories.get(DIRECTORY_EXPORT).filter(|d| d.0 != 0) {
        let offset = image
            .offset_of(rva)
            .ok_or("the export directory lies outside the file")?;
        let mut directory =
            Fields::at(file, offset, EXPORT_DIRECTORY_SIZE, "the export directory")?;
        let _fixed: [u8; 12] = directory.take();
        let name = directory.u32();
        let base = directory.u32();
        let functions = directory.u32();
        let names = directory.u32();
        let address_table = directory.u32();
        let name_pointers = directory.u32();
        let ordinal_table = directory.u32();
        image.module = string_at(&image, name)?;
        let mut exports = Vec::new();
        for index in 0..names {
            let name = string_at(&image, word_at(&image, name_pointers + 4 * index)?)?;
            let slot_offset = image
                .offset_of(ordinal_table + 2 * index)
                .ok_or("the ordinal table lies outside the file")?;
            let slot = u16::from_le_bytes(
                file.get(slot_offset..slot_offset + 2)
                    .ok_or("the ordinal table lies outside the file")?
                    .try_into()
                    .unwrap(),
            ) as u32;
            if slot >= functions {
                return Err(format!(
                    "{name}: its ordinal slot {slot} is past the address table"
                ));
            }
            exports.push(Exported {
                name,
                ordinal: (base + slot) as u16,
                rva: word_at(&image, address_table + 4 * slot)?,
            });
        }
        image.exports = exports;
    }
    // The import directory: each descriptor's module and its entries, the lookup array the
    // original thunk when the descriptor carries one, else the IAT itself.
    if let Some(&(rva, _)) = image.directories.get(DIRECTORY_IMPORT).filter(|d| d.0 != 0) {
        let mut at = 0u32;
        loop {
            let descriptor = rva + at;
            let original = word_at(&image, descriptor)?;
            let name_rva = word_at(&image, descriptor + 12)?;
            let first_thunk = word_at(&image, descriptor + 16)?;
            if name_rva == 0 || first_thunk == 0 {
                break;
            }
            at += 20;
            let module = string_at(&image, name_rva)?;
            let lookup = if original == 0 { first_thunk } else { original };
            let mut entries = Vec::new();
            let mut thunk_at = lookup;
            loop {
                let thunk = word_at(&image, thunk_at)?;
                if thunk == 0 {
                    break;
                }
                thunk_at += 4;
                entries.push(if thunk & ORDINAL_FLAG != 0 {
                    ImportEntry::Ordinal((thunk & 0xFFFF) as u16)
                } else {
                    ImportEntry::Name(string_at(&image, thunk + 2)?)
                });
            }
            image.imports.push(Imported { module, entries });
        }
    }
    if let Some(&(rva, size)) = image
        .directories
        .get(DIRECTORY_BASERELOC)
        .filter(|d| d.0 != 0)
    {
        let mut at = 0;
        while at < size {
            let page = word_at(&image, rva + at)?;
            let block = word_at(&image, rva + at + 4)?;
            if block < 8 || block % 2 != 0 {
                return Err(format!("a base relocation block of {block} bytes"));
            }
            for entry in (8..block).step_by(2) {
                let offset = image
                    .offset_of(rva + at + entry)
                    .ok_or("the base relocations lie outside the file")?;
                let value = u16::from_le_bytes([file[offset], file[offset + 1]]);
                match value >> 12 {
                    REL_BASED_ABSOLUTE => {}
                    REL_BASED_HIGHLOW => image.fixups.push(page + (value & 0xFFF) as u32),
                    other => return Err(format!("base relocation type {other}")),
                }
            }
            at += block;
        }
    }
    Ok(image)
}

/// Hold the emitted image `file` to what it was emitted from (the link `linked`, the spec `spec`,
/// the module name `module`): a PE32 image of a native subsystem at the link's base, with a
/// correct checksum, the link's sections and contents where the link put them, its entry point,
/// the spec's export directory, and the link's fixups. The boot image's build runs it on every
/// Hold the image `file`'s headers and sections to the link `linked` it was emitted from: an
/// i386 native-subsystem image at the link's base with a correct checksum and entry point, its
/// sections where the link put them, with its contents. `what` names the image in the errors
/// ("the emitted image", "the emitted driver image").
pub(super) fn check_link(
    file: &[u8],
    image: &Image,
    linked: &Linked,
    what: &str,
) -> Result<(), String> {
    let expect = |holds: bool, message: &str| {
        if holds {
            Ok(())
        } else {
            Err(format!("{what}: {message}"))
        }
    };
    expect(image.machine == MACHINE_I386, "not an i386 image")?;
    expect(
        image.image_base == linked.image_base,
        "not at the link's base",
    )?;
    expect(image.subsystem == SUBSYSTEM_NATIVE, "not a native image")?;
    expect(
        image.checksum == checksum(file, image.checksum_field),
        "its checksum is wrong",
    )?;
    expect(image.entry == linked.entry, "not the link's entry point")?;
    for section in &linked.sections {
        let found = image
            .sections
            .iter()
            .find(|s| s.name == section.name)
            .ok_or_else(|| format!("{what} has no {}", section.name))?;
        expect(
            found.virtual_address == section.rva && found.virtual_size == section.size,
            &format!("{} is not where the link put it", section.name),
        )?;
        expect(
            found.characteristics == section.kind.characteristics(),
            &format!("{}'s characteristics", section.name),
        )?;
        if section.kind != SectionKind::Uninitialized {
            let start = found.raw_offset as usize;
            expect(
                file.get(start..start + section.data.len()) == Some(&section.data[..]),
                &format!("{}'s contents differ from the link's", section.name),
            )?;
        }
    }
    Ok(())
}

/// image it embeds; the tests on the images they emit.
pub fn check(file: &[u8], linked: &Linked, spec: &Spec, module: &str) -> Result<(), String> {
    let image = read(file)?;
    let expect = |holds: bool, what: &str| {
        if holds {
            Ok(())
        } else {
            Err(format!("the emitted image: {what}"))
        }
    };
    check_link(file, &image, linked, "the emitted image")?;
    let mut expected = exports(linked, spec)?;
    let mut found = image.exports.clone();
    expected.sort();
    found.sort();
    expect(found == expected, "its exports are not the spec's")?;
    expect(
        image.module == module,
        "its export directory names another module",
    )?;
    expect(
        image.fixups == linked.fixups,
        "its base relocations are not the link's",
    )?;
    Ok(())
}
