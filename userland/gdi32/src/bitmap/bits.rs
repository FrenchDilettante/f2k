//! CreateBitmapIndirect, CreateDiscardableBitmap, GetBitmapBits and SetBitmapBits: a bitmap made
//! from a caller's BITMAP, one compatible with a DC, and a bitmap's rows read and written raw, as
//! whole bytes (see the parent module's notes).

use super::*;

/// What CreateBitmapIndirect makes of the BITMAP it is handed: the default bitmap, or a
/// device-dependent bitmap of the BITMAP's extent at its planes times its bits per pixel rounded
/// up.
enum Plan {
    Default,
    Bitmap { width: i32, height: i32, depth: u32 },
}

/// The BITMAP `bm`'s plan; none for a depth past 32 or a negative extent.
fn plan(bm: &Bitmap) -> Option<Plan> {
    let depth = (bm.planes as u32)
        .checked_mul(bm.bits_pixel as u32)
        .and_then(rounded_bpp)?;
    if bm.width < 0 || bm.height < 0 {
        return None;
    }
    Some(if bm.width == 0 || bm.height == 0 {
        Plan::Default
    } else {
        Plan::Bitmap {
            width: bm.width,
            height: bm.height,
            depth,
        }
    })
}

/// The bytes a Get/SetBitmapBits moves: as many as `asked` for, capped at the bitmap's `size`.
fn moved(size: usize, asked: u32) -> usize {
    asked.min(size as u32) as usize
}

/// CreateBitmapIndirect: see the module notes; the rows at the BITMAP's `bmBits` (word-aligned, as
/// GetBitmapBits lays them out) copied in when given; the default bitmap for a zero extent; NULL
/// with ERROR_INVALID_PARAMETER for a null BITMAP, a depth past 32 or a negative extent.
///
/// # Safety
///
/// `bitmap` is the caller's BITMAP.
#[unsafe(export_name = "f2k_export_CreateBitmapIndirect")]
pub unsafe extern "system" fn create_bitmap_indirect(bitmap: usize) -> usize {
    if bitmap == 0 {
        return failed(ERROR_INVALID_PARAMETER).unwrap_or(0);
    }
    // SAFETY: the caller's BITMAP.
    let bm = unsafe { core::ptr::read_unaligned(bitmap as *const Bitmap) };
    let Some(plan) = plan(&bm) else {
        return failed(ERROR_INVALID_PARAMETER).unwrap_or(0);
    };
    match plan {
        Plan::Default => DEFAULT_BITMAP as usize,
        Plan::Bitmap {
            width,
            height,
            depth,
        } => new_ddb(width, height, depth, |rows| {
            if bm.bits != 0 {
                // SAFETY: the caller's rows, as many as the bitmap holds.
                let source =
                    unsafe { core::slice::from_raw_parts(bm.bits as *const u8, rows.len()) };
                rows.copy_from_slice(source);
            }
        }),
    }
}

/// CreateDiscardableBitmap: a device-dependent bitmap compatible with `dc`, as
/// CreateCompatibleBitmap's; the default bitmap for a zero extent; NULL with the last error for
/// a DC that is none.
#[unsafe(export_name = "f2k_export_CreateDiscardableBitmap")]
pub extern "system" fn create_discardable_bitmap(dc: usize, width: i32, height: i32) -> usize {
    if width == 0 || height == 0 {
        return DEFAULT_BITMAP as usize;
    }
    if width < 0 || height < 0 {
        return failed(ERROR_INVALID_PARAMETER).unwrap_or(0);
    }
    compatible(dc, width, height, false)
}

/// GetBitmapBits: the bitmap's rows (word-aligned, as CreateBitmap lays them out) into `bits`, as
/// many bytes as `count` asks for capped at the bitmap's size, and that many answered; the
/// bitmap's size when no buffer is given. 0 with ERROR_INVALID_HANDLE for a handle that names no
/// bitmap.
///
/// # Safety
///
/// `bits`, when not null, holds `count` bytes.
#[unsafe(export_name = "f2k_export_GetBitmapBits")]
pub unsafe extern "system" fn get_bitmap_bits(bitmap: usize, count: i32, bits: usize) -> i32 {
    let Some(desc) = describe(bitmap) else {
        return failed(ERROR_INVALID_HANDLE).unwrap_or(0);
    };
    let size = desc.stride as usize * desc.height as usize;
    if bits == 0 {
        return size as i32;
    }
    let Some(rows) = rows_of(&desc) else {
        return size as i32;
    };
    let count = moved(size, count.max(0) as u32);
    // SAFETY: the caller's buffer, and the bitmap's rows.
    unsafe { core::ptr::copy_nonoverlapping(rows.as_ptr(), bits as *mut u8, count) };
    count as i32
}

/// SetBitmapBits: `count` bytes (capped at the bitmap's size) of the caller's `bits` into the
/// bitmap's rows, and that many answered; 0 with ERROR_INVALID_HANDLE for a handle that names no
/// bitmap.
///
/// # Safety
///
/// `bits` holds `count` bytes.
#[unsafe(export_name = "f2k_export_SetBitmapBits")]
pub unsafe extern "system" fn set_bitmap_bits(bitmap: usize, count: u32, bits: usize) -> i32 {
    let Some(desc) = describe(bitmap) else {
        return failed(ERROR_INVALID_HANDLE).unwrap_or(0);
    };
    if bits == 0 {
        return 0;
    }
    let Some(rows) = rows_of(&desc) else {
        return 0;
    };
    let size = desc.stride as usize * desc.height as usize;
    let count = moved(size, count);
    // SAFETY: the caller's bytes, and the bitmap's rows.
    unsafe { core::ptr::copy_nonoverlapping(bits as *const u8, rows.as_mut_ptr(), count) };
    count as i32
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bitmap(width: i32, height: i32, planes: u16, bits_pixel: u16) -> Bitmap {
        Bitmap {
            width,
            height,
            planes,
            bits_pixel,
            ..Bitmap::default()
        }
    }

    /// CreateBitmapIndirect's plans, as the bitmaps2 capture pins them: an 8x2 1-bit and a 2x2
    /// 32-bit BITMAP make bitmaps of their extent, a zero width makes the default bitmap, 2 bits
    /// round up to 4, and a depth past 32 or a negative extent is refused.
    #[test]
    fn indirect_plans() {
        assert!(matches!(
            plan(&bitmap(8, 2, 1, 1)),
            Some(Plan::Bitmap {
                width: 8,
                height: 2,
                depth: 1
            })
        ));
        assert!(matches!(
            plan(&bitmap(2, 2, 1, 32)),
            Some(Plan::Bitmap {
                width: 2,
                height: 2,
                depth: 32
            })
        ));
        assert!(matches!(plan(&bitmap(0, 2, 1, 32)), Some(Plan::Default)));
        assert!(matches!(
            plan(&bitmap(4, 4, 1, 2)),
            Some(Plan::Bitmap { depth: 4, .. })
        ));
        assert!(plan(&bitmap(4, 4, 1, 33)).is_none());
        assert!(plan(&bitmap(-1, 4, 1, 1)).is_none());
    }

    /// The byte counts Get/SetBitmapBits move, as the bitmaps2 capture pins them: the count asked
    /// for, capped at the bitmap's size (a 4-byte bitmap: 4, 1 and 32 ask for 4, 1 and 4).
    #[test]
    fn bits_move_capped_at_the_size() {
        assert_eq!(moved(4, 4), 4);
        assert_eq!(moved(4, 1), 1);
        assert_eq!(moved(4, 32), 4);
        assert_eq!(moved(4, 0), 0);
        assert_eq!(moved(16, 16), 16);
    }
}
