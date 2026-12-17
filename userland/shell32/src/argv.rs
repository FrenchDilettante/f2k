//! shell32's CommandLineToArgvW: a command line split into an argv of UTF-16 strings.
//!
//! The arguments split on whitespace outside double quotes; a quote toggles quoting, and the
//! backslashes before it halve (an even count, the quote itself a delimiter) or halve and escape
//! it (an odd count, the quote itself literal). The argv is one LocalAlloc'd block: its NUL-
//! terminated array of pointers, then the strings; the count goes into the caller's `pnNumArgs`.
//! A command line with no arguments (an empty one) answers the program's own path as argv[0].

use rtl::path::MAX_PATH;

use crate::imports;

/// Whitespace between arguments.
fn is_space(unit: u16) -> bool {
    unit == u16::from(b' ') || unit == u16::from(b'\t')
}

/// One step of a command line's walk: an argument begins, or one of its UTF-16 units is taken.
enum Event {
    Arg,
    Unit(u16),
}

/// Walk the NUL-terminated command line at `cmdline`, splitting it into arguments and handing
/// each step to `step`.
///
/// # Safety
///
/// `cmdline` is the caller's NUL-terminated string.
/// The unit at `p` of the command line being walked.
///
/// # Safety
///
/// `p` lies inside the caller's NUL-terminated string, its NUL included.
unsafe fn peek(p: *const u16) -> u16 {
    // SAFETY: the function's contract.
    unsafe { *p }
}

/// Walk the NUL-terminated command line at `cmdline`, splitting it into arguments and handing
/// each step to `step`.
///
/// # Safety
///
/// `cmdline` is the caller's NUL-terminated string.
unsafe fn walk(cmdline: *const u16, step: &mut dyn FnMut(Event)) {
    let mut p = cmdline;
    loop {
        // SAFETY: the caller's string, walked to its NUL.
        while is_space(unsafe { peek(p) }) {
            p = p.wrapping_add(1);
        }
        // SAFETY: as above.
        if unsafe { peek(p) } == 0 {
            return;
        }
        step(Event::Arg);
        let mut in_quotes = false;
        loop {
            let mut slashes = 0;
            // SAFETY: as above.
            while unsafe { peek(p) } == u16::from(b'\\') {
                slashes += 1;
                p = p.wrapping_add(1);
            }
            // SAFETY: as above.
            if unsafe { peek(p) } == u16::from(b'"') {
                for _ in 0..slashes / 2 {
                    step(Event::Unit(u16::from(b'\\')));
                }
                p = p.wrapping_add(1);
                if slashes % 2 == 1 {
                    // An odd count: the quote is literal, quoting unchanged.
                    step(Event::Unit(u16::from(b'"')));
                } else {
                    in_quotes = !in_quotes;
                }
            } else {
                for _ in 0..slashes {
                    step(Event::Unit(u16::from(b'\\')));
                }
            }
            // SAFETY: as above.
            let c = unsafe { peek(p) };
            if c == 0 || (!in_quotes && is_space(c)) {
                break;
            }
            step(Event::Unit(c));
            p = p.wrapping_add(1);
        }
    }
}

/// CommandLineToArgvW: the command line `cmdline` split into a LocalAlloc'd argv (its NUL-
/// terminated pointer array, then its strings), the argument count into `pnNumArgs`; NULL with
/// ERROR_INVALID_PARAMETER when `pnNumArgs` is NULL, NULL when there is no room. A command line
/// with no arguments answers the program's own path as argv[0].
///
/// # Safety
///
/// `cmdline` is the caller's NUL-terminated string (NULL is dereferenced, as on the platform);
/// `pnNumArgs` is the caller's dword.
#[unsafe(export_name = "f2k_export_CommandLineToArgvW")]
pub unsafe extern "system" fn command_line_to_argv_w(cmdline: usize, pn_num_args: usize) -> usize {
    if pn_num_args == 0 {
        imports::set_last_error(rtl::winerror::ERROR_INVALID_PARAMETER);
        return 0;
    }
    // First pass: the argument count and the strings' total length.
    let mut argc = 0usize;
    let mut total = 0usize;
    // SAFETY: the caller's string.
    unsafe {
        walk(cmdline as *const u16, &mut |step| match step {
            Event::Arg => argc += 1,
            Event::Unit(_) => total += 1,
        })
    };
    // A command line with no arguments: the program's own path as the one argument.
    let mut path = [0u16; MAX_PATH];
    let empty = argc == 0;
    if empty {
        let len = imports::module_file_name(&mut path) as usize;
        argc = 1;
        total = len;
    }
    // The block: the pointer array (NUL-terminated), then the strings (each NUL-terminated).
    let word = core::mem::size_of::<usize>();
    let Some(block) = imports::local_alloc((argc + 1) * word + (total + argc) * 2) else {
        // SAFETY: the caller's dword.
        unsafe { (pn_num_args as *mut u32).write(0) };
        return 0;
    };
    // The block just allocated, of the size computed: its pointer array, then its strings.
    let base = block as *mut u8;
    let strings = base.wrapping_add((argc + 1) * word).cast::<u16>();
    let words = base.cast::<usize>();
    let mut cursor = strings;
    let mut index = 0usize;
    if empty {
        // The program's path as argv[0].
        // SAFETY: the block's first word.
        unsafe { core::ptr::write(words, strings as usize) };
        for unit in &path[..total] {
            // SAFETY: the block's string area, within the size computed.
            unsafe { core::ptr::write(cursor, *unit) };
            cursor = cursor.wrapping_add(1);
        }
        // SAFETY: as above.
        unsafe { core::ptr::write(cursor, 0) };
    } else {
        let mut on_step = |step: Event| match step {
            Event::Arg => {
                if index > 0 {
                    // SAFETY: the block's string area, within the size computed.
                    unsafe { core::ptr::write(cursor, 0) };
                    cursor = cursor.wrapping_add(1);
                }
                // SAFETY: the block's pointer array, within the size computed.
                unsafe { core::ptr::write(words.wrapping_add(index), cursor as usize) };
                index += 1;
            }
            Event::Unit(u) => {
                // SAFETY: the block's string area, within the size computed.
                unsafe { core::ptr::write(cursor, u) };
                cursor = cursor.wrapping_add(1);
            }
        };
        // SAFETY: the caller's string.
        unsafe { walk(cmdline as *const u16, &mut on_step) };
        // Close the last argument.
        // SAFETY: the block's string area, within the size computed.
        unsafe { core::ptr::write(cursor, 0) };
    }
    // The array's NUL terminator.
    // SAFETY: the block's pointer array, within the size computed.
    unsafe { core::ptr::write(words.wrapping_add(argc), 0) };
    // SAFETY: the caller's dword (NULL refused above).
    unsafe { (pn_num_args as *mut u32).write(argc as u32) };
    block
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::imports::host;

    /// Run CommandLineToArgvW on `line` and read the argv back as strings, freeing the block.
    fn argv_of(line: &str) -> Vec<String> {
        let wide: Vec<u16> = line.encode_utf16().chain(core::iter::once(0)).collect();
        let mut count = 0u32;
        // SAFETY: the test's own string and dword.
        let block = unsafe {
            command_line_to_argv_w(wide.as_ptr() as usize, &mut count as *mut u32 as usize)
        };
        assert_ne!(block, 0);
        let mut out = Vec::new();
        // SAFETY: the block the call just made.
        unsafe {
            for i in 0..count as usize {
                let at = *(block as *const usize).add(i);
                assert_ne!(at, 0);
                let mut text = Vec::new();
                let mut p = at as *const u16;
                while *p != 0 {
                    text.push(*p);
                    p = p.add(1);
                }
                out.push(String::from_utf16_lossy(&text));
            }
            // The array is NUL-terminated.
            assert_eq!(*((block as *const usize).add(count as usize)), 0);
            host::LocalFree(block);
        }
        out
    }

    #[test]
    fn plain_quoted_and_whitespace_lines_split() {
        assert_eq!(argv_of("prog.exe a b c"), ["prog.exe", "a", "b", "c"]);
        assert_eq!(argv_of("prog.exe \"a b\" c"), ["prog.exe", "a b", "c"]);
        assert_eq!(
            argv_of("prog.exe  spaced\targs "),
            ["prog.exe", "spaced", "args"]
        );
        assert_eq!(argv_of("\"only\""), ["only"]);
    }

    #[test]
    fn backslash_quote_rules_hold() {
        // One backslash before a quote: the quote is literal.
        assert_eq!(argv_of("prog.exe \"a\\\"b\" c"), ["prog.exe", "a\"b", "c"]);
        // Two backslashes before a quote: one backslash, the quote delimits.
        assert_eq!(argv_of("p \"a\\\\\"b\""), ["p", "a\\b"]);
        // Backslashes away from a quote are literal.
        assert_eq!(argv_of("p a\\\\b"), ["p", "a\\\\b"]);
    }

    #[test]
    fn an_empty_line_answers_the_program_path() {
        assert_eq!(argv_of(""), [host::MODULE_PATH]);
    }

    #[test]
    fn a_null_count_pointer_is_refused_with_invalid_parameter() {
        let wide: Vec<u16> = "prog.exe a\0".encode_utf16().collect();
        // SAFETY: no pointers.
        unsafe { host::SetLastError(0) };
        // SAFETY: the test's own string; the count pointer is NULL.
        let block = unsafe { command_line_to_argv_w(wide.as_ptr() as usize, 0) };
        assert_eq!(block, 0);
        assert_eq!(host::LAST_ERROR.with(|error| error.get()), 87);
    }
}
