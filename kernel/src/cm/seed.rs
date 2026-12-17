//! The registry's boot contents (see the module notes), and the kernel's own reads and writes of
//! them by path.

use rtl::cstr::ascii_units;

use super::records::{Key, Node};
use super::registry::Registry;
use super::storage::{put_units, SMALL_DATA};
use super::values::{REG_DWORD, REG_SZ};
use crate::status::*;

/// The key of the scheduler's priority separation, below the root.
pub const PRIORITY_CONTROL: &str = "MACHINE\\SYSTEM\\CurrentControlSet\\Control\\PriorityControl";

/// The priority separation's value (see `crate::process::foreground`).
pub const PRIORITY_SEPARATION: &str = "Win32PrioritySeparation";

/// The system's control key, below the root: where the kernel writes the system values at every
/// boot ([`Registry::set_system_values`]).
pub const CONTROL: &str = "MACHINE\\SYSTEM\\CurrentControlSet\\Control";

/// The boot's options (the loader's, the kernel command line on F2K), a REG_SZ.
pub const SYSTEM_START_OPTIONS: &str = "SystemStartOptions";

/// The boot partition's ARC name, a REG_SZ.
pub const SYSTEM_BOOT_DEVICE: &str = "SystemBootDevice";

/// The current user's desktop settings, below the root (HKCU\Control Panel\Desktop).
pub const DESKTOP: &str = "USER\\jeb\\Control Panel\\Desktop";

/// The wait a process has to end once a session's end asks it (see `crate::session`), in
/// milliseconds, written in decimal: a REG_SZ, as Windows 2000 keeps it.
pub const WAIT_TO_KILL_APP_TIMEOUT: &str = "WaitToKillAppTimeout";

impl Registry {
    /// The keys and the value the registry starts with.
    pub(super) fn seed(&mut self) {
        let name = ascii_units::<8>("REGISTRY");
        let blob = self.store_units(&name).expect("the storage holds the seed");
        let (index, node) = self.nodes.allocate(0).expect("a chunk of key records");
        assert_eq!(index, 0, "the root's record");
        *node = Node {
            permanent: true,
            name: blob,
            ..Node::FRESH
        };
        self.seed_key("MACHINE", true);
        self.seed_key("USER", true);
        self.seed_key("USER\\jeb", true);
        self.seed_key("MACHINE\\SYSTEM", true);
        let computer = self.seed_key(
            "MACHINE\\SYSTEM\\CurrentControlSet\\Control\\ComputerName\\ComputerName",
            false,
        );
        let name = ascii_units::<12>("ComputerName");
        let mut data = [0; 10];
        put_units(&mut data, &ascii_units::<5>("QEMU"));
        self.set_bytes(computer, &name, REG_SZ, &data, 0)
            .expect("the registry holds the seed");
        let priority = self.seed_key(PRIORITY_CONTROL, false);
        let name = ascii_units::<23>(PRIORITY_SEPARATION);
        let data = crate::process::foreground::DEFAULT_PRIORITY_SEPARATION.to_le_bytes();
        self.set_bytes(priority, &name, REG_DWORD, &data, 0)
            .expect("the registry holds the seed");
        self.seed_key(DESKTOP, false);
        self.set_decimal(
            DESKTOP,
            WAIT_TO_KILL_APP_TIMEOUT,
            crate::session::WAIT_TO_KILL_APP_TIMEOUT_MS,
        )
        .expect("the registry holds the seed");
        self.seed_session_manager();
        self.seed_winlogon();
    }

    /// The key `path` names below the root (ASCII), each of its keys made in turn when missing,
    /// `permanent` when asked (a hive's root, which no delete takes): part of the seed.
    pub(super) fn seed_key(&mut self, path: &str, permanent: bool) -> Key {
        let mut key = self.root();
        for name in path.split('\\') {
            let name = ascii_units::<32>(name);
            let length = name
                .iter()
                .position(|&unit| unit == 0)
                .unwrap_or(name.len());
            key = self
                .create(key, &name[..length], &[], false, 0)
                .expect("the registry holds the seed")
                .0;
        }
        self.node_mut(key.index).permanent = permanent;
        key
    }

    /// Set the value `name` of the existing key `path` names below the root (both ASCII) to
    /// `number` written in decimal, a REG_SZ, as Windows 2000 keeps its desktop's numbers.
    pub fn set_decimal(&mut self, path: &str, name: &str, number: u32) -> Result<(), NtStatus> {
        let key = self.open(self.root(), &ascii_units::<128>(path)[..path.len()])?;
        let mut digits = [0u8; 10];
        let mut at = digits.len();
        let mut rest = number;
        loop {
            at -= 1;
            digits[at] = b'0' + (rest % 10) as u8;
            rest /= 10;
            if rest == 0 {
                break;
            }
        }
        // The digits, then the NUL, in UTF-16LE.
        let mut data = [0u8; 22];
        for (pair, &digit) in data.as_chunks_mut::<2>().0.iter_mut().zip(&digits[at..]) {
            pair[0] = digit;
        }
        let length = (digits.len() - at + 1) * 2;
        self.set_bytes(
            key,
            &ascii_units::<64>(name)[..name.len()],
            REG_SZ,
            &data[..length],
            0,
        )
    }

    /// Write the values Windows 2000's CmpSetSystemValues writes into [`CONTROL`] at every boot:
    /// [`SYSTEM_START_OPTIONS`], the boot's options `options`, and [`SYSTEM_BOOT_DEVICE`], the boot
    /// partition's ARC name `boot_device`, each a REG_SZ of the text (code page 1252) and its NUL.
    pub fn set_system_values(
        &mut self,
        options: &[u8],
        boot_device: &[u8],
    ) -> Result<(), NtStatus> {
        self.set_text(CONTROL, SYSTEM_START_OPTIONS, options)?;
        self.set_text(CONTROL, SYSTEM_BOOT_DEVICE, boot_device)
    }

    /// Set the value `name` of the existing key `path` names below the root (both ASCII) to the
    /// REG_SZ of `text` (code page 1252), widened straight into the value's data block (no copy of
    /// it on the stack: the boot's options run to `boot::cmdline::MAX_LEN`).
    fn set_text(&mut self, path: &str, name: &str, text: &[u8]) -> Result<(), NtStatus> {
        let key = self.open(self.root(), &ascii_units::<128>(path)[..path.len()])?;
        let length = 2 * (text.len() + 1);
        if length > SMALL_DATA {
            return Err(STATUS_INSUFFICIENT_RESOURCES);
        }
        let name = &ascii_units::<64>(name)[..name.len()];
        self.place_value(key, name, REG_SZ, 0, |registry| registry.store_text(text))
    }

    /// The REG_SZ value `name` of the key `path` names below the root (both ASCII), read as a
    /// decimal number, if it is one: its digits, up to its NUL or its end, nothing else.
    pub fn decimal(&self, path: &str, name: &str) -> Option<u32> {
        let key = self
            .open(self.root(), &ascii_units::<128>(path)[..path.len()])
            .ok()?;
        let value = self
            .query_value(key, &ascii_units::<64>(name)[..name.len()])
            .ok()?;
        if value.kind != REG_SZ {
            return None;
        }
        let (pairs, _) = value.data.as_chunks::<2>();
        let units = pairs
            .iter()
            .map(|&pair| u16::from_le_bytes(pair))
            .take_while(|&unit| unit != 0);
        let mut number: Option<u32> = None;
        for unit in units {
            let digit = char::from_u32(u32::from(unit))?.to_digit(10)?;
            number = Some(number.unwrap_or(0).checked_mul(10)?.checked_add(digit)?);
        }
        number
    }

    /// The REG_DWORD value `name` of the key `path` names below the root (both ASCII), if it is
    /// one.
    pub fn dword(&self, path: &str, name: &str) -> Option<u32> {
        let key = self
            .open(self.root(), &ascii_units::<128>(path)[..path.len()])
            .ok()?;
        let value = self
            .query_value(key, &ascii_units::<64>(name)[..name.len()])
            .ok()?;
        let data: [u8; 4] = value.data.try_into().ok()?;
        (value.kind == REG_DWORD).then(|| u32::from_le_bytes(data))
    }
}

#[cfg(test)]
mod tests {
    //! The boot contents, and numbers read and written by path.

    use rtl::testing::wide;

    use super::super::testkit::*;
    use super::*;

    /// A number set in decimal reads back; a value that is no REG_SZ of digits alone reads as none.
    #[test]
    fn decimal_values() {
        let r = registry();
        for number in [0, 200, 20_000, u32::MAX] {
            r.set_decimal(DESKTOP, WAIT_TO_KILL_APP_TIMEOUT, number)
                .unwrap();
            assert_eq!(r.decimal(DESKTOP, WAIT_TO_KILL_APP_TIMEOUT), Some(number));
        }
        let desktop = r
            .open(r.root(), &wide("USER\\jeb\\Control Panel\\Desktop"))
            .unwrap();
        let name = wide("WaitToKillAppTimeout");
        for bad in [
            &b"2\0x\0\0\0"[..],
            b"\0\0",
            b"4\02\09\04\09\06\07\02\09\06\0\0\0",
        ] {
            r.set_bytes(desktop, &name, REG_SZ, bad, 0).unwrap();
            assert_eq!(
                r.decimal(DESKTOP, WAIT_TO_KILL_APP_TIMEOUT),
                None,
                "{bad:?}"
            );
        }
        r.set_bytes(desktop, &name, REG_DWORD, &200u32.to_le_bytes(), 0)
            .unwrap();
        assert_eq!(r.decimal(DESKTOP, WAIT_TO_KILL_APP_TIMEOUT), None);
        assert_eq!(
            r.set_decimal("USER\\jeb\\Missing", WAIT_TO_KILL_APP_TIMEOUT, 1),
            Err(STATUS_OBJECT_NAME_NOT_FOUND)
        );
    }

    /// The system values: the boot's options and the boot device, REG_SZ text in UTF-16 with its
    /// NUL, written again at each call (each boot's own).
    #[test]
    fn the_system_values_are_text() {
        let r = registry();
        let control = r.open(
            r.root(),
            &wide("machine\\system\\currentcontrolset\\control"),
        );
        let control = control.unwrap();
        r.set_system_values(b"old -- x", b"multi(0)").unwrap();
        r.set_system_values(b"smss -- \xe9", b"multi(0)disk(0)rdisk(0)partition(1)")
            .unwrap();
        let options = r.query_value(control, &wide("systemstartoptions")).unwrap();
        assert_eq!(options.kind, REG_SZ);
        assert_eq!(options.data, b"s\0m\0s\0s\0 \0-\0-\0 \0\xe9\0\0\0");
        let device = r.query_value(control, &wide("SystemBootDevice")).unwrap();
        assert_eq!(device.kind, REG_SZ);
        let units: Vec<u16> = device
            .data
            .chunks_exact(2)
            .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
            .collect();
        assert_eq!(
            String::from_utf16(&units).unwrap(),
            "multi(0)disk(0)rdisk(0)partition(1)\0"
        );
        let long = [b'a'; SMALL_DATA / 2];
        assert_eq!(
            r.set_system_values(&long, b""),
            Err(STATUS_INSUFFICIENT_RESOURCES)
        );
    }

    #[test]
    fn the_seed_is_there() {
        let r = registry();
        let root = r.root();
        assert_eq!(text(r.info(root).unwrap().name), "REGISTRY");
        let user = r.open(root, &wide("user\\JEB")).unwrap();
        assert_eq!(text(r.info(user).unwrap().name), "jeb");
        let name = r
            .open(
                root,
                &wide("Machine\\System\\CurrentControlSet\\Control\\ComputerName\\ComputerName"),
            )
            .unwrap();
        let value = r.query_value(name, &wide("computername")).unwrap();
        assert_eq!(value.kind, REG_SZ);
        assert_eq!(value.data, b"Q\0E\0M\0U\0\0\0");
        let priority = r
            .open(
                root,
                &wide("Machine\\System\\CurrentControlSet\\Control\\PriorityControl"),
            )
            .unwrap();
        let value = r
            .query_value(priority, &wide("Win32PrioritySeparation"))
            .unwrap();
        assert_eq!((value.kind, value.data), (REG_DWORD, &[2, 0, 0, 0][..]));
        assert_eq!(r.dword(PRIORITY_CONTROL, PRIORITY_SEPARATION), Some(2));
        assert_eq!(r.dword(PRIORITY_CONTROL, "Missing"), None);
        let desktop = r
            .open(root, &wide("user\\jeb\\control panel\\desktop"))
            .unwrap();
        let value = r
            .query_value(desktop, &wide("waittokillapptimeout"))
            .unwrap();
        assert_eq!(value.kind, REG_SZ);
        assert_eq!(value.data, b"2\00\00\00\00\0\0\0");
        assert_eq!(r.decimal(DESKTOP, WAIT_TO_KILL_APP_TIMEOUT), Some(20_000));
        assert_eq!(
            r.delete(user, 0),
            Err(STATUS_CANNOT_DELETE),
            "a hive's root stays"
        );
        let machine = r.open(root, &wide("MACHINE")).unwrap();
        assert_eq!(
            r.subkey(machine, 0).unwrap(),
            Some(r.open(machine, &wide("SOFTWARE")).unwrap())
        );
        assert_eq!(
            r.subkey(machine, 1).unwrap(),
            Some(r.open(machine, &wide("SYSTEM")).unwrap())
        );
        assert_eq!(r.subkey(machine, 2).unwrap(), None);
    }
}
