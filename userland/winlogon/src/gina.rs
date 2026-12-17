//! winlogon's seam to the GINA: the registry read that names the GINA DLL, the version
//! negotiation, and the reports of what the GINA answered. The calls themselves (the advapi32
//! read, the LoadLibraryW/GetProcAddress, the Wlx* entry points) are src/main.rs's; what is
//! host-tested here is the decisions and the reports.

use core::fmt;

use native::Wide;

/// The Winlogon key below HKLM: the logon subsystem's configuration, which names the GINA DLL.
pub const WINLOGON_KEY: &str = "SOFTWARE\\Microsoft\\Windows NT\\CurrentVersion\\Winlogon";

/// The GINA DLL's value in the Winlogon key.
pub const GINA_DLL: &str = "GinaDll";

/// The GINA DLL a fresh hive names by the value's absence: the default.
pub const DEFAULT_GINA_DLL: &str = "msgina.dll";

/// REG_SZ: the GinaDll value's type.
pub const REG_SZ: u32 = 1;

/// HKEY_LOCAL_MACHINE: the root the Winlogon key opens below.
pub const HKEY_LOCAL_MACHINE: u32 = 0x8000_0002;

/// KEY_QUERY_VALUE: the access the GinaDll read asks for.
pub const KEY_QUERY_VALUE: u32 = 0x0001;

/// ERROR_FILE_NOT_FOUND: the registry's answer for an absent value.
pub const ERROR_FILE_NOT_FOUND: u32 = 2;

/// WLX_CURRENT_VERSION: the dispatch-table version winlogon negotiates (1.3).
pub const WLX_CURRENT_VERSION: u32 = 0x0001_0003;

/// WLX_SAS_ACTION_LOGON: a SAS answered with a logon.
pub const WLX_SAS_ACTION_LOGON: i32 = 1;

/// The entries of the winlogon→GINA dispatch table winlogon passes to WlxInitialize
/// (WLX_DISPATCH_VERSION_1_3).
pub const DISPATCH_TABLE_LEN: usize = 25;

/// The winlogon→GINA dispatch table winlogon passes to WlxInitialize: 25 entries. None is wired
/// yet — the stub keeps the table without calling back, and the callbacks land with the logon
/// states that use them.
pub static DISPATCH_TABLE: [usize; DISPATCH_TABLE_LEN] = [0; DISPATCH_TABLE_LEN];

/// The hWlx handle W2's winlogon passes WlxInitialize: a stand-in for the terminal handle the
/// full logon flow passes.
pub const HWX_STANDIN: u32 = 1;

/// The GINA DLL's name for the registry read's answer — the value's text when it is a REG_SZ,
/// the default when the value is absent or not a string (a fresh hive leaves GinaDll absent, and
/// the code defaults it).
pub fn gina_dll_name<'a>(read: Option<(u32, &'a [u16])>, default: &'a [u16]) -> &'a [u16] {
    match read {
        Some((REG_SZ, units)) if !units.is_empty() => units,
        _ => default,
    }
}

/// The room of the buffer the GinaDll value is read into, in units.
pub const GINA_DLL_ROOM: usize = 64;

/// A GinaDll value's units, when its data leaves room for the NUL terminator LoadLibraryW's name
/// wants in the buffer; None when the value fills the room (it is then unreadable, and the
/// default names the GINA).
pub fn gina_dll_units(size: u32) -> Option<usize> {
    let units = size as usize / 2;
    (units < GINA_DLL_ROOM).then_some(units)
}

/// Whether the GINA's negotiated level is one winlogon supports: a level above
/// WLX_CURRENT_VERSION is not.
pub fn negotiation_supported(gina_level: u32) -> bool {
    gina_level <= WLX_CURRENT_VERSION
}

/// Whether a WlxLoggedOutSAS answer applies the logon — the session's logon token is made and
/// given to the session's process: only WLX_SAS_ACTION_LOGON does.
pub fn applies_logon(action: i32) -> bool {
    action == WLX_SAS_ACTION_LOGON
}

/// A WLX_SAS_ACTION_*'s name, for the report.
pub fn action_name(action: i32) -> &'static str {
    match action {
        1 => "LOGON",
        2 => "NONE",
        3 => "LOCK_WKSTA",
        4 => "LOGOFF",
        5 => "SHUTDOWN",
        6 => "CHANGE_PWD",
        7 => "TASKLIST",
        8 => "UNLOCK_WKSTA",
        9 => "FORCE_LOGOFF",
        10 => "SHUTDOWN_POWER_OFF",
        11 => "SHUTDOWN_REBOOT",
        12 => "SHUTDOWN_SLEEP",
        13 => "SHUTDOWN_SLEEP2",
        14 => "SHUTDOWN_HIBERNATE",
        _ => "UNKNOWN",
    }
}

/// The report of the GINA DLL loaded: `winlogon: GINA loaded: <name>`.
pub fn gina_loaded(name: &[u16]) -> GinaLoaded<'_> {
    GinaLoaded { name }
}

/// winlogon's report of the GINA DLL it loaded.
pub struct GinaLoaded<'a> {
    name: &'a [u16],
}

impl fmt::Display for GinaLoaded<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "winlogon: GINA loaded: {}\n", Wide(self.name))
    }
}

/// The report of a GINA that did not load: `winlogon: GINA <name>: <reason>`.
pub fn gina_failed<'a>(name: &'a [u16], reason: &'a str) -> GinaFailed<'a> {
    GinaFailed { name, reason }
}

/// winlogon's report of a GINA it could not load or drive.
pub struct GinaFailed<'a> {
    name: &'a [u16],
    reason: &'a str,
}

impl fmt::Display for GinaFailed<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "winlogon: GINA {}: {}\n", Wide(self.name), self.reason)
    }
}

/// The report of the version negotiation: `winlogon: GINA WlxNegotiate: level <level>, accepted`
/// (or `rejected`).
pub fn negotiated(level: u32, accepted: bool) -> Negotiated {
    Negotiated { level, accepted }
}

/// winlogon's report of the WlxNegotiate answer.
pub struct Negotiated {
    level: u32,
    accepted: bool,
}

impl fmt::Display for Negotiated {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "winlogon: GINA WlxNegotiate: level {:#010x}, {}\n",
            self.level,
            if self.accepted {
                "accepted"
            } else {
                "rejected"
            }
        )
    }
}

/// The report of the initialization: `winlogon: GINA WlxInitialize: done` (or `failed`).
pub fn initialized(ok: bool) -> Initialized {
    Initialized { ok }
}

/// winlogon's report of the WlxInitialize answer.
pub struct Initialized {
    ok: bool,
}

impl fmt::Display for Initialized {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "winlogon: GINA WlxInitialize: {}\n",
            if self.ok { "done" } else { "failed" }
        )
    }
}

/// The report of the logged-on SAS answer: `winlogon: GINA WlxLoggedOnSAS: NONE (2)`.
pub fn logged_on_sas(action: i32) -> LoggedOnSas {
    LoggedOnSas { action }
}

/// winlogon's report of the WlxLoggedOnSAS answer.
pub struct LoggedOnSas {
    action: i32,
}

impl fmt::Display for LoggedOnSas {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "winlogon: GINA WlxLoggedOnSAS: {} ({})\n",
            action_name(self.action),
            self.action
        )
    }
}

/// The report of the logon attempt's answer: `winlogon: GINA WlxLoggedOutSAS: LOGON (1):
/// auto-logon` (another action is reported without the auto-logon note).
pub fn logged_out_sas(action: i32) -> LoggedOutSas {
    LoggedOutSas { action }
}

/// winlogon's report of the WlxLoggedOutSAS answer.
pub struct LoggedOutSas {
    action: i32,
}

impl fmt::Display for LoggedOutSas {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.action == WLX_SAS_ACTION_LOGON {
            write!(
                f,
                "winlogon: GINA WlxLoggedOutSAS: {} ({}): auto-logon\n",
                action_name(self.action),
                self.action
            )
        } else {
            write!(
                f,
                "winlogon: GINA WlxLoggedOutSAS: {} ({})\n",
                action_name(self.action),
                self.action
            )
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `text` as UTF-16 units.
    fn units(text: &str) -> Vec<u16> {
        text.encode_utf16().collect()
    }

    /// The GINA DLL's name: the REG_SZ value's text, the default when the value is absent, not a
    /// string, or empty.
    #[test]
    fn the_gina_dll_name_is_the_value_or_the_default() {
        let default = units(DEFAULT_GINA_DLL);
        assert_eq!(gina_dll_name(None, &default), &default[..]);
        assert_eq!(
            gina_dll_name(Some((REG_SZ, &units("msgina.dll"))), &default),
            &units("msgina.dll")[..]
        );
        assert_eq!(
            gina_dll_name(Some((REG_SZ, &units("custom.dll"))), &default),
            &units("custom.dll")[..]
        );
        assert_eq!(
            gina_dll_name(Some((4, &units("msgina.dll"))), &default),
            &default[..]
        );
        assert_eq!(gina_dll_name(Some((REG_SZ, &[])), &default), &default[..]);
    }

    /// The boundary: a GinaDll value of 63 units still reads, one of 64 — no room left for the
    /// NUL LoadLibraryW's name wants — does not, so the default names the GINA.
    #[test]
    fn the_gina_dll_value_boundary_is_the_room_for_its_nul() {
        let default = units(DEFAULT_GINA_DLL);
        assert_eq!(gina_dll_units(22), Some(11));
        assert_eq!(gina_dll_units(126), Some(63));
        assert_eq!(gina_dll_units(128), None, "64 units fill the room");
        assert_eq!(gina_dll_units(130), None);
        // A 63-unit value reads as the name; an unreadable one falls back to the default.
        let long: Vec<u16> = "x".repeat(63).encode_utf16().collect();
        assert_eq!(gina_dll_name(Some((REG_SZ, &long)), &default), &long[..]);
        assert_eq!(gina_dll_name(None, &default), &default[..]);
    }

    /// The negotiation: a GINA level up to WLX_CURRENT_VERSION is supported, a higher one is not.
    #[test]
    fn the_negotiation_accepts_up_to_the_current_version() {
        assert!(negotiation_supported(WLX_CURRENT_VERSION));
        assert!(negotiation_supported(0x0001_0002));
        assert!(!negotiation_supported(0x0001_0004));
    }

    /// Only the LOGON answer applies the logon; any other action does not.
    #[test]
    fn only_the_logon_action_applies_the_logon() {
        assert!(applies_logon(WLX_SAS_ACTION_LOGON));
        for action in [2, 3, 4, 5, 9, 11, 14, 0, -1] {
            assert!(!applies_logon(action), "{action}");
        }
    }

    /// The dispatch table winlogon passes has the 1.3 table's 25 entries.
    #[test]
    fn the_dispatch_table_has_25_entries() {
        assert_eq!(DISPATCH_TABLE.len(), DISPATCH_TABLE_LEN);
        assert_eq!(DISPATCH_TABLE.len(), 25);
    }

    /// The reports: the GINA loaded, the negotiation, the initialization, and the logon attempt's
    /// LOGON answer with its auto-logon note.
    #[test]
    fn the_reports_are_the_debug_lines() {
        assert_eq!(
            gina_loaded(&units("msgina.dll")).to_string(),
            "winlogon: GINA loaded: msgina.dll\n"
        );
        assert_eq!(
            gina_failed(&units("msgina.dll"), "load failed").to_string(),
            "winlogon: GINA msgina.dll: load failed\n"
        );
        assert_eq!(
            negotiated(WLX_CURRENT_VERSION, true).to_string(),
            "winlogon: GINA WlxNegotiate: level 0x00010003, accepted\n"
        );
        assert_eq!(
            negotiated(0x0001_0004, false).to_string(),
            "winlogon: GINA WlxNegotiate: level 0x00010004, rejected\n"
        );
        assert_eq!(
            initialized(true).to_string(),
            "winlogon: GINA WlxInitialize: done\n"
        );
        assert_eq!(
            initialized(false).to_string(),
            "winlogon: GINA WlxInitialize: failed\n"
        );
        assert_eq!(
            logged_out_sas(WLX_SAS_ACTION_LOGON).to_string(),
            "winlogon: GINA WlxLoggedOutSAS: LOGON (1): auto-logon\n"
        );
        assert_eq!(
            logged_out_sas(2).to_string(),
            "winlogon: GINA WlxLoggedOutSAS: NONE (2)\n"
        );
        assert_eq!(
            logged_on_sas(2).to_string(),
            "winlogon: GINA WlxLoggedOnSAS: NONE (2)\n"
        );
        assert_eq!(
            logged_on_sas(3).to_string(),
            "winlogon: GINA WlxLoggedOnSAS: LOCK_WKSTA (3)\n"
        );
    }
}
