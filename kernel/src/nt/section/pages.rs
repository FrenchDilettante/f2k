//! A file-backed view's pages.
//!
//! A file-backed data view faults its pages in from its file's data segment: mapping writes a
//! prototype entry per page (its page index in the payload bits, the view's protection in the index
//! bits), and the fault path ([`segment_in`]) maps the segment's frame for that index, read from
//! the file at its offset when no view needed it yet. A paging-file-backed view's pages are made
//! zeroed as the view maps, as they have no file to read. A write-maximum view of a file-backed
//! section writes the pages it wrote back to the file when the view unmaps.

/// The file byte offset of a section's page `index`.
pub fn page_file_offset(index: u32) -> u32 {
    index * crate::mem::vm::PAGE
}

/// How many bytes of a section of `size` bytes its page `index` holds: a page, or less at the
/// section's end.
pub fn page_span_len(size: u32, index: u32) -> usize {
    size.saturating_sub(page_file_offset(index))
        .min(crate::mem::vm::PAGE) as usize
}

/// A view's page at `va`, mapped from `offset` at `base`: its section page index and the file byte
/// offset it reads from. None for an address outside the view or off a page.
pub fn view_page(view_offset: u32, base: u32, va: u32) -> Option<(u32, u32)> {
    let at = va.checked_sub(base)?.checked_add(view_offset)?;
    if at % crate::mem::vm::PAGE != 0 {
        return None;
    }
    Some((at / crate::mem::vm::PAGE, at))
}

/// The write-back of one of a view's pages at unmap: the file offset to write at and how many bytes
/// (clamped to the section's size). None for a page past the section's end.
pub fn write_back_span(
    view_offset: u32,
    base: u32,
    va: u32,
    section_size: u32,
) -> Option<(u32, usize)> {
    let (index, offset) = view_page(view_offset, base, va)?;
    if offset >= section_size {
        return None;
    }
    Some((offset, page_span_len(section_size, index)))
}

/// Read a section's page `index` from `file`'s bytes into `buf`: the bytes the file holds at the
/// page's offset, zero past its end. (Host tests; the target reads through the file system.)
#[cfg_attr(not(test), allow(dead_code))]
pub fn read_section_page(file: &[u8], index: u32, buf: &mut [u8]) {
    buf.fill(0);
    let offset = page_file_offset(index) as usize;
    let len = file.len().saturating_sub(offset).min(buf.len());
    if len > 0 {
        buf[..len].copy_from_slice(&file[offset..offset + len]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A section page's file offset, and how many bytes of a section's size its page holds: a
    /// whole page inside the section, a partial one at its end, none past it.
    #[test]
    fn section_page_offsets_and_spans() {
        use crate::mem::vm::PAGE;
        assert_eq!(page_file_offset(0), 0);
        assert_eq!(page_file_offset(3), 3 * PAGE);
        assert_eq!(page_span_len(0x10_0000, 0), PAGE as usize);
        assert_eq!(page_span_len(0x10_0000, 15), PAGE as usize);
        assert_eq!(
            page_span_len(0x10_800, 16),
            0x800,
            "the section's last partial page"
        );
        assert_eq!(page_span_len(0x10_800, 17), 0, "past the section's end");
        assert_eq!(page_span_len(0, 0), 0);
    }

    /// A view's page at an address: its section page index and file offset, with the view's own
    /// offset added; none for an address outside the view or off a page boundary of the section.
    #[test]
    fn a_views_page_offset_arithmetic() {
        use crate::mem::vm::PAGE;
        let base = 0x40_0000;
        let view_offset = 0x2000;
        assert_eq!(view_page(view_offset, base, base), Some((2, 0x2000)));
        assert_eq!(view_page(view_offset, base, base + PAGE), Some((3, 0x3000)));
        assert_eq!(
            view_page(0, base, base + 0x10),
            None,
            "not page-aligned in the section"
        );
        assert_eq!(
            view_page(view_offset, base, base - PAGE),
            None,
            "below the view"
        );
        assert_eq!(
            view_page(0x1001, base, base),
            None,
            "the view's offset is off-page"
        );
    }

    /// The write-back of one page at unmap: the file offset and the byte count, clamped to the
    /// section's size; none past its end.
    #[test]
    fn the_write_back_span_is_clamped_to_the_section() {
        use crate::mem::vm::PAGE;
        let base = 0x40_0000;
        assert_eq!(
            write_back_span(0, base, base + 2 * PAGE, 0x10_0000),
            Some((2 * PAGE, PAGE as usize))
        );
        assert_eq!(
            write_back_span(0, base, base + 16 * PAGE, 0x10_800),
            Some((0x10_000, 0x800)),
            "the section's last partial page"
        );
        assert_eq!(
            write_back_span(0, base, base + 17 * PAGE, 0x10_800),
            None,
            "past the section's end"
        );
        // With a view offset, the page at the view's base writes at the offset's page.
        assert_eq!(
            write_back_span(0x4000, base, base, 0x10_0000),
            Some((0x4000, PAGE as usize))
        );
    }

    /// A section page read from the file's bytes: the file's bytes at the page's offset, zero past
    /// its end, a whole zero page past the file entirely.
    #[test]
    fn a_section_page_reads_from_the_files_bytes() {
        let mut file = vec![0u8; 0x1800];
        for (index, byte) in file.iter_mut().enumerate() {
            *byte = (index % 251) as u8;
        }
        let mut buf = [0xFFu8; 0x1000];
        read_section_page(&file, 1, &mut buf);
        assert_eq!(&buf[..0x800], &file[0x1000..0x1800], "the page's bytes");
        assert!(
            buf[0x800..].iter().all(|&byte| byte == 0),
            "zero past the file's end"
        );
        read_section_page(&file, 5, &mut buf);
        assert!(
            buf.iter().all(|&byte| byte == 0),
            "a page past the file entirely"
        );
    }
}
