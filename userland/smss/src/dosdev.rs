//! The namespace smss builds from its configuration: the object directories `ObjectDirectories`
//! lists (`\Windows`, `\RPC Control`), and the DOS device names of `DOS Devices`, each a link in
//! `\??` to its target, as Windows 2000's SmpInitializeDosDevices makes them.
//!
//! - A directory is made permanent (OBJ_PERMANENT, so it outlives smss's handle), case-insensitive,
//!   and opened instead when it exists (OBJ_OPENIF).
//! - A link is made in `\??` (opened OBJ_OPENIF, as smss opens the directory the I/O manager made),
//!   permanent and case-insensitive, OBJ_OPENIF too: a name the kernel linked already (`NUL`, its
//!   own until smss's) comes back as that link (STATUS_OBJECT_NAME_EXISTS), which smss makes
//!   temporary and closes, so it goes, then makes its own in its place. A value whose target is
//!   empty only removes the old link.
//! - Only REG_SZ values are names (another type is passed over, with a line); a link's target need
//!   not exist, as a symbolic link's never must: `AUX` and `PRN` name the serial and parallel
//!   ports' own links, `MAILSLOT` and `UNC` devices F2K does not have yet, and they resolve once
//!   those come.
//!
//! Every directory and link is fatal to smss when it cannot be made, as Windows 2000's
//! configuration step fails smss's initialization.

use crate::config::{text, REG_SZ};

/// A `DOS Devices` value as a link: its name (the value's name) and its target (the value's text),
/// when the value is a REG_SZ.
pub fn link<'v>(kind: u32, name: &'v [u16], data: &'v [u16]) -> Option<(&'v [u16], &'v [u16])> {
    (kind == REG_SZ && !name.is_empty()).then(|| (name, text(data)))
}

#[cfg(all(target_arch = "x86", target_os = "windows"))]
pub use calls::*;

/// The directories and the links made on the target.
#[cfg(all(target_arch = "x86", target_os = "windows"))]
mod calls {
    use native::object::{
        create_directory,
        create_link,
        make_temporary,
        OBJ_OPENIF,
        OBJ_PERMANENT,
    };
    use native::registry::Key;
    use native::{debug, units_of, Status, Wide, OBJ_CASE_INSENSITIVE};

    use super::link;
    use crate::config::{strings, wide, ANSWER};

    /// How smss makes its permanent objects.
    const ATTRIBUTES: u32 = OBJ_CASE_INSENSITIVE | OBJ_PERMANENT | OBJ_OPENIF;

    /// The directories `list` names (ObjectDirectories' strings), made permanent.
    pub fn create_object_directories(list: &[u16]) -> Result<(), Status> {
        for name in strings(list) {
            match create_directory(None, name, ATTRIBUTES) {
                Ok(made) => debug!(
                    "smss: object directory {}: {}\n",
                    Wide(name),
                    if made.existed { "exists" } else { "created" }
                ),
                Err(status) => {
                    debug!(
                        "smss: object directory {}: not created ({:#010x})\n",
                        Wide(name),
                        status
                    );
                    return Err(status);
                }
            }
        }
        Ok(())
    }

    /// The links of `devices` (the DOS Devices subkey), each in `\??` (see the module notes).
    pub fn define_dos_devices(devices: &Key) -> Result<(), Status> {
        let dos_devices = create_directory(None, wide::<4>("\\??").units(), ATTRIBUTES)?.handle;
        let mut index = 0;
        loop {
            let mut answer = [0u8; ANSWER];
            let Some(value) = devices.enumerate(index, &mut answer)? else {
                return Ok(());
            };
            index += 1;
            let (mut name, mut data) = ([0u16; 64], [0u16; 512]);
            let (Ok(name), Ok(data)) = (
                units_of(value.name, &mut name),
                units_of(value.value.data, &mut data),
            ) else {
                debug!("smss: DOS device {}: too long, passed over\n", index - 1);
                continue;
            };
            let Some((name, target)) = link(value.value.kind, name, data) else {
                debug!(
                    "smss: DOS device {}: not a REG_SZ, passed over\n",
                    Wide(name)
                );
                continue;
            };
            let made = create_link(Some(&dos_devices), name, target, ATTRIBUTES).and_then(|made| {
                if !made.existed {
                    return Ok(false);
                }
                // The old link goes with its last handle, this one; then smss's own.
                make_temporary(&made.handle)?;
                drop(made);
                if !target.is_empty() {
                    create_link(Some(&dos_devices), name, target, ATTRIBUTES & !OBJ_OPENIF)?;
                }
                Ok(true)
            });
            match made {
                Ok(replaced) => debug!(
                    "smss: DOS device {} => {}{}\n",
                    Wide(name),
                    Wide(target),
                    if replaced { " (replaced)" } else { "" }
                ),
                Err(status) => {
                    debug!(
                        "smss: DOS device {} => {}: not linked ({:#010x})\n",
                        Wide(name),
                        Wide(target),
                        status
                    );
                    return Err(status);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn units(text: &str) -> Vec<u16> {
        text.encode_utf16().collect()
    }

    /// A REG_SZ value is a link to its text, its NUL dropped; another type, or no name, is none.
    #[test]
    fn a_dos_devices_value_is_a_link() {
        let (name, data) = (units("NUL"), units("\\Device\\Null\0"));
        assert_eq!(
            link(REG_SZ, &name, &data),
            Some((&name[..], &units("\\Device\\Null")[..]))
        );
        let empty = units("\0");
        assert_eq!(link(REG_SZ, &name, &empty), Some((&name[..], &[][..])));
        assert_eq!(link(crate::config::REG_EXPAND_SZ, &name, &data), None);
        assert_eq!(link(crate::config::REG_DWORD, &name, &[1, 0]), None);
        assert_eq!(link(REG_SZ, &[], &data), None);
    }
}
