//! The parse's tests' shared pieces: the fixtures, header offsets computed the way the parser
//! computes them, and the byte patches the tests make to them.

use rtl::image::FILE_DLL;
use rtl::pod::Pod;

use super::Image;

pub(super) const EXIT0: &[u8] = include_bytes!("../../../../tests/core/exit0/exit0.exe");
pub(super) const RET0: &[u8] = include_bytes!("../../../../tests/core/ret0/ret0.exe");
// The GUI rung: subsystem 2 (windows GUI), linked /SUBSYSTEM:WINDOWS.
pub(super) const HELLOGUI: &[u8] = include_bytes!("../../../../tests/user32/hellogui/hellogui.exe");

pub(super) fn r16(b: &[u8], off: usize) -> u16 {
    u16::read_from(b, off).unwrap()
}

pub(super) fn r32(b: &[u8], off: usize) -> u32 {
    u32::read_from(b, off).unwrap()
}

pub(super) fn w16(b: &mut [u8], off: usize, v: u16) {
    b[off..off + 2].copy_from_slice(&v.to_le_bytes());
}

pub(super) fn w32(b: &mut [u8], off: usize, v: u32) {
    b[off..off + 4].copy_from_slice(&v.to_le_bytes());
}

pub(super) fn patched(src: &[u8], f: impl FnOnce(&mut [u8])) -> Vec<u8> {
    let mut v = src.to_vec();
    f(&mut v);
    v
}

// Header offsets, computed the way the parser computes them.
pub(super) fn off_nt(b: &[u8]) -> usize {
    r32(b, 0x3c) as usize
}
pub(super) fn off_opt(b: &[u8]) -> usize {
    off_nt(b) + 24
}
pub(super) fn off_table(b: &[u8]) -> usize {
    off_nt(b) + 4 + 20 + r16(b, off_nt(b) + 20) as usize
}
pub(super) fn off_dir(b: &[u8], i: usize) -> usize {
    off_opt(b) + 96 + 8 * i
}
pub(super) fn off_sec(b: &[u8], i: usize) -> usize {
    off_table(b) + 40 * i
}

// Section-header field offsets.
pub(super) const S_NAME: usize = 0;
pub(super) const S_VSIZE: usize = 8;
pub(super) const S_VADDR: usize = 12;
pub(super) const S_RAWSIZE: usize = 16;
pub(super) const S_RAWOFF: usize = 20;
pub(super) const S_CHARS: usize = 36;

pub(super) fn parse_ok(file: &[u8]) -> Image<'_> {
    Image::parse(file).expect("fixture parses")
}

/// `src` with the file header's DLL flag set.
pub(super) fn as_dll(src: &[u8]) -> Vec<u8> {
    patched(src, |b| {
        let at = off_nt(b) + 22;
        w16(b, at, r16(b, at) | FILE_DLL);
    })
}
