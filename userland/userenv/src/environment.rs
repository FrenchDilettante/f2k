//! The environment exports: CreateEnvironmentBlock and DestroyEnvironmentBlock over a small pool
//! of fixed blocks, and ExpandEnvironmentStringsForUserA/W, which expand %VAR% against the process
//! environment, leaving an unknown variable as it is.

use core::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use rtl::winerror::*;

use crate::{anstr, fail, heapless_vec, imports, widestr, SCAN_MAX};

/// The environment blocks the stub hands out: a small pool of fixed buffers, each holding a
/// whole block (a UTF-16 string list ended by an empty string).
const BLOCK_COUNT: usize = 4;
const BLOCK_UNITS: usize = 2048;

static mut BLOCK_STORAGE: [[u16; BLOCK_UNITS]; BLOCK_COUNT] = [[0; BLOCK_UNITS]; BLOCK_COUNT];
static BLOCK_USED: [AtomicBool; BLOCK_COUNT] = [const { AtomicBool::new(false) }; BLOCK_COUNT];

/// The pool's allocation cursor: slots are handed out round-robin, so a block freed and taken
/// again does not come back at the same address — a stale pointer from an earlier create then
/// matches a free slot, not the new owner's.
static NEXT_SLOT: AtomicUsize = AtomicUsize::new(0);

/// One environment block from the pool, empty (a UTF-16 string list ended by an empty string), or
/// null when the pool is out.
fn take_block() -> *mut u16 {
    let start = NEXT_SLOT.load(Ordering::Relaxed) % BLOCK_COUNT;
    for offset in 0..BLOCK_COUNT {
        let slot = (start + offset) % BLOCK_COUNT;
        if BLOCK_USED[slot]
            .compare_exchange(false, true, Ordering::Relaxed, Ordering::Relaxed)
            .is_ok()
        {
            NEXT_SLOT.store(slot + 1, Ordering::Relaxed);
            // SAFETY: the pool's own storage; the slot is ours until released.
            let block = unsafe { &mut *core::ptr::addr_of_mut!(BLOCK_STORAGE) }[slot].as_mut_ptr();
            // SAFETY: the slot is ours.
            unsafe { *block = 0 };
            // SAFETY: as above.
            unsafe { *block.wrapping_add(1) = 0 };
            return block;
        }
    }
    core::ptr::null_mut()
}

/// CreateEnvironmentBlock: build the user's environment block. A null token means the current
/// user, and the stub creates the block empty; a non-null token is one it cannot validate, so the
/// block is handed out but the call refuses with ERROR_ENVVAR_NOT_FOUND.
///
/// # Safety
///
/// `pp_environment` is writable or null.
#[unsafe(export_name = "f2k_export_CreateEnvironmentBlock")]
pub unsafe extern "system" fn create_environment_block(
    pp_environment: *mut *mut u16,
    h_token: u32,
    _b_inherit: u32,
) -> u32 {
    if pp_environment.is_null() {
        return fail(ERROR_INVALID_PARAMETER);
    }
    let block = take_block();
    if block.is_null() {
        return fail(ERROR_NOT_ENOUGH_MEMORY);
    }
    // SAFETY: the caller's out parameter, the contract.
    unsafe { *pp_environment = block };
    if h_token != 0 {
        return fail(ERROR_ENVVAR_NOT_FOUND);
    }
    1
}

/// DestroyEnvironmentBlock: release a block CreateEnvironmentBlock handed out. A null block
/// refuses with ERROR_INVALID_PARAMETER; anything else succeeds.
///
/// # Safety
///
/// `p_environment` is the block the call created, or any pointer.
#[unsafe(export_name = "f2k_export_DestroyEnvironmentBlock")]
pub unsafe extern "system" fn destroy_environment_block(p_environment: *mut u16) -> u32 {
    if p_environment.is_null() {
        return fail(ERROR_INVALID_PARAMETER);
    }
    // SAFETY: the pool's own storage.
    let storage = unsafe { &*core::ptr::addr_of!(BLOCK_STORAGE) };
    for (slot, block) in storage.iter().enumerate() {
        if block.as_ptr() == p_environment {
            // Only release a slot that is in use: a stale pointer from an earlier create must
            // not free the block now owned by another caller.
            let _ = BLOCK_USED[slot].compare_exchange(
                true,
                false,
                Ordering::Relaxed,
                Ordering::Relaxed,
            );
        }
    }
    1
}

/// The expansion buffer's room, in units: an expansion past it refuses with
/// ERROR_INSUFFICIENT_BUFFER (the source scan's bound is [`SCAN_MAX`], the same).
const EXPAND_MAX: usize = SCAN_MAX;

/// The longest variable name looked up during an expansion.
const NAME_MAX: usize = 128;

/// Look a variable up in the process environment, as a wide string without its NUL: the value,
/// or none when the variable is not set (or does not fit the buffer).
fn lookup_wide(name: &[u16]) -> Option<heapless_vec::Vec<u16>> {
    let mut wide_name = heapless_vec::Vec::new();
    for &c in name {
        wide_name.push(c);
    }
    wide_name.push(0);
    let mut value = [0u16; EXPAND_MAX];
    // SAFETY: the name is NUL-terminated; the buffer holds EXPAND_MAX wide characters.
    let found = unsafe {
        imports::get_environment_variable_w(
            wide_name.as_ptr(),
            value.as_mut_ptr(),
            EXPAND_MAX as u32,
        )
    };
    if found == 0 || found as usize > EXPAND_MAX {
        return None;
    }
    let mut out = heapless_vec::Vec::new();
    for &c in &value[..found as usize - 1] {
        out.push(c);
    }
    Some(out)
}

/// Push `c` at `len`, or fail the expansion when the buffer is full.
macro_rules! push {
    ($out:expr, $len:expr, $c:expr) => {
        if $len >= $out.len() {
            return None;
        }
        $out[$len] = $c;
        $len += 1;
    };
}

/// Expand `src` (wide) into `out`, looking each %NAME% up in the process environment; an unknown
/// variable keeps its %NAME% as it is. The expanded length without the NUL, or None when it does
/// not fit in `out`.
fn expand_wide(src: &[u16], out: &mut [u16]) -> Option<usize> {
    let mut len = 0usize;
    let mut i = 0usize;
    while i < src.len() {
        if src[i] == '%' as u16 {
            let start = i + 1;
            let mut end = start;
            while end < src.len() && src[end] != '%' as u16 {
                end += 1;
            }
            if end > start && end < src.len() && end - start < NAME_MAX {
                match lookup_wide(&src[start..end]) {
                    Some(value) => {
                        for &c in value.as_slice() {
                            push!(out, len, c);
                        }
                    }
                    None => {
                        for &c in &src[i..=end] {
                            push!(out, len, c);
                        }
                    }
                }
                i = end + 1;
                continue;
            }
        }
        push!(out, len, src[i]);
        i += 1;
    }
    Some(len)
}

/// Expand `src` (ANSI) into `out` (bytes): as [`expand_wide`], the names widened for the lookup and
/// the values narrowed back.
fn expand_ansi(src: &[u8], out: &mut [u8]) -> Option<usize> {
    let mut len = 0usize;
    let mut i = 0usize;
    while i < src.len() {
        if src[i] == b'%' {
            let start = i + 1;
            let mut end = start;
            while end < src.len() && src[end] != b'%' {
                end += 1;
            }
            if end > start && end < src.len() && end - start < NAME_MAX {
                let mut name = heapless_vec::Vec::new();
                for &b in &src[start..end] {
                    name.push(b as u16);
                }
                match lookup_wide(name.as_slice()) {
                    Some(value) => {
                        for &c in value.as_slice() {
                            let byte = if c < 256 { c as u8 } else { b'?' };
                            push!(out, len, byte);
                        }
                    }
                    None => {
                        for &c in &src[i..=end] {
                            push!(out, len, c);
                        }
                    }
                }
                i = end + 1;
                continue;
            }
        }
        push!(out, len, src[i]);
        i += 1;
    }
    Some(len)
}

/// ExpandEnvironmentStringsForUserW: expand the source for the token's user (a null token: the
/// current one) into the destination. The W form answers TRUE when the buffer fit, 0 with
/// ERROR_INSUFFICIENT_BUFFER when it did not.
///
/// # Safety
///
/// `lp_src` is a NUL-terminated wide string or null; `lp_dest` holds `n_size` wide characters or
/// is null.
#[unsafe(export_name = "f2k_export_ExpandEnvironmentStringsForUserW")]
pub unsafe extern "system" fn expand_environment_strings_for_user_w(
    h_token: u32,
    lp_src: *const u16,
    lp_dest: *mut u16,
    n_size: u32,
) -> u32 {
    if lp_src.is_null() || lp_dest.is_null() {
        return fail(ERROR_INVALID_PARAMETER);
    }
    if h_token != 0 {
        return fail(ERROR_ENVVAR_NOT_FOUND);
    }
    // SAFETY: the caller's source string, the contract.
    let src = match unsafe { widestr(lp_src) } {
        Some(src) => src,
        None => return fail(ERROR_INSUFFICIENT_BUFFER),
    };
    let mut expanded = [0u16; EXPAND_MAX];
    let len = match expand_wide(src.as_slice(), &mut expanded) {
        Some(len) => len,
        None => return fail(ERROR_INSUFFICIENT_BUFFER),
    };
    if n_size < len as u32 + 1 {
        return fail(ERROR_INSUFFICIENT_BUFFER);
    }
    // SAFETY: the caller's destination holds n_size wide characters.
    unsafe { core::ptr::copy_nonoverlapping(expanded.as_ptr(), lp_dest, len) };
    // SAFETY: as above.
    unsafe { *lp_dest.wrapping_add(len) = 0 };
    1
}

/// ExpandEnvironmentStringsForUserA: as the W call, ANSI, answering the expanded length with the
/// NUL when the buffer fit.
///
/// # Safety
///
/// `lp_src` is a NUL-terminated ANSI string or null; `lp_dest` holds `n_size` bytes or is null.
#[unsafe(export_name = "f2k_export_ExpandEnvironmentStringsForUserA")]
pub unsafe extern "system" fn expand_environment_strings_for_user_a(
    h_token: u32,
    lp_src: *const u8,
    lp_dest: *mut u8,
    n_size: u32,
) -> u32 {
    if lp_src.is_null() || lp_dest.is_null() {
        return fail(ERROR_INVALID_PARAMETER);
    }
    if h_token != 0 {
        return fail(ERROR_ENVVAR_NOT_FOUND);
    }
    // SAFETY: the caller's source string, the contract.
    let src = match unsafe { anstr(lp_src) } {
        Some(src) => src,
        None => return fail(ERROR_INSUFFICIENT_BUFFER),
    };
    let mut expanded = [0u8; EXPAND_MAX];
    let len = match expand_ansi(src.as_slice(), &mut expanded) {
        Some(len) => len,
        None => return fail(ERROR_INSUFFICIENT_BUFFER),
    };
    if n_size < len as u32 + 1 {
        return fail(ERROR_INSUFFICIENT_BUFFER);
    }
    // SAFETY: the caller's destination holds n_size bytes.
    unsafe { core::ptr::copy_nonoverlapping(expanded.as_ptr(), lp_dest, len) };
    // SAFETY: as above.
    unsafe { *lp_dest.wrapping_add(len) = 0 };
    len as u32 + 1
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::imports::host::{ENV, LAST_ERROR};

    /// The block pool is a static shared by the tests' threads: the pool tests serialize on this.
    static POOL_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    fn last_error() -> u32 {
        LAST_ERROR.with(|error| error.get())
    }

    fn reset() {
        LAST_ERROR.with(|error| error.set(0));
        ENV.with(|env| env.borrow_mut().clear());
    }

    fn wide(text: &str) -> Vec<u16> {
        text.encode_utf16().chain(core::iter::once(0)).collect()
    }

    fn narrow(text: &[u16]) -> String {
        String::from_utf16_lossy(&text[..text.iter().position(|&c| c == 0).unwrap_or(text.len())])
    }

    /// CreateEnvironmentBlock/DestroyEnvironmentBlock: a null out pointer refuses with
    /// ERROR_INVALID_PARAMETER; a null token gets an empty block; a non-null token's call hands
    /// the block out but refuses with ERROR_ENVVAR_NOT_FOUND; DestroyEnvironmentBlock of null
    /// refuses with ERROR_INVALID_PARAMETER, of anything else succeeds.
    #[test]
    fn environment_blocks_are_created_and_destroyed() {
        reset();
        let _guard = POOL_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let mut env: *mut u16 = core::ptr::null_mut();
        // SAFETY: the out pointer is the call's contract.
        unsafe {
            assert_eq!(create_environment_block(&mut env, 0, 0), 1);
            assert!(!env.is_null());
            assert_eq!(*env, 0, "an empty block begins with the empty string");
            assert_eq!(*env.add(1), 0, "and ends it");
            assert_eq!(destroy_environment_block(env), 1);

            env = core::ptr::null_mut();
            assert_eq!(create_environment_block(&mut env, 0, 1), 1);
            assert!(!env.is_null());
            assert_eq!(destroy_environment_block(env), 1);

            env = core::ptr::null_mut();
            assert_eq!(create_environment_block(&mut env, 0x1234, 0), 0);
            assert_eq!(last_error(), ERROR_ENVVAR_NOT_FOUND);
            assert!(!env.is_null(), "the block is handed out even on refusal");
            // The caller contract on a refused create: the block is handed out, so the caller
            // still destroys it.
            assert_eq!(destroy_environment_block(env), 1);

            assert_eq!(create_environment_block(core::ptr::null_mut(), 0, 0), 0);
            assert_eq!(last_error(), ERROR_INVALID_PARAMETER);

            assert_eq!(destroy_environment_block(core::ptr::null_mut()), 0);
            assert_eq!(last_error(), ERROR_INVALID_PARAMETER);
            assert_eq!(destroy_environment_block(0x1234 as *mut u16), 1);
        }
    }

    /// A refused create (a non-null token) still marks its pool slot used: the block is handed
    /// out, and only the pool's remaining slots answer further creates — the fourth create past
    /// a refused one finds the pool out.
    #[test]
    fn a_refused_create_still_takes_a_pool_slot() {
        reset();
        let _guard = POOL_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let mut refused: *mut u16 = core::ptr::null_mut();
        // SAFETY: the out pointer is the call's contract.
        unsafe {
            assert_eq!(create_environment_block(&mut refused, 0x1234, 0), 0);
            assert_eq!(last_error(), ERROR_ENVVAR_NOT_FOUND);
            assert!(!refused.is_null(), "the block is handed out on refusal");

            let mut taken = [core::ptr::null_mut(); BLOCK_COUNT];
            let mut count = 0;
            for slot in taken.iter_mut() {
                let mut env: *mut u16 = core::ptr::null_mut();
                if create_environment_block(&mut env, 0, 0) == 1 {
                    *slot = env;
                    count += 1;
                }
            }
            assert_eq!(
                count,
                BLOCK_COUNT - 1,
                "the refused create's slot stays used"
            );
            for env in taken.iter().filter(|p| !p.is_null()) {
                assert_eq!(destroy_environment_block(*env), 1);
            }
            // Per the caller contract, the refused call's block is destroyed too.
            assert_eq!(destroy_environment_block(refused), 1);
        }
    }

    /// A stale pointer from an earlier create does not free the block's new owner's slot:
    /// create, destroy, create again (the slot is reused), then destroy the stale pointer — the
    /// second owner's slot stays in use, so only the pool's other slots answer further creates.
    #[test]
    fn a_stale_destroy_does_not_free_the_new_owner() {
        reset();
        let _guard = POOL_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        // SAFETY: the out pointers are the calls' contracts.
        unsafe {
            let mut first: *mut u16 = core::ptr::null_mut();
            assert_eq!(create_environment_block(&mut first, 0, 0), 1);
            assert_eq!(destroy_environment_block(first), 1);

            let mut second: *mut u16 = core::ptr::null_mut();
            assert_eq!(create_environment_block(&mut second, 0, 0), 1);
            assert_ne!(
                second, first,
                "the freed slot is not handed out again at once"
            );

            assert_eq!(
                destroy_environment_block(first),
                1,
                "a stale pointer still succeeds"
            );

            let mut taken = [core::ptr::null_mut(); BLOCK_COUNT];
            let mut count = 0;
            for slot in taken.iter_mut() {
                let mut env: *mut u16 = core::ptr::null_mut();
                if create_environment_block(&mut env, 0, 0) == 1 {
                    *slot = env;
                    count += 1;
                }
            }
            assert_eq!(
                count,
                BLOCK_COUNT - 1,
                "the second owner's slot is still in use"
            );
            for env in taken.iter().filter(|p| !p.is_null()) {
                assert_eq!(destroy_environment_block(*env), 1);
            }
            assert_eq!(destroy_environment_block(second), 1);
        }
    }

    /// ExpandEnvironmentStringsForUser: fixed text and an unknown %VAR% (left as it is), a known
    /// variable from the process environment expanded, a short buffer refused with
    /// ERROR_INSUFFICIENT_BUFFER, null source/destination with ERROR_INVALID_PARAMETER, a non-null
    /// token with ERROR_ENVVAR_NOT_FOUND. The A form answers the expanded length with the NUL, the
    /// W form TRUE.
    #[test]
    fn expand_environment_strings_for_user_expands() {
        reset();
        ENV.with(|env| {
            let name: Vec<u16> = "F2K_TEST".encode_utf16().collect();
            let value: Vec<u16> = "val".encode_utf16().collect();
            env.borrow_mut().insert(name, value);
        });
        let src = wide("f2k-no-vars-here");
        let var = wide("%F2K_NO_SUCH_VAR%");
        let known = wide("%F2K_TEST%!");
        let mut dest = [0u16; 64];
        // SAFETY: the strings and buffers are the call's contract.
        unsafe {
            assert_eq!(
                expand_environment_strings_for_user_w(0, src.as_ptr(), dest.as_mut_ptr(), 64),
                1
            );
            assert_eq!(narrow(&dest), "f2k-no-vars-here");

            assert_eq!(
                expand_environment_strings_for_user_w(0, var.as_ptr(), dest.as_mut_ptr(), 64),
                1
            );
            assert_eq!(
                narrow(&dest),
                "%F2K_NO_SUCH_VAR%",
                "an unknown variable stays"
            );

            assert_eq!(
                expand_environment_strings_for_user_w(0, known.as_ptr(), dest.as_mut_ptr(), 64),
                1
            );
            assert_eq!(narrow(&dest), "val!", "a known variable expands");

            assert_eq!(
                expand_environment_strings_for_user_w(0, src.as_ptr(), dest.as_mut_ptr(), 2),
                0
            );
            assert_eq!(last_error(), ERROR_INSUFFICIENT_BUFFER);

            assert_eq!(
                expand_environment_strings_for_user_w(0, src.as_ptr(), core::ptr::null_mut(), 64),
                0
            );
            assert_eq!(last_error(), ERROR_INVALID_PARAMETER);

            assert_eq!(
                expand_environment_strings_for_user_w(0, core::ptr::null(), dest.as_mut_ptr(), 64),
                0
            );
            assert_eq!(last_error(), ERROR_INVALID_PARAMETER);

            assert_eq!(
                expand_environment_strings_for_user_w(0x1234, src.as_ptr(), dest.as_mut_ptr(), 64),
                0
            );
            assert_eq!(last_error(), ERROR_ENVVAR_NOT_FOUND);
        }

        let src_a = b"f2k-no-vars-here\0";
        let var_a = b"%F2K_NO_SUCH_VAR%\0";
        let mut dest_a = [0u8; 64];
        // SAFETY: as above, ANSI.
        unsafe {
            assert_eq!(
                expand_environment_strings_for_user_a(0, src_a.as_ptr(), dest_a.as_mut_ptr(), 64),
                17
            );
            assert_eq!(&dest_a[..16], b"f2k-no-vars-here");

            assert_eq!(
                expand_environment_strings_for_user_a(0, var_a.as_ptr(), dest_a.as_mut_ptr(), 64),
                18
            );
            assert_eq!(&dest_a[..17], b"%F2K_NO_SUCH_VAR%");

            assert_eq!(
                expand_environment_strings_for_user_a(0, src_a.as_ptr(), dest_a.as_mut_ptr(), 2),
                0
            );
            assert_eq!(last_error(), ERROR_INSUFFICIENT_BUFFER);

            assert_eq!(
                expand_environment_strings_for_user_a(
                    0x1234,
                    src_a.as_ptr(),
                    dest_a.as_mut_ptr(),
                    64
                ),
                0
            );
            assert_eq!(last_error(), ERROR_ENVVAR_NOT_FOUND);
        }
    }

    /// A source with no NUL within the scan bound refuses with ERROR_INSUFFICIENT_BUFFER in both
    /// forms, instead of reading past the bound; one just inside the bound still expands.
    #[test]
    fn an_over_long_source_refuses() {
        reset();
        let long_w: Vec<u16> = vec![b'a' as u16; SCAN_MAX + 8];
        let long_a: Vec<u8> = vec![b'a'; SCAN_MAX + 8];
        let mut dest = [0u16; 64];
        let mut dest_a = [0u8; 64];
        // SAFETY: the buffers are the calls' contracts.
        unsafe {
            assert_eq!(
                expand_environment_strings_for_user_w(0, long_w.as_ptr(), dest.as_mut_ptr(), 64),
                0
            );
            assert_eq!(last_error(), ERROR_INSUFFICIENT_BUFFER);
            assert_eq!(
                expand_environment_strings_for_user_a(0, long_a.as_ptr(), dest_a.as_mut_ptr(), 64),
                0
            );
            assert_eq!(last_error(), ERROR_INSUFFICIENT_BUFFER);
        }

        let bound_w: Vec<u16> = [vec![b'a' as u16; SCAN_MAX - 1], vec![0]].concat();
        let bound_a: Vec<u8> = [vec![b'a'; SCAN_MAX - 1], vec![0]].concat();
        let mut big_w = [0u16; SCAN_MAX];
        let mut big_a = [0u8; SCAN_MAX];
        // SAFETY: as above, with a buffer of the bound.
        unsafe {
            assert_eq!(
                expand_environment_strings_for_user_w(
                    0,
                    bound_w.as_ptr(),
                    big_w.as_mut_ptr(),
                    SCAN_MAX as u32
                ),
                1
            );
            assert_eq!(
                expand_environment_strings_for_user_a(
                    0,
                    bound_a.as_ptr(),
                    big_a.as_mut_ptr(),
                    SCAN_MAX as u32
                ),
                SCAN_MAX as u32
            );
        }
    }
}
