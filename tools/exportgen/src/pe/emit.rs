//! Emitting a PE32 image from a link: the export directory, the base relocations, the checksum,
//! and the headers and section table that carry them (shared by [`super::emit`] for the kernel
//! and [`super::driver::emit_driver`] for a driver image, through [`write_image`]).

use std::collections::HashMap;

use super::*;
use crate::bytes::Out;
use crate::{Implementation, Spec};

/// One exported entry point: its name, its ordinal, its RVA.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Exported {
    pub name: String,
    pub ordinal: u16,
    pub rva: u32,
}

/// The exports `spec` gives the image linked as `linked`: each implemented export (a native, the
/// only kind the kernel's spec has), at its ordinal ([`Spec::ordinals`]) and its body's symbol's
/// RVA, in spec order.
pub fn exports(linked: &Linked, spec: &Spec) -> Result<Vec<Exported>, String> {
    let symbols: HashMap<&str, u32> = linked
        .symbols
        .iter()
        .rev()
        .map(|s| (s.name.as_str(), s.rva))
        .collect();
    let mut ordinals = spec.ordinals();
    spec.exports
        .iter()
        .map(|export| {
            if !matches!(export.implementation, Implementation::Native(_)) {
                return Err(format!(
                    "{}: only a native is the image's own entry point",
                    export.name
                ));
            }
            let symbol = format!("{EXPORT_PREFIX}{}", export.body());
            let rva = *symbols
                .get(symbol.as_str())
                .ok_or_else(|| format!("{}: the link defines no {symbol}", export.name))?;
            Ok(Exported {
                name: export.name.clone(),
                ordinal: ordinals.assign(export.ordinal),
                rva,
            })
        })
        .collect()
}

/// The export directory for `exports` of the module `module`, laid out at `rva`: the directory,
/// the address table (one slot per ordinal from the lowest to the highest, a gap's slot zero), the
/// name pointer table in the names' byte order (the loader's binary search relies on it), the
/// ordinal table beside it, then the module's name and the export names.
pub(super) fn export_directory(rva: u32, module: &str, exports: &[Exported]) -> Vec<u8> {
    let base = exports.iter().map(|e| e.ordinal).min().unwrap_or(1) as u32;
    let functions = exports
        .iter()
        .map(|e| e.ordinal as u32 - base + 1)
        .max()
        .unwrap_or(0);
    let mut named: Vec<&Exported> = exports.iter().collect();
    named.sort_by(|a, b| a.name.as_bytes().cmp(b.name.as_bytes()));
    let address_table = rva + EXPORT_DIRECTORY_SIZE as u32;
    let name_pointers = address_table + 4 * functions;
    let ordinal_table = name_pointers + 4 * named.len() as u32;
    let strings = align_up(ordinal_table + 2 * named.len() as u32, 4);

    let mut text = Out(Vec::new());
    let module_name = strings;
    text.bytes(module.as_bytes());
    text.u8(0);
    let mut name_rvas = Vec::new();
    for export in &named {
        name_rvas.push(strings + text.0.len() as u32);
        text.bytes(export.name.as_bytes());
        text.u8(0);
    }

    let mut out = Out(Vec::new());
    out.u32(0); // Characteristics
    out.u32(0); // TimeDateStamp
    out.u16(0); // MajorVersion
    out.u16(0); // MinorVersion
    out.u32(module_name);
    out.u32(base);
    out.u32(functions);
    out.u32(named.len() as u32);
    out.u32(address_table);
    out.u32(name_pointers);
    out.u32(ordinal_table);
    let mut slots = vec![0u32; functions as usize];
    for export in exports {
        slots[(export.ordinal as u32 - base) as usize] = export.rva;
    }
    for slot in slots {
        out.u32(slot);
    }
    for name in name_rvas {
        out.u32(name);
    }
    for export in &named {
        out.u16((export.ordinal as u32 - base) as u16);
    }
    out.align(4);
    out.bytes(&text.0);
    out.0
}

/// The base relocation table for `fixups` (RVAs, ascending): one block per page holding any, its
/// HIGHLOW entries in order, padded with an ABSOLUTE entry to a dword.
pub(super) fn base_relocations(fixups: &[u32]) -> Vec<u8> {
    let mut out = Out(Vec::new());
    let mut rest = fixups;
    while let Some(&first) = rest.first() {
        let page = first & !(ALIGNMENT - 1);
        let count = rest
            .iter()
            .take_while(|&&rva| rva & !(ALIGNMENT - 1) == page)
            .count();
        let padded = count.next_multiple_of(2);
        out.u32(page);
        out.u32(8 + 2 * padded as u32);
        for &rva in &rest[..count] {
            out.u16(REL_BASED_HIGHLOW << 12 | (rva - page) as u16);
        }
        if padded > count {
            out.u16(REL_BASED_ABSOLUTE << 12);
        }
        rest = &rest[count..];
    }
    out.0
}

/// The image checksum of `file`, whose checksum field lies at `field` (counted as zero): its
/// 16-bit little-endian words (an odd last byte the low byte of a last word) summed, each carry
/// out of the low 16 bits folded back in, plus the file's length.
pub fn checksum(file: &[u8], field: usize) -> u32 {
    let mut sum: u32 = 0;
    for (index, pair) in file.chunks(2).enumerate() {
        let at = index * 2;
        let word = if (field..field + 4).contains(&at) {
            0
        } else {
            u16::from_le_bytes([pair[0], pair.get(1).copied().unwrap_or(0)]) as u32
        };
        sum += word;
        sum = (sum & 0xFFFF) + (sum >> 16);
    }
    sum = (sum & 0xFFFF) + (sum >> 16);
    sum.wrapping_add(file.len() as u32)
}

/// One section of an emitted image, as its header describes it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ImageSection {
    pub name: String,
    pub virtual_size: u32,
    pub virtual_address: u32,
    pub raw_size: u32,
    pub raw_offset: u32,
    pub characteristics: u32,
}

/// The PE32 image of the link `linked`, named `module`, exporting what `spec` implements: the
/// link's sections, then `.edata` (the spec's export directory) and `.reloc` (its fixups), with
/// the export and base-relocation data directories set.
pub fn emit(linked: &Linked, spec: &Spec, module: &str) -> Result<Vec<u8>, String> {
    let exported = exports(linked, spec)?;
    let edata_rva = linked.end();
    let edata = export_directory(edata_rva, module, &exported);
    let reloc_rva = align_up(edata_rva + edata.len() as u32, ALIGNMENT);
    let relocations = base_relocations(&linked.fixups);
    let mut extra = vec![(
        ".edata",
        SCN_CNT_INITIALIZED_DATA | SCN_MEM_READ,
        edata_rva,
        edata.len() as u32,
        edata,
    )];
    let mut directories = vec![(DIRECTORY_EXPORT, edata_rva, extra[0].3)];
    if !relocations.is_empty() {
        extra.push((
            ".reloc",
            SCN_CNT_INITIALIZED_DATA | SCN_MEM_DISCARDABLE | SCN_MEM_READ,
            reloc_rva,
            relocations.len() as u32,
            relocations.clone(),
        ));
        directories.push((DIRECTORY_BASERELOC, reloc_rva, relocations.len() as u32));
    }
    let characteristics = if relocations.is_empty() {
        CHARACTERISTICS | FILE_RELOCS_STRIPPED
    } else {
        CHARACTERISTICS
    };
    write_image(linked, characteristics, extra, &directories)
}

/// One section the emitted image carries beyond the link's own: (name, characteristics, RVA, size
/// in memory, contents).
pub(super) type ExtraSection = (&'static str, u32, u32, u32, Vec<u8>);

/// Write the PE32 image of the link `linked`: the link's four sections plus
/// `extra` (the generated sections, after `.bss`), the file-header characteristics
/// `characteristics`, and the data directories `directories` ((index, RVA, size); the others stay
/// zero). The image is a native-subsystem i386 PE32 at the link's base with its entry point.
pub(super) fn write_image(
    linked: &Linked,
    characteristics: u16,
    extra: Vec<ExtraSection>,
    directories: &[(usize, u32, u32)],
) -> Result<Vec<u8>, String> {
    // Every section: (name, characteristics, rva, size in memory, contents; none for .bss).
    let mut sections: Vec<(&str, u32, u32, u32, Option<&[u8]>)> = linked
        .sections
        .iter()
        .map(|s| {
            let contents = (s.kind != SectionKind::Uninitialized).then_some(s.data.as_slice());
            (
                s.name.as_str(),
                s.kind.characteristics(),
                s.rva,
                s.size,
                contents,
            )
        })
        .collect();
    for (name, chars, rva, size, contents) in &extra {
        sections.push((name, *chars, *rva, *size, Some(contents)));
    }
    let size_of_image = {
        let (_, _, rva, size, _) = sections.last().unwrap();
        align_up(rva + size, ALIGNMENT)
    };

    // The file: the headers' page, then each initialized section's contents, page-aligned.
    let mut rows = Vec::new();
    let mut body = Out(Vec::new());
    let (mut code, mut initialized, mut uninitialized) = (0, 0, 0);
    for &(name, characteristics, rva, size, contents) in &sections {
        let (raw_offset, raw_size) = match contents {
            Some(contents) => {
                let offset = ALIGNMENT + body.0.len() as u32;
                body.bytes(contents);
                body.align(ALIGNMENT as usize);
                (offset, align_up(contents.len() as u32, ALIGNMENT))
            }
            None => (0, 0),
        };
        if characteristics & SCN_CNT_CODE != 0 {
            code += raw_size;
        } else if characteristics & SCN_CNT_INITIALIZED_DATA != 0 {
            initialized += raw_size;
        } else {
            uninitialized += align_up(size, ALIGNMENT);
        }
        rows.push(ImageSection {
            name: name.to_string(),
            virtual_size: size,
            virtual_address: rva,
            raw_size,
            raw_offset,
            characteristics,
        });
    }

    let lfanew = (DOS_HEADER_SIZE + DOS_PROGRAM.len() + DOS_MESSAGE.len()).next_multiple_of(8);
    let mut headers = Out(Vec::new());
    // IMAGE_DOS_HEADER: the stub is the header and its program, `lfanew` bytes.
    headers.u16(DOS_MAGIC); // e_magic, "MZ"
    headers.u16((lfanew % 512) as u16); // e_cblp: the bytes in the last page
    headers.u16(lfanew.div_ceil(512) as u16); // e_cp: the pages
    headers.u16(0); // e_crlc: no relocations
    headers.u16((DOS_HEADER_SIZE / 16) as u16); // e_cparhdr: the header's paragraphs
    headers.u16(0); // e_minalloc
    headers.u16(0xFFFF); // e_maxalloc
    headers.u16(0); // e_ss
    headers.u16(0x00B8); // e_sp
    headers.u16(0); // e_csum
    headers.u16(0); // e_ip
    headers.u16(0); // e_cs
    headers.u16(DOS_HEADER_SIZE as u16); // e_lfarlc
    headers.u16(0); // e_ovno
    headers.bytes(&[0; 8]); // e_res
    headers.u16(0); // e_oemid
    headers.u16(0); // e_oeminfo
    headers.bytes(&[0; 20]); // e_res2
    headers.u32(lfanew as u32); // e_lfanew
    headers.bytes(&DOS_PROGRAM);
    headers.bytes(DOS_MESSAGE);
    headers.align(8);
    debug_assert_eq!(headers.0.len(), lfanew);
    headers.u32(NT_SIGNATURE); // "PE\0\0"
                               // IMAGE_FILE_HEADER.
    headers.u16(MACHINE_I386);
    headers.u16(rows.len() as u16);
    headers.u32(0); // TimeDateStamp: none, so a build is reproducible
    headers.u32(0); // PointerToSymbolTable
    headers.u32(0); // NumberOfSymbols
    headers.u16(OPTIONAL_HEADER_SIZE as u16);
    headers.u16(characteristics);
    // IMAGE_OPTIONAL_HEADER32.
    let optional = headers.0.len();
    headers.u16(PE32_MAGIC);
    headers.u8(0); // MajorLinkerVersion
    headers.u8(0); // MinorLinkerVersion
    headers.u32(code); // SizeOfCode
    headers.u32(initialized); // SizeOfInitializedData
    headers.u32(uninitialized); // SizeOfUninitializedData
    headers.u32(linked.entry); // AddressOfEntryPoint
    headers.u32(linked.sections[0].rva); // BaseOfCode
    headers.u32(linked.sections[1].rva); // BaseOfData
    headers.u32(linked.image_base); // ImageBase
    headers.u32(ALIGNMENT); // SectionAlignment
    headers.u32(ALIGNMENT); // FileAlignment
    headers.u16(5); // MajorOperatingSystemVersion: Windows 2000's, 5.0
    headers.u16(0); // MinorOperatingSystemVersion
    headers.u16(5); // MajorImageVersion
    headers.u16(0); // MinorImageVersion
    headers.u16(5); // MajorSubsystemVersion
    headers.u16(0); // MinorSubsystemVersion
    headers.u32(0); // Win32VersionValue
    headers.u32(size_of_image); // SizeOfImage
    headers.u32(ALIGNMENT); // SizeOfHeaders
    headers.u32(0); // CheckSum, set below
    headers.u16(SUBSYSTEM_NATIVE); // Subsystem
    headers.u16(0); // DllCharacteristics
                    // The stack and heap reservations: the linker's defaults, 1 MiB reserved and a
                    // page committed, which nothing loading a kernel reads.
    headers.u32(0x0010_0000); // SizeOfStackReserve
    headers.u32(ALIGNMENT); // SizeOfStackCommit
    headers.u32(0x0010_0000); // SizeOfHeapReserve
    headers.u32(ALIGNMENT); // SizeOfHeapCommit
    headers.u32(0); // LoaderFlags
    headers.u32(NUMBER_OF_DIRECTORIES as u32); // NumberOfRvaAndSizes
    for index in 0..NUMBER_OF_DIRECTORIES {
        let (rva, size) = directories
            .iter()
            .find(|(at, _, _)| *at == index)
            .map(|(_, rva, size)| (*rva, *size))
            .unwrap_or((0, 0));
        headers.u32(rva);
        headers.u32(size);
    }
    debug_assert_eq!(headers.0.len() - optional, OPTIONAL_HEADER_SIZE);
    // The section table.
    for row in &rows {
        let mut name = [0u8; 8];
        name[..row.name.len()].copy_from_slice(row.name.as_bytes());
        headers.bytes(&name);
        headers.u32(row.virtual_size);
        headers.u32(row.virtual_address);
        headers.u32(row.raw_size);
        headers.u32(row.raw_offset);
        headers.u32(0); // PointerToRelocations
        headers.u32(0); // PointerToLinenumbers
        headers.u16(0); // NumberOfRelocations
        headers.u16(0); // NumberOfLinenumbers
        headers.u32(row.characteristics);
    }
    if headers.0.len() > ALIGNMENT as usize {
        return Err("the headers outgrow their page".into());
    }
    headers.align(ALIGNMENT as usize);
    headers.bytes(&body.0);
    let mut file = headers.0;
    let field = optional + CHECKSUM_FIELD;
    let sum = checksum(&file, field);
    file[field..field + 4].copy_from_slice(&sum.to_le_bytes());
    Ok(file)
}
