//! The I/O manager's own names: a driver's and its service key's ([`ObName`]), and what an open of
//! a driver's device reaches ([`Resolved`]). The names themselves (`\Driver`, the devices, their
//! links) are the object namespace's ([`crate::ob::io_names`]).

/// The longest name the I/O manager keeps, in units: a driver's, its service key's, or the rest of
/// an open's name after its device's (the FILE_OBJECT's FileName).
pub const MAX_NAME: usize = 128;

pub(super) const SEPARATOR: u16 = b'\\' as u16;

/// A name of the I/O manager's, at most [`MAX_NAME`] units.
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

/// Whether `units` begin with `prefix` (ASCII, case-insensitively).
pub(super) fn starts_with(units: &[u16], prefix: &str) -> bool {
    units.len() >= prefix.len()
        && units
            .iter()
            .zip(prefix.bytes())
            .all(|(&unit, byte)| unit < 0x80 && (unit as u8).eq_ignore_ascii_case(&byte))
}

/// A name split at its last separator: its directory and its own name.
pub(super) fn split(name: &[u16]) -> (&[u16], &[u16]) {
    let at = name
        .iter()
        .rposition(|&unit| unit == SEPARATOR)
        .unwrap_or(0);
    (&name[..at], &name[at + 1..])
}

/// What an open of a driver's device reaches: the device (its DEVICE_OBJECT's address), and the
/// rest of the name after the device's (the file object's FileName; empty for the device itself).
#[derive(Clone, Copy)]
pub struct Resolved {
    pub device: u32,
    pub rest: ObName,
}

#[cfg(test)]
mod tests {
    use rtl::testing::wide;

    use super::*;

    /// A name is kept whole up to its limit, and joined from parts.
    #[test]
    fn names_are_kept_up_to_their_limit() {
        let name = ObName::of(&wide("\\Driver\\F2Kdrvload")).unwrap();
        assert_eq!(name.units(), &wide("\\Driver\\F2Kdrvload")[..]);
        assert!(ObName::of(&[0x41; MAX_NAME]).is_some());
        assert!(ObName::of(&[0x41; MAX_NAME + 1]).is_none());
        let joined = ObName::joined(&[&wide("\\Driver\\"), &wide("X")]).unwrap();
        assert_eq!(joined.units(), &wide("\\Driver\\X")[..]);
        assert!(ObName::joined(&[&[0x41; MAX_NAME], &wide("X")]).is_none());
    }

    /// A service key's own name, and a prefix compared as ASCII without regard to case.
    #[test]
    fn names_split_at_their_last_separator() {
        let key = wide("\\Registry\\Machine\\System\\X");
        let (directory, own) = split(&key);
        assert_eq!(directory, &wide("\\Registry\\Machine\\System")[..]);
        assert_eq!(own, &wide("X")[..]);
        assert!(starts_with(&key, "\\registry\\"));
        assert!(!starts_with(&wide("\\Reg"), "\\Registry\\"));
    }
}
