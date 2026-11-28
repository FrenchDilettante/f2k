//! The I/O manager's names: the `\Driver`, `\Device` and `\??` directories ([`Namespace`]), and
//! an open's resolution through their links to a device.

use rtl::cstr::ascii_into;
use rtl::text::eq_ignore_case as same_name;

use crate::status::*;

/// The longest object name the I/O manager keeps, in units.
pub const MAX_NAME: usize = 128;

/// How many names the I/O manager's directories hold at once (drivers, devices, links).
pub const NAMES: usize = 64;

/// How many links a name is followed through before the open gives up.
const MAX_HOPS: usize = 8;

pub(super) const SEPARATOR: u16 = b'\\' as u16;

/// An object's full name, `\`-rooted, at most [`MAX_NAME`] units.
#[derive(Clone, Copy)]
pub struct ObName {
    units: [u16; MAX_NAME],
    length: u16,
}

impl ObName {
    /// The empty name.
    pub const EMPTY: ObName = ObName {
        units: [0; MAX_NAME],
        length: 0,
    };

    /// A name of these units; none past [`MAX_NAME`].
    pub fn of(units: &[u16]) -> Option<ObName> {
        let mut name = ObName::EMPTY;
        name.units.get_mut(..units.len())?.copy_from_slice(units);
        name.length = units.len() as u16;
        Some(name)
    }

    /// Its units.
    pub fn units(&self) -> &[u16] {
        &self.units[..usize::from(self.length)]
    }

    /// `parts` joined, none past [`MAX_NAME`].
    pub(super) fn joined(parts: &[&[u16]]) -> Option<ObName> {
        let mut name = ObName::EMPTY;
        for part in parts {
            let at = usize::from(name.length);
            name.units
                .get_mut(at..at + part.len())?
                .copy_from_slice(part);
            name.length += part.len() as u16;
        }
        Some(name)
    }
}

/// What a name binds: a device (its DEVICE_OBJECT's address), a driver (its slot), or a link (its
/// target, as given).
// Kept in the namespace's slots by value: a link's target is the large one.
#[allow(clippy::large_enum_variant)]
#[derive(Clone, Copy)]
pub enum Entry {
    Device(u32),
    Driver(u16),
    Link(ObName),
}

/// Whether `units` begin with `prefix` (ASCII, case-insensitively).
pub(super) fn starts_with(units: &[u16], prefix: &str) -> bool {
    units.len() >= prefix.len()
        && units
            .iter()
            .zip(prefix.bytes())
            .all(|(&unit, byte)| unit < 0x80 && (unit as u8).eq_ignore_ascii_case(&byte))
}

/// The directories the I/O manager's names live in: the root's, `\Device`, `\Driver`, `\??` and
/// `\FileSystem`.
const DIRECTORIES: [&str; 5] = ["", "\\Device", "\\Driver", "\\??", "\\FileSystem"];

/// Whether `units` name one of the [`DIRECTORIES`].
pub(super) fn is_directory(units: &[u16]) -> bool {
    DIRECTORIES
        .iter()
        .any(|directory| units.len() == directory.len() && starts_with(units, directory))
}

/// A name as the I/O manager keeps it: `\`-rooted (STATUS_OBJECT_PATH_SYNTAX_BAD otherwise),
/// `\DosDevices` folded into `\??`, no empty component (STATUS_OBJECT_NAME_INVALID), at most
/// [`MAX_NAME`] units (STATUS_OBJECT_NAME_INVALID).
pub fn normalize(units: &[u16]) -> Result<ObName, NtStatus> {
    if units.first() != Some(&SEPARATOR) {
        return Err(STATUS_OBJECT_PATH_SYNTAX_BAD);
    }
    const DOS_DEVICES: &str = "\\DosDevices";
    let folded = if starts_with(units, DOS_DEVICES)
        && matches!(units.get(DOS_DEVICES.len()), None | Some(&SEPARATOR))
    {
        let mut prefix = [0u16; 3];
        ascii_into(&mut prefix, b"\\??");
        ObName::joined(&[&prefix, &units[DOS_DEVICES.len()..]])
    } else {
        ObName::of(units)
    }
    .ok_or(STATUS_OBJECT_NAME_INVALID)?;
    if folded.units()[1..]
        .split(|&unit| unit == SEPARATOR)
        .any(<[u16]>::is_empty)
        && folded.length > 1
    {
        return Err(STATUS_OBJECT_NAME_INVALID);
    }
    Ok(folded)
}

/// A name split at its last separator: its directory and its own name.
pub(super) fn split(name: &[u16]) -> (&[u16], &[u16]) {
    let at = name
        .iter()
        .rposition(|&unit| unit == SEPARATOR)
        .unwrap_or(0);
    (&name[..at], &name[at + 1..])
}

/// What an open's name resolves to: the device, and the rest of the name after the device's (the
/// file object's FileName; empty for the device itself).
#[derive(Clone, Copy)]
pub struct Resolved {
    pub device: u32,
    pub rest: ObName,
}

/// The I/O manager's directories: every name a driver, a device or a link goes by.
pub struct Namespace {
    slots: [Option<(ObName, Entry)>; NAMES],
}

impl Namespace {
    pub const fn new() -> Self {
        Namespace {
            slots: [None; NAMES],
        }
    }

    /// The slot holding `name`, exactly (without regard to case).
    fn find(&self, name: &[u16]) -> Option<usize> {
        self.slots.iter().position(|slot| {
            slot.as_ref()
                .is_some_and(|(held, _)| same_name(held.units(), name))
        })
    }

    /// What `name` binds.
    pub fn get(&self, name: &ObName) -> Option<Entry> {
        self.find(name.units())
            .and_then(|slot| self.slots[slot].map(|(_, entry)| entry))
    }

    /// Bind `name` to `entry`: its directory must be one of the I/O manager's
    /// (STATUS_OBJECT_PATH_NOT_FOUND), the name free (STATUS_OBJECT_NAME_COLLISION; a directory's
    /// own name is taken), a slot free (STATUS_INSUFFICIENT_RESOURCES).
    pub fn insert(&mut self, name: &ObName, entry: Entry) -> Result<(), NtStatus> {
        let (directory, own) = split(name.units());
        if !is_directory(directory) {
            return Err(STATUS_OBJECT_PATH_NOT_FOUND);
        }
        if own.is_empty() {
            return Err(STATUS_OBJECT_NAME_INVALID);
        }
        if self.find(name.units()).is_some() || is_directory(name.units()) {
            return Err(STATUS_OBJECT_NAME_COLLISION);
        }
        let slot = self
            .slots
            .iter_mut()
            .find(|slot| slot.is_none())
            .ok_or(STATUS_INSUFFICIENT_RESOURCES)?;
        *slot = Some((*name, entry));
        Ok(())
    }

    /// How many names are bound.
    pub fn len(&self) -> usize {
        self.slots.iter().filter(|slot| slot.is_some()).count()
    }

    /// Unbind `name`: what it bound, none when it bound nothing.
    pub fn remove(&mut self, name: &ObName) -> Option<Entry> {
        let slot = self.find(name.units())?;
        self.slots[slot].take().map(|(_, entry)| entry)
    }

    /// Unbind the device at `device`, whatever its name.
    pub fn remove_device(&mut self, device: u32) {
        for slot in &mut self.slots {
            if matches!(slot, Some((_, Entry::Device(held))) if *held == device) {
                *slot = None;
            }
        }
    }

    /// The name holding the longest leading part of `name` that ends at a separator or the end,
    /// with what it binds and the rest of `name` after it.
    fn longest(&self, name: &[u16]) -> Option<(Entry, usize)> {
        self.slots
            .iter()
            .flatten()
            .filter(|(held, _)| {
                let held = held.units();
                held.len() <= name.len()
                    && same_name(held, &name[..held.len()])
                    && matches!(name.get(held.len()), None | Some(&SEPARATOR))
            })
            .max_by_key(|(held, _)| held.length)
            .map(|(held, entry)| (*entry, usize::from(held.length)))
    }

    /// What an open of `units` reaches: none when no name of the I/O manager's leads it anywhere
    /// (the file systems' names); else the device, its links followed (at most [`MAX_HOPS`]), and
    /// the rest of the name after the device's. A link to a name nothing holds is
    /// STATUS_OBJECT_NAME_NOT_FOUND (STATUS_OBJECT_PATH_NOT_FOUND when more follows a missing
    /// directory), a driver's name STATUS_OBJECT_TYPE_MISMATCH.
    pub fn resolve(&self, units: &[u16]) -> Option<Result<Resolved, NtStatus>> {
        let mut name = normalize(units).ok()?;
        for hop in 0..MAX_HOPS {
            let Some((entry, length)) = self.longest(name.units()) else {
                if hop == 0 {
                    return None;
                }
                let (directory, _) = split(name.units());
                return Some(Err(if is_directory(directory) {
                    STATUS_OBJECT_NAME_NOT_FOUND
                } else {
                    STATUS_OBJECT_PATH_NOT_FOUND
                }));
            };
            let rest = &name.units()[length..];
            match entry {
                Entry::Device(device) => {
                    return Some(Ok(Resolved {
                        device,
                        rest: ObName::of(rest).expect("a part of a name"),
                    }))
                }
                Entry::Driver(_) => return Some(Err(STATUS_OBJECT_TYPE_MISMATCH)),
                Entry::Link(target) => {
                    let joined = ObName::joined(&[target.units(), rest]);
                    name = match joined.map(|joined| normalize(joined.units())) {
                        Some(Ok(next)) => next,
                        _ => return Some(Err(STATUS_OBJECT_NAME_INVALID)),
                    };
                }
            }
        }
        Some(Err(STATUS_OBJECT_NAME_NOT_FOUND))
    }
}

impl Default for Namespace {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use rtl::testing::wide;

    use super::*;

    fn named(text: &str) -> ObName {
        normalize(&wide(text)).unwrap()
    }

    fn text(name: &ObName) -> std::string::String {
        std::string::String::from_utf16(name.units()).unwrap()
    }

    /// `\DosDevices` is `\??`; a name is `\`-rooted and has no empty component.
    #[test]
    fn names_are_normalized() {
        assert_eq!(text(&named("\\DosDevices\\F2Kdrvload")), "\\??\\F2Kdrvload");
        assert_eq!(text(&named("\\dosdevices\\X")), "\\??\\X");
        assert_eq!(text(&named("\\DosDevicesX\\Y")), "\\DosDevicesX\\Y");
        assert_eq!(text(&named("\\Device\\F2Kdrvload")), "\\Device\\F2Kdrvload");
        assert_eq!(
            normalize(&wide("Device\\X")).err(),
            Some(STATUS_OBJECT_PATH_SYNTAX_BAD)
        );
        assert_eq!(
            normalize(&wide("\\Device\\\\X")).err(),
            Some(STATUS_OBJECT_NAME_INVALID)
        );
        assert_eq!(
            normalize(&wide(&"\\x".repeat(MAX_NAME))).err(),
            Some(STATUS_OBJECT_NAME_INVALID)
        );
    }

    /// The `names` capture's refusals: a name taken, a directory that does not exist, a link
    /// deleted twice; a link to a device that does not exist is made all the same.
    #[test]
    fn the_directories_refuse_as_windows_2000_s_do() {
        let mut names = Namespace::new();
        let device = named("\\Device\\F2Kdrvload");
        names.insert(&device, Entry::Device(0x1000)).unwrap();
        assert_eq!(
            names.insert(&named("\\device\\f2kdrvload"), Entry::Device(0x2000)),
            Err(STATUS_OBJECT_NAME_COLLISION)
        );
        assert_eq!(
            names.insert(
                &named("\\F2KNoSuchDirectory\\F2Kdrvload"),
                Entry::Device(0x2000)
            ),
            Err(STATUS_OBJECT_PATH_NOT_FOUND)
        );
        let link = named("\\DosDevices\\F2Kdrvload");
        names.insert(&link, Entry::Link(device)).unwrap();
        assert_eq!(
            names.insert(&link, Entry::Link(device)),
            Err(STATUS_OBJECT_NAME_COLLISION)
        );
        assert_eq!(
            names.insert(&named("\\Device"), Entry::Device(1)),
            Err(STATUS_OBJECT_NAME_COLLISION)
        );
        let other = named("\\DosDevices\\F2KdrvloadY");
        names
            .insert(&other, Entry::Link(named("\\Device\\F2KdrvloadNone")))
            .unwrap();
        assert!(names.remove(&other).is_some());
        assert!(names.remove(&other).is_none());
    }

    /// An open follows the DOS device's link to the device; the rest of the name is the file's;
    /// a name the I/O manager does not hold is the file systems'.
    #[test]
    fn opens_follow_links_to_devices() {
        let mut names = Namespace::new();
        let device = named("\\Device\\F2Kdrvload");
        names.insert(&device, Entry::Device(0x1000)).unwrap();
        names
            .insert(&named("\\??\\F2Kdrvload"), Entry::Link(device))
            .unwrap();
        names
            .insert(
                &named("\\??\\Dangling"),
                Entry::Link(named("\\Device\\None")),
            )
            .unwrap();
        names
            .insert(&named("\\Driver\\F2Kdrvload"), Entry::Driver(0))
            .unwrap();
        let open = |text: &str| {
            names
                .resolve(&wide(text))
                .map(|resolved| resolved.map(|r| (r.device, super::tests::text(&r.rest))))
        };
        assert_eq!(open("\\??\\F2Kdrvload"), Some(Ok((0x1000, "".into()))));
        assert_eq!(open("\\??\\f2kdrvload"), Some(Ok((0x1000, "".into()))));
        assert_eq!(open("\\Device\\F2Kdrvload"), Some(Ok((0x1000, "".into()))));
        assert_eq!(
            open("\\??\\F2Kdrvload\\sub"),
            Some(Ok((0x1000, "\\sub".into())))
        );
        assert_eq!(open("\\??\\F2KdrvloadX"), None);
        assert_eq!(open("\\??\\C:\\CORPUS\\X.TXT"), None);
        assert_eq!(
            open("\\??\\Dangling"),
            Some(Err(STATUS_OBJECT_NAME_NOT_FOUND))
        );
        assert_eq!(
            open("\\Driver\\F2Kdrvload"),
            Some(Err(STATUS_OBJECT_TYPE_MISMATCH))
        );
    }
}
