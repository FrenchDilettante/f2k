//! The subsystems: the `SubSystems` key's `Required` list's subsystem servers, which smss starts
//! after its configuration's work (step 9 of its start, as Windows 2000's smss starts the Windows
//! subsystem's csrss.exe first), registers each as a subsystem, and waits on for ever.
//!
//! - [`Entry`] is one listed subsystem's entry as the one-pass read keeps it (main.rs's
//!   `subsystems`): the name and the data (its image and its parameters, a REG_SZ or
//!   REG_EXPAND_SZ).
//! - [`split`] takes an entry's data apart: its image (the first word) and its parameters.
//! - On the target, [`calls::start_required`] runs the list: each entry's data expanded through
//!   smss's environment (its `%SystemRoot%`), the image's NT path taken as `BootExecute`'s is, the
//!   process made and resumed (the BootExecute pattern), the process registered through the
//!   kernel's subsystem registration (its client id named), each step reported on the debugger's
//!   channel, and then the wait for ever on the processes started — a subsystem's end stops the
//!   machine (the kernel's reap), so the wait's return is only reported.
//!
//! An entry with no image (the seed's `Debug` is empty) is passed over with a line, and so is one
//! whose image is missing or cannot be started; what the boot does about a required subsystem that
//! fails is a later slice's.

use native::Full;

/// The room of a subsystem entry's name, in units.
pub const NAME: usize = 32;

/// The room of each subsystem entry's data (its image and parameters) the reading keeps, in units.
pub const ENTRY: usize = 512;

/// The most subsystem entries the reading keeps: the Required and Optional lists' names.
pub const MAX_ENTRIES: usize = 8;

const SPACE: u16 = b' ' as u16;
const TAB: u16 = b'\t' as u16;

/// One `SubSystems` entry as the one-pass read keeps it: the subsystem's name and its data (its
/// image and its parameters).
#[derive(Clone, Copy)]
pub struct Entry {
    name: [u16; NAME],
    name_len: u16,
    kind: u32,
    data: [u16; ENTRY],
    data_len: u16,
}

impl Entry {
    /// An entry with no name and no data: the reading's slots start as these.
    pub const EMPTY: Entry = Entry {
        name: [0; NAME],
        name_len: 0,
        kind: 0,
        data: [0; ENTRY],
        data_len: 0,
    };

    /// The entry of `name` of the value's type `kind` and data `data`: `Full` past the room.
    pub fn new(name: &[u16], kind: u32, data: &[u16]) -> Result<Entry, Full> {
        if name.len() > NAME || data.len() > ENTRY {
            return Err(Full);
        }
        let mut fixed_name = [0u16; NAME];
        fixed_name[..name.len()].copy_from_slice(name);
        let mut fixed_data = [0u16; ENTRY];
        fixed_data[..data.len()].copy_from_slice(data);
        Ok(Entry {
            name: fixed_name,
            name_len: name.len() as u16,
            kind,
            data: fixed_data,
            data_len: data.len() as u16,
        })
    }

    /// The subsystem's name.
    pub fn name(&self) -> &[u16] {
        &self.name[..self.name_len as usize]
    }

    /// The entry's value type (a REG_SZ or REG_EXPAND_SZ).
    pub fn kind(&self) -> u32 {
        self.kind
    }

    /// The entry's data: its image and its parameters.
    pub fn data(&self) -> &[u16] {
        &self.data[..self.data_len as usize]
    }
}

/// Whether two subsystem names are the same: ASCII letters compared without regard to case, as
/// the key's names compare (`config::is`).
fn same_name(a: &[u16], b: &[u16]) -> bool {
    a.len() == b.len()
        && a.iter().zip(b).all(|(&x, &y)| {
            u8::try_from(x).is_ok_and(|x| u8::try_from(y).is_ok_and(|y| x.eq_ignore_ascii_case(&y)))
        })
}

/// An entry's data taken apart: its image (the first word) and its parameters (what follows the
/// separating whitespace); none for an entry with no image (an empty one, or all whitespace).
pub fn split(entry: &[u16]) -> Option<(&[u16], &[u16])> {
    let start = entry
        .iter()
        .position(|&unit| unit != SPACE && unit != TAB)?;
    let rest = &entry[start..];
    let end = rest
        .iter()
        .position(|&unit| unit == SPACE || unit == TAB)
        .unwrap_or(rest.len());
    Some((&rest[..end], &rest[end..]))
}

#[cfg(all(target_arch = "x86", target_os = "windows"))]
pub use calls::*;

/// The subsystems started on the target.
#[cfg(all(target_arch = "x86", target_os = "windows"))]
mod calls {
    use native::{create_process, debug, register_subsystem, Startup, Status, Wide};

    use super::{same_name, split, Entry, MAX_ENTRIES, NAME};
    use crate::config::{self, strings, text};
    use crate::environ::value;
    use crate::execute::{image_path, MAX_PATH};

    /// The Windows subsystem's image-subsystem type (IMAGE_SUBSYSTEM_WINDOWS_GUI).
    const SUBSYSTEM_WINDOWS: u32 = 2;

    /// The statuses of an image that is not there: its file, or a directory on its path, missing.
    const STATUS_OBJECT_NAME_NOT_FOUND: Status = 0xC000_0034;
    const STATUS_OBJECT_PATH_NOT_FOUND: Status = 0xC000_003A;

    /// The longest delay one NtDelayExecution asks for, in milliseconds; the wait repeats it.
    const FOREVER: u32 = u32::MAX;

    /// `units` as ASCII bytes in `out`: the bytes, none past the room or past ASCII.
    fn ascii<'o>(units: &[u16], out: &'o mut [u8]) -> Option<&'o [u8]> {
        if units.len() > out.len() {
            return None;
        }
        for (byte, unit) in out.iter_mut().zip(units) {
            *byte = u8::try_from(*unit).ok()?;
        }
        Some(&out[..units.len()])
    }

    /// Start each subsystem of the `Required` list that has an entry, register it, and wait on the
    /// started processes for ever (see the module notes).
    pub fn start_required(required: &[u16], entries: &[Entry], startup: &Startup) {
        let fallback = config::wide::<12>("C:\\WINNT");
        let system_root = startup.variable("SystemRoot").unwrap_or(fallback.units());
        // The started subsystems: their processes and names, to wait on below.
        let mut started: [Option<(native::Process, [u16; NAME], u16)>; MAX_ENTRIES] =
            core::array::from_fn(|_| None);
        let mut count = 0;
        for name in strings(required) {
            let Some(entry) = entries.iter().find(|entry| same_name(entry.name(), name)) else {
                continue;
            };
            let mut expanded = [0u16; super::ENTRY];
            let data = match value(startup, entry.kind(), text(entry.data()), &mut expanded) {
                Some(Ok(data)) => data,
                Some(Err(status)) => {
                    debug!(
                        "smss: subsystem {}: not expanded ({:#010x})\n",
                        Wide(name),
                        status
                    );
                    continue;
                }
                None => continue,
            };
            let Some((image, _parameters)) = split(data) else {
                debug!("smss: subsystem {}: no image, passed over\n", Wide(name));
                continue;
            };
            let Ok(path) = image_path(system_root, image) else {
                debug!(
                    "smss: subsystem {}: image path too long, passed over\n",
                    Wide(name)
                );
                continue;
            };
            let process = match create_process(path.units(), data) {
                Ok(process) => process,
                Err(STATUS_OBJECT_NAME_NOT_FOUND | STATUS_OBJECT_PATH_NOT_FOUND) => {
                    debug!(
                        "smss: subsystem {}: {} not found, passed over\n",
                        Wide(name),
                        Wide(path.units())
                    );
                    continue;
                }
                Err(status) => {
                    debug!(
                        "smss: subsystem {}: not started ({:#010x})\n",
                        Wide(name),
                        status
                    );
                    continue;
                }
            };
            if let Err(status) = process.resume() {
                debug!(
                    "smss: subsystem {}: not resumed ({:#010x})\n",
                    Wide(name),
                    status
                );
                continue;
            }
            debug!(
                "smss: subsystem {}: {} started\n",
                Wide(name),
                Wide(path.units())
            );
            let mut name_bytes = [0u8; NAME];
            let mut image_bytes = [0u8; MAX_PATH];
            if let (Some(name_ascii), Some(image_ascii)) = (
                ascii(name, &mut name_bytes),
                ascii(path.units(), &mut image_bytes),
            ) {
                match register_subsystem(
                    name_ascii,
                    SUBSYSTEM_WINDOWS,
                    image_ascii,
                    process.client_id.process,
                ) {
                    Ok(()) => debug!("smss: subsystem {}: registered\n", Wide(name)),
                    Err(status) => debug!(
                        "smss: subsystem {}: not registered ({:#010x})\n",
                        Wide(name),
                        status
                    ),
                }
            }
            if count >= MAX_ENTRIES {
                break;
            }
            let mut name_copy = [0u16; NAME];
            name_copy[..name.len()].copy_from_slice(name);
            started[count] = Some((process, name_copy, name.len() as u16));
            count += 1;
        }
        // Wait for ever on the subsystems started, as Windows 2000's smss ends its start waiting on
        // them; a subsystem's end stops the machine (the kernel's reap), so the wait's return is
        // only reported.
        loop {
            for slot in started.iter().take(count).flatten() {
                let (process, name, name_len) = slot;
                let name = &name[..*name_len as usize];
                debug!("smss: subsystem {}: waiting\n", Wide(name));
                match process.wait(None).and_then(|_| process.exit_status()) {
                    Ok(status) => debug!(
                        "smss: subsystem {}: ended with {:#010x}\n",
                        Wide(name),
                        status
                    ),
                    Err(status) => debug!(
                        "smss: subsystem {}: not waited for ({:#010x})\n",
                        Wide(name),
                        status
                    ),
                }
            }
            native::delay(FOREVER);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn units(text: &str) -> Vec<u16> {
        text.encode_utf16().collect()
    }

    fn shown(units: &[u16]) -> String {
        String::from_utf16_lossy(units)
    }

    /// An entry's data splits at the first whitespace: the image is its first word, the parameters
    /// what follows; an empty or all-whitespace entry has no image.
    #[test]
    fn an_entry_splits_into_its_image_and_parameters() {
        let entry = units("csrss.exe ObjectDirectory=\\Windows SharedSection=1024,3072,512");
        let (image, parameters) = split(&entry).unwrap();
        assert_eq!(shown(image), "csrss.exe");
        assert_eq!(
            shown(parameters),
            " ObjectDirectory=\\Windows SharedSection=1024,3072,512"
        );
        let whole = units("csrss.exe");
        assert_eq!(split(&whole), Some((&whole[..], &[][..])));
        assert_eq!(split(&units("   \t ")), None);
        assert_eq!(split(&[]), None);
    }

    /// An entry keeps its name, type and data; past the room it is refused.
    #[test]
    fn an_entry_keeps_its_name_type_and_data() {
        let name = units("Windows");
        let data = units("%SystemRoot%\\System32\\csrss.exe ServerDll=basesrv,1");
        let entry = Entry::new(&name, 2, &data).unwrap();
        assert_eq!(shown(entry.name()), "Windows");
        assert_eq!(entry.kind(), 2);
        assert_eq!(
            shown(entry.data()),
            "%SystemRoot%\\System32\\csrss.exe ServerDll=basesrv,1"
        );
        assert_eq!(
            Entry::new(&[b'w' as u16; NAME + 1], 2, &data).err(),
            Some(Full)
        );
        assert_eq!(Entry::new(&name, 2, &[0u16; ENTRY + 1]).err(), Some(Full));
        // The room itself passes.
        assert!(Entry::new(&[b'w' as u16; NAME], 2, &[0u16; ENTRY]).is_ok());
    }
}
