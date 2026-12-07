//! GetDIBColorTable and SetDIBColorTable: the color table of the bitmap a DC holds, read and
//! written as the caller's RGBQUADs (see the parent module's notes). A DIB section's table is its
//! own, in its block of the process heap, where the kernel reads it afresh for each call over the
//! bitmap; a device-dependent bitmap's is the default one of its depth, read only.

use super::*;

/// Where the DC's selected bitmap's color table is: its own (a DIB section's, in its block), the
/// default one of its depth (a device-dependent bitmap's), or none past 8 bits per pixel.
enum Table {
    Own { address: usize, count: u32 },
    Default(u32),
}

/// The table of the bitmap `desc` describes; none past 8 bits per pixel.
fn table_of(desc: &BitmapDesc) -> Option<Table> {
    let size = table_size(desc.bpp);
    if size == 0 {
        return None;
    }
    if desc.is_dib() {
        (desc.colors != 0).then_some(Table::Own {
            address: desc.colors as usize,
            count: (desc.color_count as usize).min(size) as u32,
        })
    } else {
        Some(Table::Default(desc.bpp))
    }
}

/// The table of the bitmap the DC `dc` holds.
fn selected_table(dc: usize) -> Option<Table> {
    table_of(&selected_desc(dc)?)
}

/// The entries a color-table call moves: as many as `count` asks for, up to the table's end from
/// `start`.
fn entries(len: u32, start: u32, count: u32) -> u32 {
    if start >= len {
        0
    } else {
        count.min(len - start)
    }
}

/// The address of the entry `index` past `start` of a table of RGBQUADs at `address`.
fn entry_at(address: usize, start: u32, index: u32) -> usize {
    address + 4 * (start as usize + index as usize)
}

/// GetDIBColorTable: the entries `start` on of the DC's selected bitmap's color table into
/// `colors`, as many as `count` asks for up to the table's end, and that many answered; 0 with
/// ERROR_INVALID_HANDLE for a DC that is none or a bitmap with no table (past 8 bits per pixel).
///
/// # Safety
///
/// `colors`, when not null, holds `count` RGBQUADs.
#[unsafe(export_name = "f2k_export_GetDIBColorTable")]
pub unsafe extern "system" fn get_di_color_table(
    dc: usize,
    start: u32,
    count: u32,
    colors: usize,
) -> u32 {
    let Some(table) = selected_table(dc) else {
        return failed(ERROR_INVALID_HANDLE).unwrap_or(0);
    };
    let len = match &table {
        Table::Own { count, .. } => *count,
        Table::Default(bpp) => table_size(*bpp) as u32,
    };
    let moved = entries(len, start, count);
    for index in 0..moved {
        let rgb = match &table {
            Table::Own { address, .. } => {
                // SAFETY: the table's RGBQUAD, in this process's memory (the bitmap's block).
                let quad = unsafe {
                    core::ptr::read_unaligned(entry_at(*address, start, index) as *const [u8; 4])
                };
                rgb_of_quad(quad)
            }
            Table::Default(bpp) => Colors::default_of(*bpp).table[start as usize + index as usize],
        };
        if colors != 0 {
            // SAFETY: the caller's RGBQUAD's room.
            unsafe {
                ((colors + 4 * index as usize) as *mut [u8; 4]).write_unaligned(quad_of_rgb(rgb))
            };
        }
    }
    moved
}

/// SetDIBColorTable: the entries `start` on of the DC's selected bitmap's color table set from
/// `colors`, as many as `count` asks for up to the table's end, and that many answered; 0 with
/// ERROR_INVALID_HANDLE for a DC that is none, a bitmap with no table, or a device-dependent
/// bitmap (its table is the default one, not writable).
///
/// # Safety
///
/// `colors` holds `count` RGBQUADs.
#[unsafe(export_name = "f2k_export_SetDIBColorTable")]
pub unsafe extern "system" fn set_di_color_table(
    dc: usize,
    start: u32,
    count: u32,
    colors: usize,
) -> u32 {
    if colors == 0 {
        return 0;
    }
    let Some(Table::Own {
        address,
        count: len,
    }) = selected_table(dc)
    else {
        return failed(ERROR_INVALID_HANDLE).unwrap_or(0);
    };
    let moved = entries(len, start, count);
    for index in 0..moved {
        // SAFETY: the caller's RGBQUAD.
        let quad =
            unsafe { core::ptr::read_unaligned((colors + 4 * index as usize) as *const [u8; 4]) };
        // SAFETY: the table's RGBQUAD in the bitmap's block.
        unsafe { (entry_at(address, start, index) as *mut [u8; 4]).write_unaligned(quad) };
    }
    moved
}

#[cfg(test)]
mod tests {
    use super::*;

    fn desc(bpp: u32, flags: u32, colors: u32, color_count: u32) -> BitmapDesc {
        BitmapDesc {
            width: 4,
            height: 1,
            bpp,
            flags,
            colors,
            color_count,
            ..BitmapDesc::default()
        }
    }

    /// The color table a bitmap's description has, as the bitmaps2 capture pins them: an 8-bit
    /// DIB section's its own, a 4-bit one's its own, a monochrome device bitmap's the default
    /// one, a 32-bit DIB section's none.
    #[test]
    fn tables_of_the_descriptions() {
        assert!(matches!(
            table_of(&desc(8, DESC_DIB, 0x1000, 256)),
            Some(Table::Own { count: 256, .. })
        ));
        assert!(matches!(
            table_of(&desc(4, DESC_DIB, 0x1000, 16)),
            Some(Table::Own { count: 16, .. })
        ));
        assert!(matches!(
            table_of(&desc(1, 0, 0, 0)),
            Some(Table::Default(1))
        ));
        assert!(table_of(&desc(32, DESC_DIB, 0, 0)).is_none());
        assert!(table_of(&desc(32, 0, 0, 0)).is_none());
    }

    /// The entry counts a color-table call moves, as the bitmaps2 capture pins them: the count
    /// asked for, up to the table's end (a 256-entry table: (0,256), (2,4), (4,1), (1,2), (3,4)
    /// move 256, 4, 1, 2 and 4).
    #[test]
    fn entries_capped_at_the_tables_end() {
        assert_eq!(entries(256, 0, 256), 256);
        assert_eq!(entries(256, 2, 4), 4);
        assert_eq!(entries(256, 4, 1), 1);
        assert_eq!(entries(256, 1, 2), 2);
        assert_eq!(entries(256, 3, 4), 4);
        assert_eq!(entries(16, 0, 16), 16);
        assert_eq!(entries(2, 0, 2), 2);
        assert_eq!(entries(256, 256, 4), 0);
    }

    /// A table entry's address: the entry `index` past `start`, each RGBQUAD four bytes on (the
    /// bitmaps2 capture's (2, 4) read starts at the table's third entry).
    #[test]
    fn entry_addresses_start_at_start() {
        assert_eq!(entry_at(0x1000, 0, 0), 0x1000);
        assert_eq!(entry_at(0x1000, 2, 0), 0x1008);
        assert_eq!(entry_at(0x1000, 2, 3), 0x1014);
        assert_eq!(entry_at(0x1000, 4, 1), 0x1014);
    }
}
