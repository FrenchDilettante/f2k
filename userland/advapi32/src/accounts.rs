//! The account lookups: LookupAccountNameA/W, LookupAccountSidA/W, GetWindowsAccountDomainSid,
//! GetSiteSidFromToken and GetMangledSiteSid, as Windows 2000's advapi32 answers them on a machine
//! with no account database behind the well-known names: the well-known names resolve to their
//! SIDs and back, everything else is ERROR_NONE_MAPPED, and there is no account domain or site
//! SID to find (the domain of a well-known account is the empty string).
//!
//! The exports make the caller's buffers and places [`OutBuf`]s and [`Out`]s on entry (a buffer
//! the length of the answer, written only when the caller's count says it has room for it).

use rtl::array_vec::ArrayVec;
use rtl::edge::{InStr, InWStr, OutBuf};
use rtl::winerror::{ERROR_INSUFFICIENT_BUFFER, ERROR_INVALID_SID, ERROR_IO_PENDING};

use crate::imports::{self as nt};
use crate::sd::build::{kind_name, kind_of_sid, name_kind, wide_name_kind};
use crate::sid::{
    caller_sid,
    sid_len,
    sid_parts_bytes,
    well_known_sid,
    ERROR_NONE_MAPPED,
    MAX_SUB_AUTHORITIES,
    SID_HEADER,
};
use crate::Out;

// The Win32 error GetWindowsAccountDomainSid reports for an account with no domain behind it
// (rtl::winerror does not carry it), by its public value.
const ERROR_NO_ACCOUNT_DOMAIN: u32 = 1257;
// The HRESULT GetMangledSiteSid returns for a SID that is no site SID: the win32 ERROR_INVALID_SID
// wrapped as an HRESULT.
const HRESULT_FROM_INVALID_SID: u32 = 0x8007_0539;
// SidTypeWellKnownGroup: the account type a well-known account answers a lookup with.
const SID_TYPE_WELL_KNOWN_GROUP: u32 = 5;

/// The most bytes a SID takes: its header and the most sub-authorities.
const SID_MAX: usize = SID_HEADER + 4 * MAX_SUB_AUTHORITIES;

/// The SID bytes of a well-known kind.
fn well_known_bytes(kind: u32) -> Option<ArrayVec<u8, SID_MAX>> {
    let parts = well_known_sid(kind, None)?;
    let mut bytes = ArrayVec::new();
    bytes.try_extend_default(sid_len(parts.count)).ok()?;
    sid_parts_bytes(&parts, &mut bytes);
    Some(bytes)
}

/// The account name of the well-known SID `sid`, if it is one.
fn account_name(sid: &[u8]) -> Option<&'static str> {
    // The kind came from the well-known names, so it has a name.
    kind_of_sid(sid).map(|kind| kind_name(kind).expect("a kind of the names has a name"))
}

/// A failed lookup: the last error `error`, FALSE.
fn failed(error: u32) -> u32 {
    nt::set_last_error(error);
    0
}

/// The caller's places a lookup answers in besides its buffer: the buffer's count, the referenced
/// domain's buffer (the room of its terminator alone) and count, and the account type.
struct Places<'a> {
    count: Option<Out<'a, u32>>,
    domain: Option<OutBuf<'a, u8>>,
    cch_domain: Option<Out<'a, u32>>,
    pe_use: Option<Out<'a, u32>>,
}

impl Places<'_> {
    /// The places at the caller's pointers, the domain buffer a wide one when `wide` is.
    ///
    /// # Safety
    ///
    /// Each pointer is null or the caller's (at any alignment): `count`, `cch_domain` and `pe_use`
    /// dwords the call may read and write, `domain` the room of a terminator (two bytes wide, one
    /// narrow).
    unsafe fn new(
        wide: bool,
        count: *mut u32,
        domain: *mut u8,
        cch_domain: *mut u32,
        pe_use: *mut u32,
    ) -> Self {
        // SAFETY: the caller's contract, each place.
        let place = |at| unsafe { Out::optional(at) };
        Places {
            count: place(count),
            // SAFETY: as above.
            domain: unsafe { OutBuf::optional(domain, 1 + usize::from(wide)) },
            cch_domain: place(cch_domain),
            pe_use: place(pe_use),
        }
    }

    /// The answer of `needed` (in the count's units) into `buffer` by `fill`, when the buffer is
    /// given and the count (when given) says it has room: TRUE, the count `needed`, the empty
    /// domain, the well-known group's type and the last error `last_error`. Without room: the
    /// count `needed` and the empty domain, ERROR_INSUFFICIENT_BUFFER and FALSE.
    fn answer(
        mut self,
        buffer: Option<OutBuf<'_, u8>>,
        needed: usize,
        last_error: u32,
        fill: impl FnOnce(&mut OutBuf<'_, u8>),
    ) -> u32 {
        let needed = needed as u32;
        let room = buffer.is_some() && self.count.as_ref().is_none_or(|n| n.get() >= needed);
        let mut buffer = buffer.filter(|_| room);
        if let Some(buffer) = buffer.as_mut() {
            fill(buffer);
        }
        if let Some(count) = self.count.as_mut() {
            count.set(needed);
        }
        if let Some(domain) = self.domain.as_mut() {
            let terminator = domain.len();
            domain.put(&[0, 0][..terminator]);
        }
        if let Some(cch) = self.cch_domain.as_mut() {
            cch.set(1);
        }
        if buffer.is_none() {
            return failed(ERROR_INSUFFICIENT_BUFFER);
        }
        if let Some(use_) = self.pe_use.as_mut() {
            use_.set(SID_TYPE_WELL_KNOWN_GROUP);
        }
        nt::set_last_error(last_error);
        1
    }
}

/// The body of LookupAccountNameA/W: the well-known `kind`'s SID into the caller's `sid` buffer
/// (see [`Places::answer`]), the last error ERROR_SUCCESS; ERROR_NONE_MAPPED for no such account.
///
/// # Safety
///
/// `sid` is null or the caller's buffer, of the size `count` says; the places as
/// [`Places::new`]'s.
unsafe fn lookup_name(
    wide: bool,
    kind: Option<u32>,
    sid: *mut u8,
    count: *mut u32,
    domain: *mut u8,
    cch_domain: *mut u32,
    pe_use: *mut u32,
) -> u32 {
    let Some(bytes) = kind.and_then(well_known_bytes) else {
        return failed(ERROR_NONE_MAPPED);
    };
    // SAFETY: the caller's contract: the SID's bytes, written when the count says they fit.
    let sid = unsafe { OutBuf::optional(sid, bytes.len()) };
    // SAFETY: the caller's contract.
    let places = unsafe { Places::new(wide, count, domain, cch_domain, pe_use) };
    places.answer(sid, bytes.len(), 0, |buffer| buffer.put(&bytes))
}

/// LookupAccountNameA: the well-known account `name` (a narrow string) resolved to its SID.
///
/// # Safety
///
/// The pointers are the caller's, as the export's kinds say.
#[unsafe(export_name = "f2k_export_LookupAccountNameA")]
pub unsafe extern "system" fn lookup_account_name_a(
    system: *const u8,
    name: *const u8,
    sid: *mut u8,
    cb_sid: *mut u32,
    domain: *mut u8,
    cch_domain: *mut u32,
    pe_use: *mut u32,
) -> u32 {
    let _ = system;
    // SAFETY: the caller's name.
    let name = unsafe { InStr::optional(name) };
    let kind = name.and_then(|name| name_kind(name.bytes()));
    // SAFETY: the caller's buffers and places.
    unsafe { lookup_name(false, kind, sid, cb_sid, domain, cch_domain, pe_use) }
}

/// LookupAccountNameW: as [`lookup_account_name_a`], for a wide name and wide domain buffer.
///
/// # Safety
///
/// The pointers are the caller's, as the export's kinds say.
#[unsafe(export_name = "f2k_export_LookupAccountNameW")]
pub unsafe extern "system" fn lookup_account_name_w(
    system: *const u16,
    name: *const u16,
    sid: *mut u8,
    cb_sid: *mut u32,
    domain: *mut u16,
    cch_domain: *mut u32,
    pe_use: *mut u32,
) -> u32 {
    let _ = system;
    // SAFETY: the caller's name.
    let name = unsafe { InWStr::optional(name) };
    let kind = name.and_then(|name| wide_name_kind(name.units()));
    // SAFETY: the caller's buffers and places.
    unsafe { lookup_name(true, kind, sid, cb_sid, domain.cast(), cch_domain, pe_use) }
}

/// LookupAccountSidA: the account name of the SID `sid` (a narrow name out) and its terminator
/// (see [`Places::answer`]), the last error ERROR_IO_PENDING; ERROR_NONE_MAPPED for a SID no
/// well-known account holds.
///
/// # Safety
///
/// The pointers are the caller's, as the export's kinds say.
#[unsafe(export_name = "f2k_export_LookupAccountSidA")]
pub unsafe extern "system" fn lookup_account_sid_a(
    system: *const u8,
    sid: *const u8,
    name: *mut u8,
    cch_name: *mut u32,
    domain: *mut u8,
    cch_domain: *mut u32,
    pe_use: *mut u32,
) -> u32 {
    let _ = system;
    // SAFETY: the caller's SID.
    let Some(sid) = (unsafe { caller_sid(sid) }) else {
        return failed(ERROR_INVALID_SID);
    };
    let Some(text) = account_name(sid) else {
        return failed(ERROR_NONE_MAPPED);
    };
    // SAFETY: the caller's name buffer, written when its count says the name fits, and places.
    let name = unsafe { OutBuf::optional(name, text.len() + 1) };
    // SAFETY: as above.
    let places = unsafe { Places::new(false, cch_name, domain, cch_domain, pe_use) };
    places.answer(name, text.len() + 1, ERROR_IO_PENDING, |buffer| {
        buffer.put(text.as_bytes());
        buffer.set(text.len(), 0);
    })
}

/// LookupAccountSidW: as [`lookup_account_sid_a`], for a wide name and domain buffer (the counts
/// in units).
///
/// # Safety
///
/// The pointers are the caller's, as the export's kinds say.
#[unsafe(export_name = "f2k_export_LookupAccountSidW")]
pub unsafe extern "system" fn lookup_account_sid_w(
    system: *const u16,
    sid: *const u8,
    name: *mut u16,
    cch_name: *mut u32,
    domain: *mut u16,
    cch_domain: *mut u32,
    pe_use: *mut u32,
) -> u32 {
    let _ = system;
    // SAFETY: the caller's SID.
    let Some(sid) = (unsafe { caller_sid(sid) }) else {
        return failed(ERROR_INVALID_SID);
    };
    let Some(text) = account_name(sid) else {
        return failed(ERROR_NONE_MAPPED);
    };
    let needed = text.encode_utf16().count() + 1;
    // SAFETY: the caller's name buffer, written when its count says the name fits, and places.
    let name = unsafe { OutBuf::optional(name.cast(), 2 * needed) };
    // SAFETY: as above.
    let places = unsafe { Places::new(true, cch_name, domain.cast(), cch_domain, pe_use) };
    places.answer(name, needed, ERROR_IO_PENDING, |buffer| {
        for (index, unit) in text.encode_utf16().chain([0]).enumerate() {
            buffer.put_at(2 * index, &unit.to_le_bytes());
        }
    })
}

/// GetWindowsAccountDomainSid: no account domain in F2K, so no domain SID for any account: the
/// last error 1257 and FALSE, the out places untouched.
///
/// # Safety
///
/// `sid` is null or a SID the call may read; the out pointers the caller's places.
#[unsafe(export_name = "f2k_export_GetWindowsAccountDomainSid")]
pub unsafe extern "system" fn get_windows_account_domain_sid(
    sid: *const u8,
    domain_sid: *mut u8,
    cb_domain_sid: *mut u32,
) -> u32 {
    let _ = (domain_sid, cb_domain_sid);
    // SAFETY: the caller's SID.
    match unsafe { caller_sid(sid) } {
        Some(_) => failed(ERROR_NO_ACCOUNT_DOMAIN),
        None => failed(ERROR_INVALID_SID),
    }
}

/// GetSiteSidFromToken: F2K's tokens carry no site SID: success with none found, the last error
/// and the out place untouched (the caller's place is not read or written).
#[unsafe(export_name = "f2k_export_GetSiteSidFromToken")]
pub extern "system" fn get_site_sid_from_token(token: u32, site_sid: *mut u8) -> u32 {
    let _ = (token, site_sid);
    0
}

/// GetMangledSiteSid: no site SID to mangle: the HRESULT of ERROR_INVALID_SID, the last error and
/// the out place untouched.
///
/// # Safety
///
/// `sid` is null or a SID the call may read; `mangled` the caller's place for the mangled SID.
#[unsafe(export_name = "f2k_export_GetMangledSiteSid")]
pub unsafe extern "system" fn get_mangled_site_sid(sid: *const u8, mangled: *mut u8) -> u32 {
    let _ = mangled;
    // SAFETY: the caller's SID, read where the call reads it.
    let _ = unsafe { caller_sid(sid) };
    HRESULT_FROM_INVALID_SID
}

#[cfg(test)]
mod tests {
    use rtl::testing::sec::sid;
    use rtl::testing::wide_z;

    use super::*;
    use crate::testkit::{arm, last_error};

    /// LookupAccountNameA for a well-known name: the size query reports the SID's size and the
    /// domain's one unit and leaves the account type untouched; with room the SID is written, the
    /// type is the well-known group, and the last error is ERROR_SUCCESS.
    #[test]
    fn lookup_account_name_a_resolves_everyone() {
        let name = b"Everyone\0";
        let mut buffer = vec![0xCCu8; 64];
        let mut cb: u32 = 0;
        let mut dom = vec![0xCCu8; 128];
        let mut cch: u32 = 0;
        let mut use_: u32 = 0xF2F2;
        arm();
        let ret = unsafe {
            lookup_account_name_a(
                core::ptr::null(),
                name.as_ptr(),
                core::ptr::null_mut(),
                &mut cb,
                dom.as_mut_ptr(),
                &mut cch,
                &mut use_,
            )
        };
        assert_eq!(ret, 0);
        assert_eq!(last_error(), ERROR_INSUFFICIENT_BUFFER);
        assert_eq!(cb, 12, "S-1-1-0's size");
        assert_eq!(cch, 1);
        assert_eq!(dom[0], 0, "the empty domain");
        assert_eq!(use_, 0xF2F2, "the type untouched");

        let mut cb: u32 = 64;
        arm();
        let ret = unsafe {
            lookup_account_name_a(
                core::ptr::null(),
                name.as_ptr(),
                buffer.as_mut_ptr(),
                &mut cb,
                dom.as_mut_ptr(),
                &mut cch,
                &mut use_,
            )
        };
        assert_eq!(ret, 1);
        assert_eq!(last_error(), 0);
        assert_eq!(&buffer[..12], &sid(1, &[0])[..], "S-1-1-0 written");
        assert_eq!(cb, 12);
        assert_eq!(use_, SID_TYPE_WELL_KNOWN_GROUP);

        // The wide form resolves the wide name.
        let wname = wide_z("Everyone");
        let mut cb: u32 = 64;
        let mut domw = vec![0xCCu16; 128];
        let mut cch: u32 = 128;
        arm();
        let ret = unsafe {
            lookup_account_name_w(
                core::ptr::null(),
                wname.as_ptr(),
                buffer.as_mut_ptr(),
                &mut cb,
                domw.as_mut_ptr(),
                &mut cch,
                &mut use_,
            )
        };
        assert_eq!(ret, 1);
        assert_eq!(last_error(), 0);
        assert_eq!(&buffer[..12], &sid(1, &[0])[..]);
        assert_eq!(domw[0], 0);
        assert_eq!(cch, 1);

        // An unknown name maps to nothing.
        let unknown = b"NoSuchAccount\0";
        let mut cb: u32 = 64;
        arm();
        let ret = unsafe {
            lookup_account_name_a(
                core::ptr::null(),
                unknown.as_ptr(),
                buffer.as_mut_ptr(),
                &mut cb,
                core::ptr::null_mut(),
                &mut cch,
                &mut use_,
            )
        };
        assert_eq!(ret, 0);
        assert_eq!(last_error(), ERROR_NONE_MAPPED);
    }

    /// LookupAccountSidA/W for a well-known SID: the account name written with its terminator, the
    /// type the well-known group, the last error ERROR_IO_PENDING; an unknown SID maps to nothing.
    #[test]
    fn lookup_account_sid_unresolves_everyone() {
        let everyone = sid(1, &[0]);
        let mut name = vec![0xCCu8; 128];
        let mut cch: u32 = 128;
        let mut dom = vec![0xCCu8; 128];
        let mut cch_dom: u32 = 128;
        let mut use_: u32 = 0xF2F2;
        arm();
        let ret = unsafe {
            lookup_account_sid_a(
                core::ptr::null(),
                everyone.as_ptr(),
                name.as_mut_ptr(),
                &mut cch,
                dom.as_mut_ptr(),
                &mut cch_dom,
                &mut use_,
            )
        };
        assert_eq!(ret, 1);
        assert_eq!(last_error(), ERROR_IO_PENDING);
        assert_eq!(&name[..9], b"Everyone\0");
        assert_eq!(cch, 9);
        assert_eq!(dom[0], 0);
        assert_eq!(cch_dom, 1);
        assert_eq!(use_, SID_TYPE_WELL_KNOWN_GROUP);

        let mut namew = vec![0xCCu16; 128];
        let mut cch: u32 = 128;
        arm();
        let ret = unsafe {
            lookup_account_sid_w(
                core::ptr::null(),
                everyone.as_ptr(),
                namew.as_mut_ptr(),
                &mut cch,
                core::ptr::null_mut(),
                &mut cch_dom,
                &mut use_,
            )
        };
        assert_eq!(ret, 1);
        assert_eq!(&namew[..9], &wide_z("Everyone")[..]);
        assert_eq!(cch, 9);

        // An account-domain SID no well-known account holds.
        let account = sid(5, &[21, 1, 2, 3, 1000]);
        arm();
        let ret = unsafe {
            lookup_account_sid_a(
                core::ptr::null(),
                account.as_ptr(),
                name.as_mut_ptr(),
                &mut cch,
                core::ptr::null_mut(),
                &mut cch_dom,
                &mut use_,
            )
        };
        assert_eq!(ret, 0);
        assert_eq!(last_error(), ERROR_NONE_MAPPED);
    }

    /// GetWindowsAccountDomainSid: no domain SID for any account, the last error 1257, the size
    /// place untouched. GetSiteSidFromToken: success with no site SID, nothing touched.
    /// GetMangledSiteSid: the HRESULT of ERROR_INVALID_SID, nothing touched.
    #[test]
    fn the_domain_and_site_queries_find_nothing() {
        let admins = sid(5, &[32, 544]);
        let mut domain = vec![0xCCu8; 64];
        let mut cb: u32 = 0xF2F2;
        arm();
        let ret = unsafe {
            get_windows_account_domain_sid(admins.as_ptr(), domain.as_mut_ptr(), &mut cb)
        };
        assert_eq!(ret, 0);
        assert_eq!(last_error(), ERROR_NO_ACCOUNT_DOMAIN);
        assert_eq!(cb, 0xF2F2, "the size untouched");
        assert_eq!(domain, vec![0xCCu8; 64], "the domain SID untouched");

        let mut site: usize = 0xF2F2;
        arm();
        let ret = get_site_sid_from_token(0, (&raw mut site).cast());
        assert_eq!(ret, 0);
        assert_eq!(last_error(), 0xF2F2, "no error touched");
        assert_eq!(site, 0xF2F2, "the site SID untouched");

        let everyone = sid(1, &[0]);
        let mut mangled: usize = 0xF2F2;
        arm();
        let ret = unsafe {
            get_mangled_site_sid(everyone.as_ptr(), &mut mangled as *mut usize as *mut u8)
        };
        assert_eq!(ret, HRESULT_FROM_INVALID_SID);
        assert_eq!(last_error(), 0xF2F2, "no error touched");
        assert_eq!(mangled, 0xF2F2, "the mangled SID untouched");
    }
}
