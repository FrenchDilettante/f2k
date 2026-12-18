//! The loadable driver image, `fastfat.sys`: a PE32 kernel module emitted from a driver crate's
//! ELF link, the one the `.sys` loader maps into the modules region and enters at its
//! `DriverEntry`.
//!
//! A driver's spec (`drivers/<driver>/exports.toml`, read by [`load_driver_spec`]) declares what
//! the image imports — its `.idata`, built here from the spec against the link's import slots —
//! and what it exports — its `.edata`, naming `DriverEntry`. The import slots are the link's
//! `F2K_IAT` array (one dword per import, in the spec's order, zero until the loader snaps the
//! imports); the code's calls reach them by the array's address, so they relocate with the image
//! and the loader writes the resolved addresses into them.
//!
//! The import directory holds one descriptor per module the spec names, its thunk array of
//! hint/name entries, and the module and entry names. A module's imports must be contiguous in
//! the spec's order (the descriptor's IAT is one run of the array). The image is a native-subsystem
//! i386 PE32 at its link's preferred base (the modules region's start, `scripts/driver.x86`),
//! relocations kept, importing what the spec lists and exporting `DriverEntry`.
//!
//! [`emit_driver`] emits the image; [`check_driver`] holds it to the link and the spec.

use std::path::Path;

use super::emit::{base_relocations, export_directory, write_image};
use super::read::check_link;
use super::*;
use crate::bytes::Out;
use crate::toml::{self, Value};
use crate::{is_identifier, string, tables};

/// The symbol the driver link carries its import slots in: the IAT array, one dword per import.
pub const IAT_SYMBOL: &str = "F2K_IAT";

/// One import the driver's spec declares: the module and the entry point's name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DriverImport {
    pub module: String,
    pub name: String,
}

/// The driver's one export: its name and its native body (the `f2k_export_<body>` symbol).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DriverExport {
    pub name: String,
    pub body: String,
}

/// A driver image's spec: its imports (`.idata`) and its export (`.edata`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DriverSpec {
    pub imports: Vec<DriverImport>,
    pub export: DriverExport,
}

/// Read and check the driver spec at `path`.
pub fn load_driver_spec(path: &Path) -> Result<DriverSpec, String> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
    parse_driver_spec(&text).map_err(|e| format!("{}: {e}", path.display()))
}

/// Read and check a driver spec's text: `[[import]]` records (module, name) and the one
/// `[[export]]` record (name, a native body). Import names are unique and identifiers (the IAT's
/// index constants derive from them); the modules group the imports (each module's records must
/// be contiguous, checked again where the directory is built).
pub fn parse_driver_spec(text: &str) -> Result<DriverSpec, String> {
    let root = toml::parse(text).map_err(|e| e.to_string())?;
    if let Some(key) = root.keys().find(|key| !["import", "export"].contains(key)) {
        return Err(format!(
            "unknown top-level key {key:?} (a driver's spec holds [[import]] and [[export]] \
             records)"
        ));
    }
    let mut imports = Vec::new();
    for (index, table) in tables(&root, "import")?.into_iter().enumerate() {
        let context = format!("import #{}", index + 1);
        crate::allow(table, &["module", "name"], &context)?;
        let module = string(table, "module", &context)?;
        let name = string(table, "name", &context)?;
        if !module
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'_')
        {
            return Err(format!(
                "{context}: the module name is a module's, not {module:?}"
            ));
        }
        if !is_identifier(&name) {
            return Err(format!(
                "{context}: the entry point's name must be an identifier"
            ));
        }
        if imports.iter().any(|i: &DriverImport| i.name == name) {
            return Err(format!("{context}: import {name:?} declared twice"));
        }
        imports.push(DriverImport { module, name });
    }
    if imports.is_empty() {
        return Err("a driver image imports at least one entry point".into());
    }
    let export_tables = tables(&root, "export")?;
    if export_tables.len() != 1 {
        return Err(format!(
            "a driver image exports exactly one entry point (DriverEntry), not {}",
            export_tables.len()
        ));
    }
    let table = export_tables[0];
    let context = "export".to_string();
    crate::allow(table, &["name", "impl"], &context)?;
    let name = string(table, "name", &context)?;
    if !is_identifier(&name) {
        return Err(format!("{context}: the name must be an identifier"));
    }
    let body = match table.get("impl") {
        Some(Value::Table(spec)) if spec.entries.len() == 1 => {
            let (kind, value) = &spec.entries[0];
            let Value::String(body) = value else {
                return Err(format!("{context}: impl.{kind} must be a string"));
            };
            if kind != "native" {
                return Err(format!(
                    "{context}: a driver's export is its own code: impl = {{ native = \"<body>\" }}"
                ));
            }
            if !is_identifier(body) {
                return Err(format!(
                    "{context}: the body {body:?} must be an identifier"
                ));
            }
            body.clone()
        }
        _ => {
            return Err(format!(
                "{context}: impl is an inline table with one key: native = \"<body>\""
            ))
        }
    };
    Ok(DriverSpec {
        imports,
        export: DriverExport { name, body },
    })
}

/// The export's RVA: the link's `f2k_export_<body>` symbol.
fn export_rva(linked: &Linked, spec: &DriverSpec) -> Result<u32, String> {
    let symbol = format!("{EXPORT_PREFIX}{}", spec.export.body);
    linked
        .symbols
        .iter()
        .find(|s| s.name == symbol)
        .map(|s| s.rva)
        .ok_or_else(|| format!("{}: the link defines no {symbol}", spec.export.name))
}

/// The IAT's RVA and size: the link's [`IAT_SYMBOL`] array, one dword per import.
fn iat(linked: &Linked, spec: &DriverSpec) -> Result<(u32, u32), String> {
    let symbol = linked
        .symbols
        .iter()
        .find(|s| s.name == IAT_SYMBOL)
        .ok_or_else(|| format!("the link defines no {IAT_SYMBOL} import array"))?;
    let expected = 4 * spec.imports.len() as u32;
    if symbol.size != expected {
        return Err(format!(
            "{IAT_SYMBOL} holds {} bytes, the spec's {} imports take {expected}",
            symbol.size,
            spec.imports.len()
        ));
    }
    Ok((symbol.rva, symbol.size))
}

/// The imports grouped by module, in first-appearance order: each group's spec indices, which
/// must be contiguous (a descriptor's IAT is one run of the array).
fn groups(spec: &DriverSpec) -> Result<Vec<(String, Vec<(usize, &str)>)>, String> {
    let mut groups: Vec<(String, Vec<(usize, &str)>)> = Vec::new();
    for (index, import) in spec.imports.iter().enumerate() {
        match groups
            .iter_mut()
            .find(|(module, _)| *module == import.module)
        {
            Some((_, entries)) => {
                let last = entries.last().expect("a group has entries").0;
                if last + 1 != index {
                    return Err(format!(
                        "the {} imports are not contiguous in the spec (#{index} follows \
                         #{last}): a module's slots are one run of the IAT",
                        import.module
                    ));
                }
                entries.push((index, import.name.as_str()));
            }
            None => groups.push((import.module.clone(), vec![(index, import.name.as_str())])),
        }
    }
    Ok(groups)
}

/// The import directory for the spec's imports, laid out at `rva` in the link `linked`: the
/// descriptors (one per module, zero-terminated), each module's thunk array of hint/name RVAs
/// (zero-terminated), then the hint/name and module name strings. Each descriptor's IAT is the
/// run of the link's [`IAT_SYMBOL`] array its module's imports hold, in spec order.
fn import_directory(rva: u32, linked: &Linked, spec: &DriverSpec) -> Result<Vec<u8>, String> {
    let (iat_rva, _) = iat(linked, spec)?;
    let groups = groups(spec)?;
    // The layout: descriptors, then each module's thunk array, then the strings.
    let descriptors_size = 20 * (groups.len() + 1) as u32;
    let mut thunk_rvas = Vec::new();
    let mut thunks_size = 0u32;
    for (_, entries) in &groups {
        thunk_rvas.push(rva + descriptors_size + thunks_size);
        thunks_size += 4 * (entries.len() + 1) as u32;
    }
    let strings_rva = rva + descriptors_size + thunks_size;
    let mut name_rvas = Vec::new();
    let mut strings_size = 0u32;
    for import in &spec.imports {
        name_rvas.push(strings_rva + strings_size);
        strings_size += 2 + import.name.len() as u32 + 1;
    }
    let mut module_rvas = Vec::new();
    for (module, _) in &groups {
        module_rvas.push(strings_rva + strings_size);
        strings_size += module.len() as u32 + 1;
    }

    let mut out = Out(Vec::new());
    for (at, (_, entries)) in groups.iter().enumerate() {
        let first = entries[0].0 as u32;
        out.u32(thunk_rvas[at]); // OriginalFirstThunk
        out.u32(0); // TimeDateStamp
        out.u32(0); // ForwarderChain
        out.u32(module_rvas[at]); // Name
        out.u32(iat_rva + 4 * first); // FirstThunk: this module's run of the IAT
    }
    out.bytes(&[0; 20]); // the zero descriptor ends the array
    for (_, entries) in &groups {
        for (index, _) in entries {
            out.u32(name_rvas[*index]); // the hint/name RVA (the hint word precedes the name)
        }
        out.u32(0); // the zero thunk ends the array
    }
    for import in &spec.imports {
        out.u16(0); // the hint word, never authoritative
        out.bytes(import.name.as_bytes());
        out.u8(0);
    }
    for (module, _) in &groups {
        out.bytes(module.as_bytes());
        out.u8(0);
    }
    debug_assert_eq!(
        out.0.len() as u32,
        descriptors_size + thunks_size + strings_size
    );
    Ok(out.0)
}

/// The PE32 kernel module of the driver link `linked`, named `module`, importing what `spec`
/// declares (`.idata`) and exporting its `DriverEntry` (`.edata`), relocations kept (`.reloc`).
pub fn emit_driver(linked: &Linked, spec: &DriverSpec, module: &str) -> Result<Vec<u8>, String> {
    let exported = vec![Exported {
        name: spec.export.name.clone(),
        ordinal: 1,
        rva: export_rva(linked, spec)?,
    }];
    let idata_rva = linked.end();
    let idata = import_directory(idata_rva, linked, spec)?;
    let edata_rva = align_up(idata_rva + idata.len() as u32, ALIGNMENT);
    let edata = export_directory(edata_rva, module, &exported);
    let reloc_rva = align_up(edata_rva + edata.len() as u32, ALIGNMENT);
    let relocations = base_relocations(&linked.fixups);
    let mut extra = vec![
        (
            ".idata",
            SCN_CNT_INITIALIZED_DATA | SCN_MEM_READ | SCN_MEM_WRITE,
            idata_rva,
            idata.len() as u32,
            idata,
        ),
        (
            ".edata",
            SCN_CNT_INITIALIZED_DATA | SCN_MEM_READ,
            edata_rva,
            edata.len() as u32,
            edata,
        ),
    ];
    let mut directories = vec![
        (DIRECTORY_IMPORT, idata_rva, extra[0].3),
        (DIRECTORY_EXPORT, edata_rva, extra[1].3),
    ];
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
    write_image(linked, CHARACTERISTICS, extra, &directories)
}

/// Hold the emitted driver image `file` to what it was emitted from (the link `linked`, the spec
/// `spec`, the module name `module`): a native-subsystem PE32 i386 image at the link's base with a
/// correct checksum, the link's sections and contents, its entry point, the spec's export
/// directory naming `DriverEntry`, its import directory exactly the spec's (the IAT runs the
/// descriptors point at), and the link's fixups.
pub fn check_driver(
    file: &[u8],
    linked: &Linked,
    spec: &DriverSpec,
    module: &str,
) -> Result<(), String> {
    let image = read(file)?;
    let expect = |holds: bool, what: &str| {
        if holds {
            Ok(())
        } else {
            Err(format!("the emitted driver image: {what}"))
        }
    };
    check_link(file, &image, linked, "the emitted driver image")?;
    let expected = vec![Exported {
        name: spec.export.name.clone(),
        ordinal: 1,
        rva: export_rva(linked, spec)?,
    }];
    let mut found = image.exports.clone();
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
    // The import directory: the modules and entry names the spec declares, in order, and the
    // directory's bytes exactly what the spec builds (the descriptors, thunk arrays, names and
    // the IAT runs they point at).
    let expected_imports: Vec<Imported> = groups(spec)?
        .into_iter()
        .map(|(module, entries)| Imported {
            module,
            entries: entries
                .into_iter()
                .map(|(_, name)| ImportEntry::Name(name.to_string()))
                .collect(),
        })
        .collect();
    expect(
        image.imports == expected_imports,
        "its imports are not the spec's",
    )?;
    let (idata_rva, idata_size) = image
        .directories
        .get(DIRECTORY_IMPORT)
        .copied()
        .filter(|d| d.0 != 0)
        .ok_or("the emitted image has no import directory")?;
    let expected_idata = import_directory(idata_rva, linked, spec)?;
    expect(
        idata_size == expected_idata.len() as u32,
        "its import directory's size is not the spec's",
    )?;
    let at = image
        .offset_of(idata_rva)
        .ok_or("its import directory lies outside the file")?;
    expect(
        file.get(at..at + idata_size as usize) == Some(&expected_idata[..]),
        "its import directory is not the spec's",
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pe::tests::{linked, BASE};

    /// A driver spec: two ntoskrnl.exe imports then one hal.dll, and the DriverEntry export.
    const SPEC: &str = r#"
[[import]]
module = "ntoskrnl.exe"
name = "IoCreateDevice"

[[import]]
module = "ntoskrnl.exe"
name = "IoRegisterFileSystem"

[[import]]
module = "hal.dll"
name = "HalGetDmaAlignmentRequirement"

[[export]]
name = "DriverEntry"
impl = { native = "DriverEntry" }
"#;

    /// A link with the driver's symbols: the IAT array in .data (three slots) and the export's
    /// body in .text, over the shared test link's sections.
    fn driver_linked() -> Linked {
        let mut linked = linked();
        linked.symbols.push(super::super::LinkedSymbol {
            name: IAT_SYMBOL.into(),
            rva: 0x4000,
            size: 12,
            kind: crate::elf::STT_OBJECT,
        });
        linked.symbols.push(super::super::LinkedSymbol {
            name: format!("{EXPORT_PREFIX}DriverEntry"),
            rva: 0x1300,
            size: 8,
            kind: crate::elf::STT_FUNC,
        });
        linked
    }

    /// The spec reads, and its refusal cases: an unknown key, a bad module, a non-identifier or
    /// duplicate import name, no imports, two exports, a non-native or malformed impl.
    #[test]
    fn the_driver_spec_reads_and_refuses_what_it_cannot_serve() {
        let spec = parse_driver_spec(SPEC).unwrap();
        assert_eq!(spec.imports.len(), 3);
        assert_eq!(spec.imports[0].module, "ntoskrnl.exe");
        assert_eq!(spec.export.name, "DriverEntry");
        assert_eq!(spec.export.body, "DriverEntry");
        for (from, to, message) in [
            ("[[import]]", "[[bogus]]", "unknown top-level key"),
            (
                "module = \"ntoskrnl.exe\"",
                "module = \"nt os\"",
                "module name",
            ),
            (
                "name = \"IoCreateDevice\"",
                "name = \"Io Create\"",
                "identifier",
            ),
            (
                "name = \"IoRegisterFileSystem\"",
                "name = \"IoCreateDevice\"",
                "declared twice",
            ),
            (
                "impl = { native = \"DriverEntry\" }",
                "impl = { forward = \"x.y\" }",
                "native",
            ),
            (
                "impl = { native = \"DriverEntry\" }",
                "impl = 1",
                "inline table",
            ),
        ] {
            let changed = SPEC.replacen(from, to, 1);
            assert_ne!(changed, SPEC, "the change applies: {from:?}");
            let error = parse_driver_spec(&changed).unwrap_err();
            assert!(error.contains(message), "{to}: {error}");
        }
        // No imports at all, and two exports.
        let no_imports = SPEC
            .replacen(
                "[[import]]\nmodule = \"ntoskrnl.exe\"\nname = \"IoCreateDevice\"\n\n",
                "",
                1,
            )
            .replacen(
                "[[import]]\nmodule = \"ntoskrnl.exe\"\nname = \"IoRegisterFileSystem\"\n\n",
                "",
                1,
            )
            .replacen(
                "[[import]]\nmodule = \"hal.dll\"\nname = \"HalGetDmaAlignmentRequirement\"\n\n",
                "",
                1,
            );
        assert!(parse_driver_spec(&no_imports)
            .unwrap_err()
            .contains("at least one"));
        let two =
            format!("{SPEC}\n[[export]]\nname = \"Other\"\nimpl = {{ native = \"Other\" }}\n");
        assert!(parse_driver_spec(&two).unwrap_err().contains("exactly one"));
    }

    /// The import directory: two descriptors (ntoskrnl.exe, hal.dll), each pointing its IAT at
    /// its run of the array (slots 0-1, then slot 2), the thunk arrays' hint/name RVAs, the
    /// names; read back, the spec's modules and entries in order.
    #[test]
    fn the_import_directory_is_the_specs_over_the_iat() {
        let spec = parse_driver_spec(SPEC).unwrap();
        let linked = driver_linked();
        let idata = import_directory(0x9000, &linked, &spec).unwrap();
        // Descriptors at 0x9000: 3 * 20 bytes; thunk arrays at 0x903C (ntoskrnl: 3 * 4, hal:
        // 2 * 4); strings from 0x9050.
        let word = |at: usize| u32::from_le_bytes(idata[at..at + 4].try_into().unwrap());
        let ntoskrnl_name = 0x9050 + (2 + 14 + 1) + (2 + 20 + 1) + (2 + 29 + 1);
        assert_eq!(word(0), 0x903C, "ntoskrnl's original first thunk");
        assert_eq!(word(12), ntoskrnl_name, "its name");
        assert_eq!(word(16), 0x4000, "its IAT: slot 0");
        assert_eq!(word(20), 0x9048, "hal's original first thunk");
        assert_eq!(word(20 + 16), 0x4008, "its IAT: slot 2");
        assert_eq!(word(40), 0, "the zero descriptor");
        assert_eq!(word(0x3C), 0x9050, "thunk 0's hint/name");
        assert_eq!(word(0x40), 0x9050 + 2 + 14 + 1, "thunk 1's hint/name");
        assert_eq!(word(0x44), 0, "ntoskrnl's zero thunk");
        assert_eq!(word(0x48), 0x9050 + 2 + 14 + 1 + 2 + 20 + 1, "hal's thunk");
        assert_eq!(word(0x4C), 0, "hal's zero thunk");
        assert_eq!(&idata[0x52..0x52 + 15], b"IoCreateDevice\0");
        // The whole image emits and checks, and reads back with its imports and its export.
        let file = emit_driver(&linked, &spec, "fastfat.sys").unwrap();
        check_driver(&file, &linked, &spec, "fastfat.sys").unwrap();
        let image = read(&file).unwrap();
        assert_eq!(image.module, "fastfat.sys");
        assert_eq!(
            image.imports,
            [
                Imported {
                    module: "ntoskrnl.exe".into(),
                    entries: vec![
                        ImportEntry::Name("IoCreateDevice".into()),
                        ImportEntry::Name("IoRegisterFileSystem".into())
                    ]
                },
                Imported {
                    module: "hal.dll".into(),
                    entries: vec![ImportEntry::Name("HalGetDmaAlignmentRequirement".into())]
                },
            ]
        );
        assert_eq!(
            image.exports,
            [Exported {
                name: "DriverEntry".into(),
                ordinal: 1,
                rva: 0x1300
            }]
        );
        assert_eq!(image.directories[DIRECTORY_IMPORT].0, 0x9000);
        assert_eq!(image.image_base, BASE);
        // A module's imports scattered in the spec are refused (a descriptor's IAT is one run).
        let mut spec = parse_driver_spec(SPEC).unwrap();
        spec.imports.swap(1, 2);
        assert!(import_directory(0x9000, &linked, &spec)
            .unwrap_err()
            .contains("not contiguous"));
        // An IAT sized for another import count is refused.
        let mut small = driver_linked();
        small.symbols.retain(|s| s.name != IAT_SYMBOL);
        small.symbols.push(super::super::LinkedSymbol {
            name: IAT_SYMBOL.into(),
            rva: 0x4000,
            size: 8,
            kind: crate::elf::STT_OBJECT,
        });
        assert!(
            import_directory(0x9000, &small, &parse_driver_spec(SPEC).unwrap())
                .unwrap_err()
                .contains("imports take")
        );
        // A link without the export's body is refused.
        let mut no_body = driver_linked();
        no_body
            .symbols
            .retain(|s| s.name != format!("{EXPORT_PREFIX}DriverEntry"));
        assert!(
            emit_driver(&no_body, &parse_driver_spec(SPEC).unwrap(), "fastfat.sys")
                .unwrap_err()
                .contains("f2k_export_DriverEntry")
        );
    }
}
