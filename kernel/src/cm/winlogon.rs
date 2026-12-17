//! The Winlogon key, `HKLM\\SOFTWARE\\Microsoft\\Windows NT\\CurrentVersion\\Winlogon`: the logon
//! subsystem's own configuration, which winlogon reads at its start (`userland/winlogon`), part of
//! the registry's seed.
//!
//! - `GinaDll`: the GINA DLL's file name, a REG_SZ. A fresh Windows 2000 hive has the value absent
//!   and the code defaults it to `msgina.dll`; F2K's seed carries the value explicitly, and
//!   winlogon treats an absent value the same way, so both paths name the same DLL.

use rtl::cstr::ascii_units;

use super::registry::Registry;
use super::storage::put_units;
use super::values::REG_SZ;

/// The Winlogon key, below the root.
pub const WINLOGON: &str = "MACHINE\\SOFTWARE\\Microsoft\\Windows NT\\CurrentVersion\\Winlogon";

/// The GINA DLL's value: its file name, a REG_SZ.
pub const GINA_DLL: &str = "GinaDll";

/// The GINA DLL a fresh hive names by the value's absence: the code's default.
pub const DEFAULT_GINA_DLL: &str = "msgina.dll";

impl Registry {
    /// The Winlogon key with its one seeded value (see the module notes).
    pub(super) fn seed_winlogon(&mut self) {
        let key = self.seed_key(WINLOGON, false);
        let mut data = [0; 22];
        put_units(&mut data, &ascii_units::<11>(DEFAULT_GINA_DLL));
        let name = ascii_units::<8>(GINA_DLL);
        let named = name.iter().position(|&unit| unit == 0).unwrap_or(8);
        self.set_bytes(key, &name[..named], REG_SZ, &data, 0)
            .expect("the registry holds the seed");
    }
}

#[cfg(test)]
mod tests {
    use rtl::testing::wide;

    use super::super::testkit::*;
    use super::*;

    /// The value `name` of the Winlogon key, read back as text: its type and its units without the
    /// NUL.
    fn read(r: &Registry, name: &str) -> (u32, String) {
        let key = r
            .open(
                r.root(),
                &wide("machine\\software\\microsoft\\windows nt\\currentversion\\winlogon"),
            )
            .unwrap();
        let value = r.query_value(key, &wide(name)).unwrap();
        let units: Vec<u16> = value
            .data
            .chunks_exact(2)
            .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
            .collect();
        assert_eq!(units.last(), Some(&0), "{name}: the string's NUL");
        (
            value.kind,
            String::from_utf16_lossy(&units[..units.len() - 1]),
        )
    }

    /// The Winlogon key is seeded with GinaDll, a REG_SZ of the default GINA's file name, and the
    /// values a fresh hive leaves absent stay absent.
    #[test]
    fn the_winlogon_key_holds_the_gina_dll() {
        let r = registry();
        assert_eq!(read(r, "GinaDll"), (REG_SZ, "msgina.dll".into()));
        assert_eq!(read(r, "ginadll"), (REG_SZ, "msgina.dll".into()));
        let key = r
            .open(
                r.root(),
                &wide("MACHINE\\SOFTWARE\\Microsoft\\Windows NT\\CurrentVersion\\Winlogon"),
            )
            .unwrap();
        assert!(r.query_value(key, &wide("AutoRestartShell")).is_err());
        assert!(r.query_value(key, &wide("DefaultUserName")).is_err());
    }
}
