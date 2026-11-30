//! The mapping: the in-memory image built from the file, whole or a page at a time, under the
//! eager rule (headers verbatim, each section's raw bytes, zeros to the section's extent).

use super::{span, Image, Reject};

impl Image<'_> {
    /// Build the in-memory image: headers verbatim, then each section's raw bytes, zero-filled to
    /// the section extent. `out` must be at least `size_of_image` bytes. [`Reject::Truncated`] when
    /// `file` is shorter than the headers or a section's raw data needs (an image parsed from its
    /// headers, given the file's length, mapped from a shorter file).
    pub fn map_into(&self, file: &[u8], out: &mut [u8]) -> Result<(), Reject> {
        assert!(
            out.len() >= self.size_of_image() as usize,
            "destination 0x{:x} is smaller than the image 0x{:x}",
            out.len(),
            self.size_of_image()
        );
        let headers = self.size_of_headers() as usize;
        out[..headers].copy_from_slice(file.get(..headers).ok_or(Reject::Truncated)?);
        let alignment = self.section_alignment();
        for s in self.sections() {
            // The parse placed every section's extent inside SizeOfImage, which `out` holds.
            let at = s.virtual_address as usize;
            let mapped = &mut out[at..at + self.extent(&s) as usize];
            let copy_len = s.copy_len(alignment) as usize;
            let raw = span(file, s.raw_offset as usize, copy_len).ok_or(Reject::Truncated)?;
            mapped[..copy_len].copy_from_slice(raw);
            mapped[copy_len..].fill(0);
        }
        Ok(())
    }

    /// One page of the in-memory image as [`Image::map_into`] builds it — the headers verbatim,
    /// each section's raw bytes, zeros elsewhere — the page at `page_rva` into `out` (one
    /// page), its bytes read from the file by `read` (a file offset and the bytes to fill
    /// there). False when a read fails. For a mapping made page by page, without the file or
    /// the image in memory.
    pub fn map_page(
        &self,
        page_rva: u32,
        out: &mut [u8],
        mut read: impl FnMut(u32, &mut [u8]) -> bool,
    ) -> bool {
        out.fill(0);
        let page_end = page_rva as u64 + out.len() as u64;
        let alignment = self.section_alignment();
        // (RVA, bytes copied, file offset) for the headers, then each section.
        let pieces = core::iter::once((0, self.size_of_headers(), 0)).chain(
            self.sections()
                .map(|s| (s.virtual_address, s.copy_len(alignment), s.raw_offset)),
        );
        for (rva, len, offset) in pieces {
            let start = (rva as u64).max(page_rva as u64);
            let end = (rva as u64 + len as u64).min(page_end);
            if start >= end {
                continue;
            }
            let into =
                &mut out[(start - page_rva as u64) as usize..(end - page_rva as u64) as usize];
            if !read(offset + (start - rva as u64) as u32, into) {
                return false;
            }
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::exec::pe::testing::*;

    #[test]
    fn zero_only_section_maps_zeroes() {
        // .rdata loses its raw data: the mapping plan shows a full zero extent. The import surface
        // then has no file-backed bytes, which the snap enforces.
        let bad = patched(EXIT0, |b| w32(b, off_sec(b, 1) + S_RAWSIZE, 0));
        let image = parse_ok(&bad);
        assert_eq!(image.section_copy_len(1), 0);
        assert_eq!(image.section_extent(1), 0x1000);
        let mut mapped = vec![0u8; image.size_of_image() as usize];
        image.map_into(&bad, &mut mapped).unwrap();
        assert!(mapped[0x2000..0x3000].iter().all(|&b| b == 0));
    }

    #[test]
    fn tail_bytes_between_vsize_and_raw_come_from_the_file() {
        let e = parse_ok(EXIT0);
        let mut mapped = vec![0u8; e.size_of_image() as usize];
        e.map_into(EXIT0, &mut mapped).unwrap();
        // .text holds 0xd live bytes; the rest of the page is the file's own padding, mapped as-is.
        assert_eq!(&mapped[0x1000..0x100d], &EXIT0[0x1000..0x100d]);
        assert_eq!(&mapped[0x100d..0x2000], &EXIT0[0x100d..0x2000]);
    }

    #[test]
    fn zero_tail_when_vsize_exceeds_raw() {
        let bad = patched(EXIT0, |b| {
            w32(b, off_sec(b, 1) + S_VSIZE, 0x2000);
            w32(b, off_opt(b) + 56, 0x4000);
        });
        let image = parse_ok(&bad);
        assert_eq!(image.section_extent(1), 0x2000);
        assert_eq!(image.section_copy_len(1), 0x1000);
        let mut mapped = vec![0u8; image.size_of_image() as usize];
        image.map_into(&bad, &mut mapped).unwrap();
        assert_eq!(&mapped[0x2000..0x3000], &EXIT0[0x2000..0x3000]);
        assert!(mapped[0x3000..0x4000].iter().all(|&b| b == 0));
    }

    #[test]
    fn zero_vsize_maps_the_raw_size() {
        let bad = patched(EXIT0, |b| w32(b, off_sec(b, 0) + S_VSIZE, 0));
        let image = parse_ok(&bad);
        assert_eq!(image.section_extent(0), 0x1000);
        assert_eq!(image.section_copy_len(0), 0x1000);
    }

    /// Page by page, the image is the one `map_into` builds (the corpus, and a DLL); a read that
    /// fails fails the page.
    #[test]
    fn pages_map_as_the_whole_image_does() {
        const PAGE: usize = 0x1000;
        for src in [EXIT0, RET0, &as_dll(EXIT0)[..]] {
            let image = parse_ok(src);
            let mut mapped = vec![0u8; image.size_of_image() as usize];
            image.map_into(src, &mut mapped).unwrap();
            let mut page = vec![0xAAu8; PAGE];
            for (index, expected) in mapped.chunks(PAGE).enumerate() {
                let read = |offset: u32, out: &mut [u8]| {
                    out.copy_from_slice(&src[offset as usize..offset as usize + out.len()]);
                    true
                };
                assert!(image.map_page((index * PAGE) as u32, &mut page, read));
                assert_eq!(&page[..], expected, "page {index}");
            }
            assert!(
                !image.map_page(0, &mut page, |_, _| false),
                "a failed read fails the page"
            );
        }
    }

    #[test]
    fn headers_map_verbatim() {
        for src in [EXIT0, RET0] {
            let image = parse_ok(src);
            let mut mapped = vec![0u8; image.size_of_image() as usize];
            image.map_into(src, &mut mapped).unwrap();
            assert_eq!(&mapped[..0x1000], &src[..0x1000]);
        }
    }

    /// An image parsed from its headers, mapped from a file shorter than they say, is truncated:
    /// the mapping refuses it rather than reading past the bytes.
    #[test]
    fn a_short_file_maps_as_truncated() {
        let image = Image::parse_headers(&EXIT0[..0x1000], EXIT0.len()).unwrap();
        let mut mapped = vec![0u8; image.size_of_image() as usize];
        assert_eq!(
            image.map_into(&EXIT0[..0x2800], &mut mapped),
            Err(Reject::Truncated)
        );
        assert_eq!(
            image.map_into(&EXIT0[..0x800], &mut mapped),
            Err(Reject::Truncated)
        );
    }
}
