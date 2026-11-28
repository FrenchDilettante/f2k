//! _vsnprintf's placement of a driver's formatted text.

/// A request's text for _vsnprintf: `text` into `out`, as the C runtime places it: all of it and
/// a NUL when that fits (its length), all of it without the NUL when it fills `out` exactly (its
/// length), as much as fits when it does not (-1).
pub fn place(out: &mut [u8], text: &[u8]) -> i32 {
    let n = text.len().min(out.len());
    out[..n].copy_from_slice(&text[..n]);
    if text.len() < out.len() {
        out[text.len()] = 0;
        text.len() as i32
    } else if text.len() == out.len() {
        text.len() as i32
    } else {
        -1
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// _vsnprintf's placement: the NUL when it fits, none when the text fills the buffer, -1
    /// when it does not fit.
    #[test]
    fn vsnprintf_places_as_the_c_runtime_does() {
        let mut out = [0xFFu8; 4];
        assert_eq!(place(&mut out, b"ab"), 2);
        assert_eq!(out, [b'a', b'b', 0, 0xFF]);
        let mut out = [0xFFu8; 4];
        assert_eq!(place(&mut out, b"abcd"), 4);
        assert_eq!(out, *b"abcd");
        let mut out = [0xFFu8; 4];
        assert_eq!(place(&mut out, b"abcdef"), -1);
        assert_eq!(out, *b"abcd");
    }
}
