//! The span block's string functions: strpbrk, strspn and strtok.
//!
//! As the strutil fixture's capture pins them: strpbrk answers the first byte of the string that
//! is in the set, as a pointer into the string, or NULL when none is (an empty set finds
//! nothing: the terminator is never matched); strspn answers the length of the string's first
//! run of bytes that are in the set (0 for an empty set); strtok splits the string at the
//! delimiters, answering each token with the delimiter after it made a NUL, skipping the runs of
//! delimiters (empty fields come to nothing), going on in the calling thread's saved place when
//! the string is NULL, and answering NULL when only delimiters are left. A NULL string before any
//! call of the thread's answers NULL. Each thread keeps its own place, as the multithreaded C
//! runtime keeps them.
//!
//! Each export reads its caller's strings once, into slices ([`rtl::cstr`]); the work below is
//! over those.

use core::sync::atomic::Ordering::Relaxed;

use rtl::cstr::bytes_until_nul;

/// strpbrk: the first byte of `string` that is in `set`, or NULL (never the NUL: an empty set
/// finds nothing).
///
/// # Safety
///
/// Both strings are NUL-terminated.
#[unsafe(export_name = "f2k_export_strpbrk")]
pub unsafe extern "C" fn strpbrk(string: *const u8, set: *const u8) -> *const u8 {
    // SAFETY: the caller's strings.
    let [bytes, set] = [string, set].map(|string| unsafe { bytes_until_nul(string) });
    match bytes.iter().position(|byte| set.contains(byte)) {
        Some(at) => string.wrapping_add(at),
        None => core::ptr::null(),
    }
}

/// strspn: the length of `string`'s first run of bytes that are in `set`.
///
/// # Safety
///
/// Both strings are NUL-terminated.
#[unsafe(export_name = "f2k_export_strspn")]
pub unsafe extern "C" fn strspn(string: *const u8, set: *const u8) -> usize {
    // SAFETY: the caller's strings.
    let [bytes, set] = [string, set].map(|string| unsafe { bytes_until_nul(string) });
    bytes
        .iter()
        .position(|byte| !set.contains(byte))
        .unwrap_or(bytes.len())
}

/// strtok's work over the bytes it goes on in: where the token starts and where the next call
/// goes on, both indices into `string`; none when only delimiters are left (the next call then
/// goes on at the string's end). The delimiter after the token becomes a NUL; the ones before it
/// are left as they are.
fn next_byte_token(string: &mut [u8], delimiters: &[u8]) -> (Option<usize>, usize) {
    let mut start = 0;
    while start < string.len() && delimiters.contains(&string[start]) {
        start += 1;
    }
    if start == string.len() {
        return (None, string.len());
    }
    let mut end = start;
    while end < string.len() && !delimiters.contains(&string[end]) {
        end += 1;
    }
    let next = if end < string.len() {
        string[end] = 0;
        end + 1
    } else {
        end
    };
    (Some(start), next)
}

/// strtok: the next token of `string`, or of the string the calling thread's last call started
/// when `string` is NULL: its first byte not in `delimiters`, the delimiter that ends it made a
/// NUL; NULL when only delimiters are left. The delimiters may change from call to call; each
/// thread goes on where its own last call left off. A NULL string before any call of the
/// thread's answers NULL.
///
/// # Safety
///
/// `string` is null or a writable NUL-terminated string, the thread's place in it valid while it
/// tokenizes; `delimiters` is NUL-terminated.
#[unsafe(export_name = "f2k_export_strtok")]
pub unsafe extern "C" fn strtok(string: *mut u8, delimiters: *const u8) -> *mut u8 {
    let start = if string.is_null() {
        crate::thread::with_data(|data| data.strtok.load(Relaxed)) as *mut u8
    } else {
        string
    };
    if start.is_null() {
        return core::ptr::null_mut();
    }
    // SAFETY: the caller's string it started (its own, writable, or the rest of it the thread's
    // last call left), the call's alone: read to its NUL, then written.
    let length = unsafe { bytes_until_nul(start) }.len();
    // SAFETY: as above.
    let bytes_of = unsafe { core::slice::from_raw_parts_mut(start, length) };
    // SAFETY: the caller's delimiters.
    let delimiters = unsafe { bytes_until_nul(delimiters) };
    let (token, next) = next_byte_token(bytes_of, delimiters);
    let next = start.wrapping_add(next);
    crate::thread::with_data(|data| data.strtok.store(next as usize, Relaxed));
    token.map_or(core::ptr::null_mut(), |at| start.wrapping_add(at))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A NUL-terminated copy of `bytes`.
    fn z(bytes: &[u8]) -> Vec<u8> {
        bytes.iter().copied().chain([0]).collect()
    }

    /// The offset of `found` in `base`, -1 for NULL.
    fn offset<T>(base: *const T, found: *const T) -> isize {
        if found.is_null() {
            -1
        } else {
            // SAFETY: a pointer into the same string.
            unsafe { found.offset_from(base) }
        }
    }

    /// strpbrk: the first byte of the string that is in the set, as its offset; NULL for none.
    #[test]
    fn strpbrk_as_captured() {
        let hay = b"haystack\0";
        let brk = |set: &[u8]| {
            let set = z(set);
            // SAFETY: NUL-terminated strings.
            offset(hay.as_ptr(), unsafe { strpbrk(hay.as_ptr(), set.as_ptr()) })
        };
        assert_eq!([brk(b"k"), brk(b"xyz"), brk(b"")], [7, 2, -1]);
        // The set's order does not matter: the string's earliest byte in the set is answered.
        assert_eq!([brk(b"kt"), brk(b"ay"), brk(b"s"), brk(b"h")], [4, 1, 3, 0]);
        // An empty string finds nothing.
        let empty = b"\0";
        // SAFETY: NUL-terminated strings.
        assert_eq!(
            offset(empty.as_ptr(), unsafe {
                strpbrk(empty.as_ptr(), b"a\0".as_ptr())
            }),
            -1
        );
    }

    /// strspn: the length of the string's first run of bytes that are in the set.
    #[test]
    fn strspn_as_captured() {
        let spn = |s: &[u8], set: &[u8]| {
            let (s, set) = (z(s), z(set));
            // SAFETY: NUL-terminated strings.
            unsafe { strspn(s.as_ptr(), set.as_ptr()) }
        };
        assert_eq!(
            [
                spn(b"123abc", b"0123456789"),
                spn(b"abc123", b"0123456789"),
                spn(b"abc", b"")
            ],
            [3, 0, 0]
        );
        assert_eq!(
            [
                spn(b"", b"a"),
                spn(b"aab", b"ab"),
                spn(b"ba", b"a"),
                spn(b"aaa", b"a")
            ],
            [0, 3, 0, 3]
        );
    }

    /// strtok over "a,b,,c": the tokens, the continuation calls' saved place, NULL at the end,
    /// a NULL string before any call, and a new string resetting the place.
    #[test]
    fn strtok_as_captured() {
        let comma = b",\0";
        // A NULL string before any call of the thread's answers NULL.
        // SAFETY: a NUL-terminated delimiter set.
        assert!(unsafe { strtok(core::ptr::null_mut(), comma.as_ptr()) }.is_null());

        let mut parts = z(b"a,b,,c");
        let base = parts.as_mut_ptr();
        let text = |token: *mut u8| {
            assert!(!token.is_null());
            // SAFETY: a token: NUL-terminated, inside the buffer.
            unsafe { String::from_utf8_lossy(bytes_until_nul(token)).into_owned() }
        };
        // SAFETY: a writable NUL-terminated string, tokenized by this thread alone.
        let first = unsafe { strtok(base, comma.as_ptr()) };
        assert_eq!((offset(base, first), text(first)), (0, "a".to_string()));
        // SAFETY: as above, going on.
        let mut token = unsafe { strtok(core::ptr::null_mut(), comma.as_ptr()) };
        assert_eq!((offset(base, token), text(token)), (2, "b".to_string()));
        // SAFETY: as above.
        token = unsafe { strtok(core::ptr::null_mut(), comma.as_ptr()) };
        assert_eq!((offset(base, token), text(token)), (5, "c".to_string()));
        // Only delimiters left: NULL, and again NULL at the end.
        // SAFETY: as above.
        assert!(unsafe { strtok(core::ptr::null_mut(), comma.as_ptr()) }.is_null());
        // SAFETY: as above.
        assert!(unsafe { strtok(core::ptr::null_mut(), comma.as_ptr()) }.is_null());
        // The delimiter after each token became a NUL; the run before "c" stayed.
        assert_eq!(&parts[..], b"a\0b\0,c\0");

        // A new non-NULL string resets the thread's place.
        let colon = b":\0";
        let mut other = z(b"x:y");
        // SAFETY: as above, a different string.
        assert_eq!(
            text(unsafe { strtok(other.as_mut_ptr(), colon.as_ptr()) }),
            "x"
        );
        // SAFETY: as above, going on in the new string.
        assert_eq!(
            text(unsafe { strtok(core::ptr::null_mut(), colon.as_ptr()) }),
            "y"
        );
        // SAFETY: as above.
        assert!(unsafe { strtok(core::ptr::null_mut(), colon.as_ptr()) }.is_null());
    }
}
