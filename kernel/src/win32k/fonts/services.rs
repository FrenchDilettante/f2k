//! The font services' Nt entry points (mod.rs's notes).

use super::*;

// --- The services --------------------------------------------------------------------------------

/// NtGdiHfontCreate(LogFont, Font): a font object of the caller's LOGFONTW, its handle into `out`.
pub fn hfont_create(call: &mut NtCall, log_font: UserAddr, out: UserPtr<u32>) -> NtResult {
    let log_font = log_font.cast::<LogFontW>().read()?;
    let handle = publish_font(call, FontObject { log_font })?;
    if out.write(handle).is_err() {
        close_font(call, Handle(handle))?;
        return Err(STATUS_ACCESS_VIOLATION);
    }
    Ok(STATUS_SUCCESS)
}

/// NtGdiExtGetObjectW(Object, Count, Buffer, Size): a font's LOGFONTW (see the module notes);
/// STATUS_INVALID_HANDLE for a handle that names no font.
pub fn ext_get_object_w(
    _call: &mut NtCall,
    object: Handle,
    count: u32,
    buffer: UserAddr,
    out: UserPtr<u32>,
) -> NtResult {
    let log_font = font_of(object).ok_or(STATUS_INVALID_HANDLE)?;
    let bytes = log_font.as_bytes();
    let written = if buffer.is_null() {
        bytes.len()
    } else {
        let length = bytes.len().min(count as usize);
        buffer.write(&bytes[..length])?;
        length
    };
    out.write(written as u32)?;
    Ok(STATUS_SUCCESS)
}

/// NtGdiAddFontResourceW(File, Flags, Faces): the open file's face loaded once more for every
/// process, or for the calling one (FR_PRIVATE), the faces it holds into `out`;
/// STATUS_INVALID_IMAGE_FORMAT for a file that is no TrueType font, STATUS_INSUFFICIENT_RESOURCES
/// when the table or the pool is full.
pub fn add_font_resource_w(
    call: &mut NtCall,
    file: Handle,
    flags: u32,
    out: UserPtr<u32>,
) -> NtResult {
    let owner = owner_for(call, flags);
    let faces = load_file(file, owner)?;
    out.write(faces)?;
    Ok(STATUS_SUCCESS)
}

/// NtGdiRemoveFontResourceW(File, Flags, Removed): one load of the open file's face for every
/// process, or for the calling one (FR_PRIVATE), removed; whether there was one into `out` (none
/// is no failure of the service: RemoveFontResource's FALSE leaves the last error).
pub fn remove_font_resource_w(
    call: &mut NtCall,
    file: Handle,
    flags: u32,
    out: UserPtr<u32>,
) -> NtResult {
    let owner = owner_for(call, flags);
    let identity = file_identity(file)?;
    let removed = with_table(|table| table.remove(identity, owner)).unwrap_or(false);
    out.write(removed as u32)?;
    Ok(STATUS_SUCCESS)
}

/// NtGdiGetTextFaceW(Dc, Count, Buffer, Length): see the module notes.
pub fn get_text_face_w(
    call: &mut NtCall,
    dc: Handle,
    count: u32,
    buffer: UserAddr,
    out: UserPtr<u32>,
) -> NtResult {
    let realization = realize(call, dc)?;
    let name = realization.name();
    let units = name.units();
    let written = if buffer.is_null() {
        units.len() + 1
    } else if count == 0 {
        0
    } else {
        let length = (count as usize).min(units.len() + 1);
        let mut terminated = name.padded();
        terminated[length - 1] = 0;
        buffer.write(&terminated.as_bytes()[..2 * length])?;
        length
    };
    out.write(written as u32)?;
    Ok(STATUS_SUCCESS)
}

/// NtGdiGetOutlineTextMetricsInternalW(Dc, Size, Buffer, Needed): see the module notes; at most
/// `size` bytes are written, the bytes written answered (the whole size for a null buffer).
pub fn get_outline_text_metrics_internal_w(
    call: &mut NtCall,
    dc: Handle,
    size: u32,
    buffer: UserAddr,
    out: UserPtr<u32>,
) -> NtResult {
    let (key, char_set) = match realize(call, dc)? {
        Realization::TrueType { key, char_set, .. } if !key.raster => (key, char_set),
        // The built-in font and a raster-style face have no outlines.
        _ => {
            out.write(0)?;
            return Ok(STATUS_SUCCESS);
        }
    };
    let (metric, names) = with_table(|table| outline_metric(table, key, char_set))
        .flatten()
        .ok_or(STATUS_INVALID_HANDLE)?;
    if buffer.is_null() || size == 0 {
        out.write(metric.size)?;
        return Ok(STATUS_SUCCESS);
    }
    let limit = size.min(metric.size) as usize;
    let head = metric.as_bytes();
    buffer.write(&head[..head.len().min(limit)])?;
    let mut at = head.len();
    for name in &names {
        let mut units = name.padded();
        units[name.units().len()] = 0;
        let bytes = &units.as_bytes()[..2 * (name.units().len() + 1)];
        if at < limit {
            let length = bytes.len().min(limit - at);
            buffer.offset(at as u32).write(&bytes[..length])?;
        }
        at += bytes.len();
    }
    out.write(limit as u32)?;
    Ok(STATUS_SUCCESS)
}

/// NtGdiGetCharWidthW(Dc, First, Count, Characters, Widths): see the module notes.
pub fn get_char_width_w(
    call: &mut NtCall,
    dc: Handle,
    first: u32,
    count: u32,
    characters: UserAddr,
    widths: UserAddr,
) -> NtResult {
    let realization = realize(call, dc)?;
    let mut buffer = [0u16; CHUNK];
    let mut answers = [0i32; CHUNK];
    let mut done = 0usize;
    while done < count as usize {
        let length = (count as usize - done).min(CHUNK);
        let units = characters_at(characters, first, done, &mut buffer[..length])?;
        match realization {
            Realization::BuiltIn { .. } => answers.fill(super::super::font::WIDTH),
            Realization::TrueType { key, .. } => {
                with_table(|table| {
                    let mut glyphs = [0u16; CHUNK];
                    let glyphs = &mut glyphs[..length];
                    table.glyph_indices(key.face, units, glyphs);
                    for (answer, &glyph) in answers.iter_mut().zip(glyphs.iter()) {
                        *answer = table.advance(key, glyph);
                    }
                })
                .ok_or(STATUS_INVALID_HANDLE)?;
            }
        }
        widths
            .offset(4 * done as u32)
            .write(&answers.as_bytes()[..4 * length])?;
        done += length;
    }
    Ok(STATUS_SUCCESS)
}

/// NtGdiGetCharABCWidthsW(Dc, First, Count, Characters, Abc): see the module notes.
pub fn get_char_abc_widths_w(
    call: &mut NtCall,
    dc: Handle,
    first: u32,
    count: u32,
    characters: UserAddr,
    abc: UserAddr,
) -> NtResult {
    const ABCS: usize = 32;
    // GetCharABCWidths works only with TrueType fonts: the built-in font and a raster-style face
    // have none.
    let key = match realize(call, dc)? {
        Realization::TrueType { key, .. } if !key.raster => key,
        _ => return Err(STATUS_INVALID_PARAMETER),
    };
    let mut buffer = [0u16; ABCS];
    let mut answers = [Abc::default(); ABCS];
    let mut done = 0usize;
    while done < count as usize {
        let length = (count as usize - done).min(ABCS);
        let units = characters_at(characters, first, done, &mut buffer[..length])?;
        with_table(|table| {
            let mut glyphs = [0u16; ABCS];
            let glyphs = &mut glyphs[..length];
            table.glyph_indices(key.face, units, glyphs);
            for (answer, &glyph) in answers.iter_mut().zip(glyphs.iter()) {
                *answer = table
                    .with_glyph(key, glyph, |metrics, _| metrics::abc(metrics))
                    .unwrap_or_default();
            }
        })
        .ok_or(STATUS_INVALID_HANDLE)?;
        abc.offset(12 * done as u32)
            .write(&answers.as_bytes()[..12 * length])?;
        done += length;
    }
    Ok(STATUS_SUCCESS)
}

/// NtGdiGetFontData(Dc, Table, Offset, Buffer, Count, Answer): see the module notes. The bytes
/// are copied a chunk at a time, each through a buffer of the stack, the table not held while the
/// caller's memory is written.
pub fn get_font_data(
    call: &mut NtCall,
    dc: Handle,
    table_tag: u32,
    offset: u32,
    buffer: UserAddr,
    count: u32,
    out: UserPtr<u32>,
) -> NtResult {
    // A raster font has no tables to read (the capture's stock SYSTEM_FONT answers GDI_ERROR).
    let key = match realize(call, dc)? {
        Realization::TrueType { key, .. } if !key.raster => key,
        _ => {
            out.write(GDI_ERROR)?;
            return Ok(STATUS_SUCCESS);
        }
    };
    let available = with_table(|table| {
        let face = table.face(key.face)?;
        font_data(face.bytes(), table_tag, offset).map(|rest| rest.len())
    })
    .flatten();
    let Some(available) = available else {
        out.write(GDI_ERROR)?;
        return Ok(STATUS_SUCCESS);
    };
    if buffer.is_null() || count == 0 {
        out.write((available + offset as usize) as u32)?;
        return Ok(STATUS_SUCCESS);
    }
    let length = available.min(count as usize);
    let mut chunk = [0u8; BYTES_CHUNK];
    let mut done = 0usize;
    while done < length {
        let take = (length - done).min(BYTES_CHUNK);
        let copied = with_table(|table| {
            let face = table.face(key.face)?;
            let rest = font_data(face.bytes(), table_tag, offset)?;
            chunk[..take].copy_from_slice(rest.get(done..done + take)?);
            Some(())
        })
        .flatten();
        if copied.is_none() {
            out.write(GDI_ERROR)?;
            return Ok(STATUS_SUCCESS);
        }
        buffer.offset(done as u32).write(&chunk[..take])?;
        done += take;
    }
    out.write(length as u32)?;
    Ok(STATUS_SUCCESS)
}

/// NtGdiGetGlyphOutline(Dc, Character, Format, Metrics, Size, Buffer, Answer): see the module
/// notes. A GGO_BITMAP's rows are rendered into a block of the pool of their size, then copied to
/// the caller a chunk at a time.
#[allow(clippy::too_many_arguments)]
pub fn get_glyph_outline(
    call: &mut NtCall,
    dc: Handle,
    character: u32,
    format: u32,
    metrics_out: UserAddr,
    size: u32,
    buffer: UserAddr,
    out: UserPtr<u32>,
) -> NtResult {
    let kind = format & !GGO_GLYPH_INDEX;
    let Realization::TrueType { key, .. } = realize(call, dc)? else {
        out.write(GDI_ERROR)?;
        return Ok(STATUS_SUCCESS);
    };
    if kind != GGO_METRICS && kind != GGO_BITMAP {
        return Err(STATUS_NOT_IMPLEMENTED);
    }
    let measured = with_table(|table| {
        let glyph = if format & GGO_GLYPH_INDEX != 0 {
            character.min(u16::MAX as u32) as u16
        } else {
            let mut glyph = [0u16];
            table.glyph_indices(key.face, &[character.min(0xFFFF) as u16], &mut glyph)?;
            glyph[0]
        };
        let rendered = table.render(key, glyph, &mut [])?.ok()?;
        Some((glyph, rendered))
    })
    .flatten();
    let Some((glyph, rendered)) = measured else {
        out.write(GDI_ERROR)?;
        return Ok(STATUS_SUCCESS);
    };
    let write_metrics = |metrics: &GlyphMetrics| -> Result<(), NtStatus> {
        if !metrics_out.is_null() {
            metrics_out.write(metrics.as_bytes())?;
        }
        Ok(())
    };
    if kind == GGO_METRICS {
        write_metrics(&rendered.metrics)?;
        out.write(metrics::metrics_size(&rendered.metrics))?;
        return Ok(STATUS_SUCCESS);
    }
    if buffer.is_null() || size == 0 || rendered.size == 0 {
        write_metrics(&rendered.metrics)?;
        out.write(rendered.size as u32)?;
        return Ok(STATUS_SUCCESS);
    }
    if (size as usize) < rendered.size {
        out.write(GDI_ERROR)?;
        return Ok(STATUS_SUCCESS);
    }
    let Some(mut bits) = allocate(rendered.size) else {
        return Err(STATUS_INSUFFICIENT_RESOURCES);
    };
    let drawn = with_table(|table| table.render(key, glyph, bits.as_mut())?.ok()).flatten();
    let Some(drawn) = drawn else {
        out.write(GDI_ERROR)?;
        return Ok(STATUS_SUCCESS);
    };
    write_metrics(&drawn.metrics)?;
    for (index, chunk) in bits.as_ref()[..drawn.size].chunks(BYTES_CHUNK).enumerate() {
        buffer.offset((index * BYTES_CHUNK) as u32).write(chunk)?;
    }
    out.write(drawn.size as u32)?;
    Ok(STATUS_SUCCESS)
}

/// NtGdiEnumFontChunk(Dc, Face, CharSet, Flags, Index, Record): see the module notes.
pub fn enum_font_chunk(
    call: &mut NtCall,
    dc: Handle,
    face: UserAddr,
    char_set: u32,
    flags: u32,
    index: u32,
    record: UserAddr,
) -> NtResult {
    dc_state(call, dc)?;
    let mut name = [0u16; LF_FACESIZE];
    let name = if face.is_null() {
        None
    } else {
        face.read_units(&mut name)?;
        let end = name
            .iter()
            .position(|&unit| unit == 0)
            .unwrap_or(LF_FACESIZE);
        Some(&name[..end]).filter(|name| !name.is_empty())
    };
    let process = process_index(call);
    let found = with_table(|table| {
        enumerated(
            table,
            process,
            name,
            char_set as u8,
            flags & ENUM_FAMILIES != 0,
            index as usize,
        )
    })
    .flatten()
    .ok_or(STATUS_NO_MORE_ENTRIES)?;
    record.write(found.as_bytes())?;
    Ok(STATUS_SUCCESS)
}
