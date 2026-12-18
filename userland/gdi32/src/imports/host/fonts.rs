//! The font calls' stand-ins: one font file, the font objects made, the faces' names.

use super::*;

/// The one font file the stand-ins' volume holds, by the name CreateFileW is given.
pub const FONT_FILE: &str = "f2ktahom.ttf";
/// Its handle while open.
pub const FILE_HANDLE: usize = 0x5C;
/// The first font object's handle: the font kind's bits over a GDI table handle (a slot and
/// its uniqueness), as the kernel hands one out (rtl::gdi's `object_handle`).
pub const FIRST_FONT: usize = object_handle(OBJ_FONT, 0x0100_0100) as usize;

/// The font calls' state: the names searched for, the opens not closed, the file's loads
/// (public and private), the font objects made (their LOGFONTs, by handle less FIRST_FONT),
/// the DC's selected font object, and the characters, glyph and enumeration calls asked about.
#[derive(Default)]
pub struct HostFonts {
    pub opened: std::vec::Vec<std::string::String>,
    pub open: i32,
    pub loads: [u32; 2],
    pub fonts: std::vec::Vec<LogFontW>,
    pub selected: Option<usize>,
    pub characters: std::vec::Vec<u16>,
    pub glyphs: std::vec::Vec<(u32, u32)>,
    pub enumerated: std::vec::Vec<(std::string::String, u8, u32)>,
}

std::thread_local! {
    pub static FONTS: RefCell<HostFonts> = RefCell::new(HostFonts::default());
}

pub(super) fn fonts<R>(f: impl FnOnce(&mut HostFonts) -> R) -> R {
    FONTS.with(|fonts| f(&mut fonts.borrow_mut()))
}

/// The font file's full path, where the stand-ins' search path finds it.
pub const FONT_PATH: &str = "C:\\CORPUS\\f2ktahom.ttf";

/// SearchPathW: the font file along the search path (by its name alone), as `C:\CORPUS`
/// holds it; any other file, and any file in a directory named, is not there
/// (ERROR_FILE_NOT_FOUND). The search is kept as "<directory>|<name>".
pub unsafe extern "system" fn SearchPathW(
    path: *const u16,
    file: *const u16,
    _extension: *const u16,
    length: u32,
    buffer: *mut u16,
    _file_part: *mut *mut u16,
) -> u32 {
    // SAFETY: the caller's NUL-terminated names.
    let directory = (!path.is_null())
        .then(|| String::from_utf16_lossy(unsafe { rtl::cstr::units_until_nul(path) }));
    // SAFETY: as above.
    let name = String::from_utf16_lossy(unsafe { rtl::cstr::units_until_nul(file) });
    fonts(|fonts| {
        let searched = format!("{}|{name}", directory.clone().unwrap_or_default());
        fonts.opened.push(searched)
    });
    if directory.is_some() || name != FONT_FILE {
        LAST_ERROR.with(|error| error.set(2));
        return 0;
    }
    let found: std::vec::Vec<u16> = FONT_PATH.encode_utf16().chain([0]).collect();
    if (length as usize) < found.len() {
        return found.len() as u32;
    }
    // SAFETY: the caller's buffer of `length` units.
    unsafe { buffer.copy_from_nonoverlapping(found.as_ptr(), found.len()) };
    found.len() as u32 - 1
}

/// RtlDosPathNameToNtPathName_U: `\??\` and the path, in a block of the stand-ins' heap.
pub unsafe extern "system" fn RtlDosPathNameToNtPathName_U(
    dos: *const u16,
    nt: *mut super::UnicodeString,
    _file_part: *mut *mut u16,
    _relative: *mut u8,
) -> u8 {
    // SAFETY: the caller's NUL-terminated path.
    let path = unsafe { rtl::cstr::units_until_nul(dos) };
    let units: std::vec::Vec<u16> = "\\??\\"
        .encode_utf16()
        .chain(path.iter().copied())
        .collect();
    // SAFETY: a plain allocation.
    let buffer = unsafe { RtlAllocateHeap(0, 0, 2 * units.len()) }.cast::<u16>();
    // SAFETY: a fresh block of the stand-ins' heap, as large as the units.
    unsafe { buffer.copy_from_nonoverlapping(units.as_ptr(), units.len()) };
    let length = 2 * units.len() as u16;
    let name = super::UnicodeString {
        length,
        maximum_length: length,
        buffer,
    };
    // SAFETY: the caller's UNICODE_STRING.
    unsafe { nt.write(name) };
    1
}

/// NtOpenFile: the font file's NT path opens (its handle FILE_HANDLE), any other is
/// STATUS_OBJECT_NAME_NOT_FOUND.
pub unsafe extern "system" fn NtOpenFile(
    handle: *mut u32,
    _access: u32,
    attributes: *const super::ObjectAttributes,
    _io_status: *mut rtl::nt::IoStatusBlock<u32>,
    _share: u32,
    _options: u32,
) -> u32 {
    // SAFETY: the caller's attributes and name.
    let name = unsafe { &*attributes }.object_name;
    // SAFETY: as above.
    let name = unsafe { name.read() };
    // SAFETY: as above.
    let name = unsafe { items(name.buffer, name.length as usize / 2) };
    let name = String::from_utf16_lossy(name);
    if name != format!("\\??\\{FONT_PATH}") {
        return 0xC000_0034;
    }
    fonts(|fonts| fonts.open += 1);
    answer(handle, FILE_HANDLE as u32)
}

pub unsafe extern "system" fn NtClose(handle: u32) -> u32 {
    assert_eq!(handle as usize, FILE_HANDLE);
    fonts(|fonts| fonts.open -= 1);
    0
}

/// GetSystemWindowsDirectoryW: `C:\WINNT`.
pub unsafe extern "system" fn GetSystemWindowsDirectoryW(buffer: *mut u16, size: u32) -> u32 {
    let root: std::vec::Vec<u16> = "C:\\WINNT".encode_utf16().collect();
    if size as usize <= root.len() {
        return root.len() as u32 + 1;
    }
    // SAFETY: the caller's buffer of `size` units.
    unsafe { buffer.copy_from_nonoverlapping(root.as_ptr(), root.len()) };
    // SAFETY: as above.
    unsafe { buffer.wrapping_add(root.len()).write(0) };
    root.len() as u32
}

fn load_slot(flags: u32) -> usize {
    (flags & 0x10 != 0) as usize
}

pub unsafe extern "system" fn NtGdiAddFontResourceW(
    file: usize,
    flags: u32,
    faces: *mut u32,
) -> u32 {
    served();
    assert_eq!(file, FILE_HANDLE);
    fonts(|fonts| fonts.loads[load_slot(flags)] += 1);
    answer(faces, 1)
}

pub unsafe extern "system" fn NtGdiRemoveFontResourceW(
    file: usize,
    flags: u32,
    removed: *mut u32,
) -> u32 {
    served();
    assert_eq!(file, FILE_HANDLE);
    let was = fonts(|fonts| {
        let loads = &mut fonts.loads[load_slot(flags)];
        let was = *loads > 0;
        *loads = loads.saturating_sub(1);
        was
    });
    answer(removed, was as u32)
}

pub unsafe extern "system" fn NtGdiHfontCreate(log_font: *const LogFontW, font: *mut u32) -> u32 {
    served();
    // SAFETY: the tests' or the DLL's own LOGFONTW.
    let log_font = unsafe { log_font.read() };
    let handle = fonts(|fonts| {
        fonts.fonts.push(log_font);
        FIRST_FONT + 4 * (fonts.fonts.len() - 1)
    });
    answer(font, handle as u32)
}

/// The LOGFONT of the font object `handle`.
pub fn font_object(handle: usize) -> Option<LogFontW> {
    let index = handle.checked_sub(FIRST_FONT)? / 4;
    fonts(|fonts| fonts.fonts.get(index).copied())
}

pub unsafe extern "system" fn NtGdiExtGetObjectW(
    object: usize,
    count: u32,
    buffer: *mut u8,
    size: *mut u32,
) -> u32 {
    served();
    let color = BRUSHES.with(|brushes| {
        let brushes = brushes.borrow();
        brushes
            .iter()
            .find(|&&(brush, _)| brush as usize == object)
            .map(|&(_, color)| color)
    });
    let log_brush;
    let log_font;
    let log_pen;
    // `whole`: a brush's LOGBRUSH answers whole for any count but none, its first `count` bytes
    // copied; a font's LOGFONTW and a pen's LOGPEN answer their first `count` bytes, their number.
    let (bytes, whole): (&[u8], bool) = if let Some(color) = color {
        // The kernel's rule: a solid brush's LOGBRUSH.
        log_brush = rtl::dib::LogBrush {
            style: rtl::dib::BS_SOLID,
            color,
            hatch: 0,
        };
        (rtl::pod::Pod::as_bytes(&log_brush), true)
    } else if let Some(font) = font_object(object) {
        log_font = font;
        (rtl::pod::Pod::as_bytes(&log_font), false)
    } else if object_kind(object as u32).is_some_and(|kind| kind == OBJ_PEN)
        && rtl::gdi::stock_object(object as u32).is_none()
    {
        // A pen's LOGPEN: solid, one pixel, black.
        log_pen = rtl::gdi::LogPen {
            style: 0,
            width: Point { x: 1, y: 0 },
            color: 0,
        };
        (rtl::pod::Pod::as_bytes(&log_pen), false)
    } else {
        return STATUS_INVALID_HANDLE;
    };
    if buffer.is_null() {
        return answer(size, bytes.len() as u32);
    }
    let copied = bytes.len().min(count as usize);
    let answered = if whole && count != 0 {
        bytes.len() as u32
    } else {
        copied as u32
    };
    if copied != 0 {
        // SAFETY: the caller's buffer of `count` bytes.
        unsafe { buffer.copy_from_nonoverlapping(bytes.as_ptr(), copied) };
    }
    answer(size, answered)
}

/// The face name the DC's font answers: the selected font object's face name, else "System".
fn face_name() -> std::vec::Vec<u16> {
    let selected = fonts(|fonts| fonts.selected);
    match selected.and_then(font_object) {
        Some(log_font) => log_font.face().to_vec(),
        None => "System".encode_utf16().collect(),
    }
}

pub unsafe extern "system" fn NtGdiGetTextFaceW(
    dc: usize,
    count: u32,
    buffer: *mut u16,
    length: *mut u32,
) -> u32 {
    with_dc(dc, |_| {
        let mut name = face_name();
        name.push(0);
        let written = if buffer.is_null() {
            name.len()
        } else {
            let length = name.len().min(count as usize);
            if length > 0 {
                name[length - 1] = 0;
                // SAFETY: the caller's buffer of `count` units.
                unsafe { buffer.copy_from_nonoverlapping(name.as_ptr(), length) };
            }
            length
        };
        answer(length, written as u32)
    })
}

/// The outline metrics the stand-in answers: OUTLINETEXTMETRICW with a few numbers set, and
/// the names "Family", "Face", "Style" and "Full name".
pub fn outline_metric() -> std::vec::Vec<u8> {
    let mut metric = OutlineTextMetricW {
        text_metrics: TextMetricW {
            height: 13,
            first_char: 0x20,
            last_char: 0xFEFC,
            default_char: 0x1F,
            break_char: 0x20,
            pitch_and_family: 0x27,
            ..TextMetricW::default()
        },
        panose: [2, 11, 6, 4, 3, 5, 4, 4, 2, 4],
        ..OutlineTextMetricW::default()
    };
    metric.fields.em_square = 2048;
    metric.fields.ascent = 8;
    let mut strings = std::vec::Vec::new();
    let mut offsets = [0u32; 4];
    for (offset, name) in offsets
        .iter_mut()
        .zip(["Family", "Face", "Style", "Full name"])
    {
        *offset = (216 + strings.len()) as u32;
        for unit in name.encode_utf16().chain([0]) {
            strings.extend_from_slice(&unit.to_le_bytes());
        }
    }
    [
        metric.fields.family_name,
        metric.fields.face_name,
        metric.fields.style_name,
        metric.fields.full_name,
    ] = offsets;
    metric.size = (216 + strings.len()) as u32;
    let mut bytes = rtl::pod::Pod::as_bytes(&metric).to_vec();
    bytes.extend(strings);
    bytes
}

pub unsafe extern "system" fn NtGdiGetOutlineTextMetricsInternalW(
    dc: usize,
    size: u32,
    buffer: *mut u8,
    needed: *mut u32,
) -> u32 {
    with_dc(dc, |_| {
        let bytes = outline_metric();
        if buffer.is_null() || size == 0 {
            return answer(needed, bytes.len() as u32);
        }
        let length = bytes.len().min(size as usize);
        // SAFETY: the caller's buffer of `size` bytes.
        unsafe { buffer.copy_from_nonoverlapping(bytes.as_ptr(), length) };
        answer(needed, length as u32)
    })
}

/// The characters a widths call names: from `first`, or the caller's.
fn characters(first: u32, count: u32, characters: *const u16) -> std::vec::Vec<u16> {
    let units = if characters.is_null() {
        (first..first + count).map(|unit| unit as u16).collect()
    } else {
        // SAFETY: the caller's `count` units.
        unsafe { items(characters, count as usize) }.to_vec()
    };
    fonts(|fonts| fonts.characters.extend(&units));
    units
}

/// Each character's width: its code's last decimal digit, plus one.
pub fn width_of(unit: u16) -> i32 {
    (unit % 10) as i32 + 1
}

pub unsafe extern "system" fn NtGdiGetCharWidthW(
    dc: usize,
    first: u32,
    count: u32,
    units: *const u16,
    widths: *mut i32,
) -> u32 {
    with_dc(dc, |_| {
        for (index, unit) in characters(first, count, units).into_iter().enumerate() {
            // SAFETY: the caller's `count` widths.
            unsafe { widths.wrapping_add(index).write(width_of(unit)) };
        }
        0
    })
}

pub unsafe extern "system" fn NtGdiGetCharABCWidthsW(
    dc: usize,
    first: u32,
    count: u32,
    units: *const u16,
    abc: *mut Abc,
) -> u32 {
    with_dc(dc, |_| {
        for (index, unit) in characters(first, count, units).into_iter().enumerate() {
            let spacing = Abc {
                a: 1,
                b: width_of(unit) as u32,
                c: -1,
            };
            // SAFETY: the caller's `count` ABCs.
            unsafe { abc.wrapping_add(index).write(spacing) };
        }
        0
    })
}

pub unsafe extern "system" fn NtGdiGetFontData(
    dc: usize,
    _table: u32,
    offset: u32,
    buffer: *mut u8,
    count: u32,
    out: *mut u32,
) -> u32 {
    with_dc(dc, |_| {
        if offset >= 54 {
            return answer(out, GDI_ERROR);
        }
        if buffer.is_null() {
            return answer(out, 54);
        }
        let length = count.min(54 - offset);
        // SAFETY: the caller's buffer of `count` bytes.
        unsafe { buffer.write_bytes(0xAB, length as usize) };
        answer(out, length)
    })
}

pub unsafe extern "system" fn NtGdiGetGlyphOutline(
    dc: usize,
    character: u32,
    format: u32,
    _metrics: *mut u8,
    _size: u32,
    _buffer: *mut u8,
    out: *mut u32,
) -> u32 {
    with_dc(dc, |_| {
        fonts(|fonts| fonts.glyphs.push((character, format)));
        answer(out, 32)
    })
}

/// The enumeration: two character sets of "F2K Tahoma" (one for the families'
/// enumeration), none of another face.
pub unsafe extern "system" fn NtGdiEnumFontChunk(
    dc: usize,
    face: *const u16,
    char_set: u32,
    flags: u32,
    index: u32,
    record: *mut FontEnumRecord,
) -> u32 {
    with_dc(dc, |_| {
        // SAFETY: the DLL's own face name.
        let name = (!face.is_null())
            .then(|| String::from_utf16_lossy(unsafe { rtl::cstr::units_until_nul(face) }))
            .unwrap_or_default();
        if index == 0 {
            fonts(|fonts| fonts.enumerated.push((name.clone(), char_set as u8, flags)));
        }
        let count = if !name.is_empty() && name != "F2K Tahoma" {
            0
        } else if flags & 1 != 0 {
            1
        } else {
            2
        };
        if index >= count {
            return rtl::status::STATUS_NO_MORE_ENTRIES;
        }
        let mut entry: FontEnumRecord = rtl::pod::Pod::zeroed();
        let set = [0u8, 204][index as usize];
        entry.log_font.log_font.height = 39;
        entry.log_font.log_font.char_set = set;
        for (unit, value) in entry
            .log_font
            .log_font
            .face_name
            .iter_mut()
            .zip("F2K Tahoma".encode_utf16())
        {
            *unit = value;
        }
        for (unit, value) in entry
            .log_font
            .full_name
            .iter_mut()
            .zip("F2K Tahoma".encode_utf16())
        {
            *unit = value;
        }
        for (unit, value) in entry
            .log_font
            .style
            .iter_mut()
            .zip("Regular".encode_utf16())
        {
            *unit = value;
        }
        let script = ["Western", "Cyrillic"][index as usize];
        for (unit, value) in entry.log_font.script.iter_mut().zip(script.encode_utf16()) {
            *unit = value;
        }
        entry.metric.metric.text_metric = TextMetricW {
            height: 39,
            first_char: 0x20,
            last_char: 0xFEFC,
            default_char: 0x1F,
            break_char: 0x20,
            pitch_and_family: 0x27,
            char_set: set,
            ..TextMetricW::default()
        };
        entry.metric.metric.size_em = 2048;
        entry.font_type = TRUETYPE_FONTTYPE;
        // SAFETY: the DLL's own record.
        unsafe { record.write(entry) };
        0
    })
}
