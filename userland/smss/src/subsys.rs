//! The subsystems: the `SubSystems` key's `Required` list's subsystem servers, which smss starts
//! after its configuration's work (step 9 of its start, as Windows 2000's smss starts the Windows
//! subsystem's csrss.exe first), registers each as a subsystem, and waits on for ever.
//!
//! - [`Entry`] is one listed subsystem's entry as the one-pass read keeps it (main.rs's
//!   `subsystems`): the name and the data (its image and its parameters, a REG_SZ or
//!   REG_EXPAND_SZ).
//! - [`split`] takes an entry's data apart: its image (the first word) and its parameters.
//! - [`start_order`] puts the `Required` list's entries in the order to start them: the `Windows`
//!   entry first (its csrss.exe starts before any other subsystem), then the rest in the list's
//!   order.
//! - [`initial_request`] is the Initial Command's request to the session: the datagram's data (the
//!   command line as ASCII bytes), or none when the value is absent — no request, the boot as it
//!   was.
//! - On the target, [`calls::start_required`] runs them in that order: each entry's data expanded
//!   through smss's environment (its `%SystemRoot%`), the image's NT path taken as `BootExecute`'s
//!   is, the process made suspended, registered through the kernel's subsystem registration (its
//!   client id named) and only then resumed — a process that ended before its registration could no
//!   longer be registered, and its end would pass without the stop — each step reported on the
//!   debugger's channel (the start before the registration's outcome); then the Initial Command
//!   (from step 1 of the one-pass read) sent through the started session — a request on the
//!   session's LPC port (winlogon's), not a direct child of smss — and the wait for ever on the
//!   processes started. A subsystem's end stops the machine (the kernel's reap), so the wait's
//!   return is only reported.
//!
//! An entry with no image (an empty one) is passed over with a line, and so is one whose image
//! cannot be started for a reason other than its being missing. A `Required` entry whose image is
//! missing (its file, or a directory on its path, not found) stops the boot: there is no process
//! whose end could stop it, so smss raises STATUS_SYSTEM_PROCESS_TERMINATED (0xC000021A) itself
//! through the kernel's subsystem stop ([`required_failure_stops`]).

use native::Full;

use crate::config::{is, strings, text};

/// The room of a subsystem entry's name, in units.
pub const NAME: usize = 32;

/// The room of each subsystem entry's data (its image and parameters) the reading keeps, in units.
pub const ENTRY: usize = 512;

/// The most subsystem entries the reading keeps: the Required and Optional lists' names.
pub const MAX_ENTRIES: usize = 8;

/// The statuses of an image that is not there: its file, or a directory on its path, missing.
pub const STATUS_OBJECT_NAME_NOT_FOUND: u32 = 0xC000_0034;
pub const STATUS_OBJECT_PATH_NOT_FOUND: u32 = 0xC000_003A;

/// Whether a `Required` entry's failed start with `status` stops the boot: the image missing (its
/// file, or a directory on its path, not found) does — smss stops the machine with
/// STATUS_SYSTEM_PROCESS_TERMINATED (0xC000021A) through the kernel's subsystem stop and never
/// gets on. Any other failure is passed over, as an Optional entry's always is.
pub fn required_failure_stops(status: u32) -> bool {
    matches!(
        status,
        STATUS_OBJECT_NAME_NOT_FOUND | STATUS_OBJECT_PATH_NOT_FOUND
    )
}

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

/// The Windows subsystem's entry name: its csrss.exe starts before any other subsystem.
const WINDOWS: &str = "Windows";

/// The Initial Command's request to the session: the datagram's data — the command line (up to its
/// NUL) as ASCII bytes in `out` — or none when there is no Initial Command (the value absent: no
/// request, the boot as it was), or when the line is past the room or holds a unit past ASCII
/// (0x7F; passed over).
pub fn initial_request<'o>(command: Option<&[u16]>, out: &'o mut [u8]) -> Option<&'o [u8]> {
    let command = text(command?);
    if command.len() > out.len() {
        return None;
    }
    let bytes = &mut out[..command.len()];
    for (byte, &unit) in bytes.iter_mut().zip(command) {
        *byte = u8::try_from(unit).ok().filter(|&byte| byte <= 0x7F)?;
    }
    Some(bytes)
}

/// The SID smss's connect requires of the session's port's server: LocalSystem's, S-1-5-18 — the
/// session manager and the subsystems it starts run as LocalSystem, so a server running as any
/// other user is refused before the request is queued (STATUS_SERVER_SID_MISMATCH). The port
/// itself carries a security descriptor of the server's create, which the kernel checks on every
/// connect; this RequiredServerSid check is the connect's own second layer, on the server's side.
pub const SESSION_SID: [u8; 12] = [1, 1, 0, 0, 0, 0, 0, 5, 18, 0, 0, 0];

/// The Required list's entries in the order to start them.
pub struct StartOrder<'a> {
    entries: [Option<&'a Entry>; MAX_ENTRIES],
    count: usize,
}

impl<'a> StartOrder<'a> {
    /// The entries, in start order.
    pub fn get(&self) -> &[Option<&'a Entry>] {
        &self.entries[..self.count]
    }
}

/// The Required list's entries in the order to start them: the entry named `Windows` first (its
/// csrss.exe starts before any other subsystem), then the remaining entries in the list's order.
/// A listed name the read has no entry for is left out.
pub fn start_order<'a>(required: &[u16], entries: &'a [Entry]) -> StartOrder<'a> {
    let mut order = StartOrder {
        entries: [None; MAX_ENTRIES],
        count: 0,
    };
    // The Windows subsystem's entry goes first.
    if let Some(name) = strings(required).find(|name| is(name, WINDOWS)) {
        if let Some(entry) = entries.iter().find(|entry| same_name(entry.name(), name)) {
            order.entries[0] = Some(entry);
            order.count = 1;
        }
    }
    // Then the rest, in the list's order.
    for name in strings(required) {
        if is(name, WINDOWS) {
            continue;
        }
        if let Some(entry) = entries.iter().find(|entry| same_name(entry.name(), name)) {
            if order.count < MAX_ENTRIES {
                order.entries[order.count] = Some(entry);
                order.count += 1;
            }
        }
    }
    order
}

#[cfg(all(target_arch = "x86", target_os = "windows"))]
pub use calls::*;

/// The subsystems started on the target.
#[cfg(all(target_arch = "x86", target_os = "windows"))]
mod calls {
    use native::port::{self, ConnectRequest};
    use native::{
        create_process,
        debug,
        register_subsystem,
        Startup,
        Status,
        Wide,
        STATUS_SUCCESS,
    };

    use super::{
        initial_request,
        required_failure_stops,
        split,
        start_order,
        Entry,
        MAX_ENTRIES,
        NAME,
        SESSION_SID,
        STATUS_OBJECT_NAME_NOT_FOUND,
    };
    use crate::config::{self, text};
    use crate::environ::value;
    use crate::execute::{image_path, MAX_PATH};

    /// The Windows subsystem's image-subsystem type (IMAGE_SUBSYSTEM_WINDOWS_GUI).
    const SUBSYSTEM_WINDOWS: u32 = 2;

    /// The longest delay one NtDelayExecution asks for, in milliseconds; the wait repeats it.
    const FOREVER: u32 = u32::MAX;

    /// The session's LPC port the Initial Command goes through: winlogon's, the started session's
    /// server, where the started winlogon listens.
    const SESSION_PORT: &str = "\\BaseNamedObjects\\f2k-winlogon";

    /// How long to wait between the connects while the session's port is not there yet (the
    /// started winlogon has not made it), in milliseconds.
    const CONNECT_WAIT: u32 = 100;

    /// How many times the connect is tried before the Initial Command is passed over.
    const CONNECT_TRIES: u32 = 100;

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

    /// Stop the boot for the `Required` subsystem `name` whose image failed to start with
    /// `status`: the kernel's subsystem stop, which never returns — the machine stops with
    /// STATUS_SYSTEM_PROCESS_TERMINATED (0xC000021A), the status as the stop's first parameter.
    fn stop_subsystem(name: &[u16], status: Status) -> ! {
        let mut name_bytes = [0u8; NAME];
        let name_ascii = ascii(name, &mut name_bytes).unwrap_or(b"?");
        native::stop_subsystem(name_ascii, status)
    }

    /// Send the Initial Command (SM5) through the started session: a request on the session's LPC
    /// port (winlogon's), not a direct child of smss. Absent (the value was not read): no request,
    /// the boot as it was. Present: the command line expanded through smss's environment, then
    /// connected to the session's port — requiring [`super::SESSION_SID`] of the port's server —
    /// and sent as a datagram, each step reported on the debugger's channel; the connect is
    /// retried while the started winlogon has not made its port yet.
    fn send_initial_command(initial: Option<(u32, &[u16])>, startup: &Startup) {
        let Some((kind, data)) = initial else {
            return;
        };
        let mut expanded = [0u16; super::ENTRY];
        let command = match value(startup, kind, text(data), &mut expanded) {
            Some(Ok(command)) => command,
            Some(Err(status)) => {
                debug!(
                    "smss: Initial Command: not expanded ({:#010x}), passed over\n",
                    status
                );
                return;
            }
            None => return,
        };
        let mut bytes = [0u8; port::MAX_DATA];
        let Some(request) = initial_request(Some(command), &mut bytes) else {
            debug!("smss: Initial Command: not ASCII or too long, passed over\n");
            return;
        };
        let name = config::wide::<64>(SESSION_PORT);
        let mut info = [0u8; 4];
        let mut tries = 0;
        let client = loop {
            tries += 1;
            let reply = match port::connect(&mut ConnectRequest {
                name: name.units(),
                required_sid: Some(&SESSION_SID),
                info: &mut info,
                offered: 0,
            }) {
                Ok(reply) => reply,
                Err(status) => {
                    debug!(
                        "smss: Initial Command: not connected ({:#010x}), passed over\n",
                        status
                    );
                    return;
                }
            };
            if reply.status == STATUS_SUCCESS {
                if let Some(client) = reply.port {
                    break client;
                }
            }
            if reply.status != STATUS_OBJECT_NAME_NOT_FOUND || tries >= CONNECT_TRIES {
                debug!(
                    "smss: Initial Command: the session's port not answered ({:#010x}), passed over\n",
                    reply.status
                );
                return;
            }
            native::delay(CONNECT_WAIT);
        };
        match port::request(&client, &port::Message::of(request)) {
            Ok(()) => debug!(
                "smss: Initial Command: {} sent to the session\n",
                Wide(command)
            ),
            Err(status) => debug!("smss: Initial Command: not sent ({:#010x})\n", status),
        }
    }

    /// Start each subsystem of the `Required` list in [`super::start_order`]'s order, registering
    /// it before its resume, send the Initial Command through the started session, and wait on the
    /// started processes for ever (see the module notes). A `Required` entry whose image is missing
    /// stops the boot instead ([`super::required_failure_stops`]): the machine stops with
    /// 0xC000021A, so the Initial Command's send and the wait are never reached.
    pub fn start_required(
        required: &[u16],
        entries: &[Entry],
        initial: Option<(u32, &[u16])>,
        startup: &Startup,
    ) {
        let fallback = config::wide::<12>("C:\\WINNT");
        let system_root = startup.variable("SystemRoot").unwrap_or(fallback.units());
        // The started subsystems: their processes and names, to wait on below.
        let mut started: [Option<(native::Process, [u16; NAME], u16)>; MAX_ENTRIES] =
            core::array::from_fn(|_| None);
        let mut count = 0;
        for slot in start_order(required, entries).get() {
            let Some(entry) = slot else { continue };
            let name = entry.name();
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
                Err(status) if required_failure_stops(status) => {
                    debug!(
                        "smss: subsystem {}: {} not found, stopping the boot\n",
                        Wide(name),
                        Wide(path.units())
                    );
                    stop_subsystem(name, status);
                }
                Err(status) => {
                    debug!(
                        "smss: subsystem {}: not started ({:#010x}), passed over\n",
                        Wide(name),
                        status
                    );
                    continue;
                }
            };
            // Registered while its first thread is still suspended, so it cannot end before the
            // kernel knows it as a subsystem: an ended process can no longer be registered, and its
            // end would then pass without the stop. The outcome is reported after the resume, so
            // the lines keep their order (started, then registered); a failed registration still
            // resumes the process, which runs unregistered.
            let mut name_bytes = [0u8; NAME];
            let mut image_bytes = [0u8; MAX_PATH];
            let registered = match (
                ascii(name, &mut name_bytes),
                ascii(path.units(), &mut image_bytes),
            ) {
                (Some(name_ascii), Some(image_ascii)) => Some(register_subsystem(
                    name_ascii,
                    SUBSYSTEM_WINDOWS,
                    image_ascii,
                    process.client_id.process,
                )),
                _ => None,
            };
            let resumed = process.resume();
            match resumed {
                Ok(_) => debug!(
                    "smss: subsystem {}: {} started\n",
                    Wide(name),
                    Wide(path.units())
                ),
                Err(status) => debug!(
                    "smss: subsystem {}: not resumed ({:#010x})\n",
                    Wide(name),
                    status
                ),
            }
            match registered {
                Some(Ok(())) => debug!("smss: subsystem {}: registered\n", Wide(name)),
                Some(Err(status)) => debug!(
                    "smss: subsystem {}: not registered ({:#010x})\n",
                    Wide(name),
                    status
                ),
                None => {}
            }
            if resumed.is_err() {
                continue;
            }
            if count >= MAX_ENTRIES {
                break;
            }
            let mut name_copy = [0u16; NAME];
            name_copy[..name.len()].copy_from_slice(name);
            started[count] = Some((process, name_copy, name.len() as u16));
            count += 1;
        }
        // The Initial Command (SM5), through the started session, before the wait: a request on
        // the session's LPC port (see the module notes).
        send_initial_command(initial, startup);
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

    /// A `Required` entry's failed start stops the boot when its image is missing (the file, or a
    /// directory on its path, not found); any other failure is passed over.
    #[test]
    fn a_required_entry_stops_the_boot_only_when_its_image_is_missing() {
        assert!(required_failure_stops(STATUS_OBJECT_NAME_NOT_FOUND));
        assert!(required_failure_stops(STATUS_OBJECT_PATH_NOT_FOUND));
        assert!(!required_failure_stops(0), "success starts the subsystem");
        assert!(
            !required_failure_stops(0xC000_0135),
            "STATUS_DLL_NOT_FOUND: passed over"
        );
        assert!(!required_failure_stops(0xC000_0001));
        assert!(!required_failure_stops(0xC000_007A));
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

    /// The Initial Command's request to the session: the command line as the datagram's ASCII
    /// data, or none when the value is absent (no request, the boot as it was), past the room, or
    /// not ASCII (passed over); the string's NUL is not carried.
    #[test]
    fn the_initial_command_builds_the_sessions_request() {
        let mut out = [0u8; 64];
        // Absent: no request at all.
        assert_eq!(initial_request(None, &mut out), None);
        // Present: the command line as bytes, its NUL not carried.
        let command = units("C:\\WINNT\\System32\\userinit.exe\0");
        assert_eq!(
            initial_request(Some(&command), &mut out),
            Some(b"C:\\WINNT\\System32\\userinit.exe".as_slice())
        );
        // An empty line is present: an empty request.
        assert_eq!(
            initial_request(Some(&units("\0")), &mut out),
            Some(b"".as_slice())
        );
        // Past ASCII (0x7F), whether it fits a byte (0x80-0xFF) or not: no request, passed over.
        assert_eq!(initial_request(Some(&units("caf\u{e9}")), &mut out), None);
        assert_eq!(initial_request(Some(&units("caf\u{100}")), &mut out), None);
        let mut small = [0u8; 4];
        assert_eq!(
            initial_request(Some(&units("a command line too long")), &mut small),
            None
        );
    }

    /// The session port's required SID is LocalSystem's, S-1-5-18: revision 1, authority 5, the one
    /// subauthority 18.
    #[test]
    fn the_sessions_required_sid_is_local_systems() {
        assert_eq!(SESSION_SID[0], 1, "the revision");
        assert_eq!(&SESSION_SID[2..8], &[0, 0, 0, 0, 0, 5], "the authority");
        assert_eq!(
            u32::from_le_bytes(SESSION_SID[8..12].try_into().unwrap()),
            18,
            "the subauthority"
        );
    }

    fn entry(name: &str, data: &str) -> Entry {
        Entry::new(&units(name), 2, &units(data)).unwrap()
    }

    fn ordered_names(required: &[u16], entries: &[Entry]) -> Vec<String> {
        start_order(required, entries)
            .get()
            .iter()
            .map(|slot| shown(slot.unwrap().name()))
            .collect()
    }

    /// The start order: the `Windows` entry first, then the remaining Required entries in the
    /// list's order; the name compares without regard to case, a listed name with no entry is
    /// left out, and the order holds at most MAX_ENTRIES.
    #[test]
    fn the_windows_entry_starts_first_then_the_rest_in_list_order() {
        let entries = [
            entry("Debug", "%SystemRoot%\\System32\\winlogon.exe"),
            entry("Windows", "%SystemRoot%\\System32\\csrss.exe Windows=On"),
        ];
        // The seed's list, Debug before Windows: Windows still starts first.
        let required = units("Debug\0Windows\0\0");
        assert_eq!(ordered_names(&required, &entries), ["Windows", "Debug"]);
        // The list's name matches the entry in any case.
        let required = units("Debug\0WINDOWS\0\0");
        assert_eq!(ordered_names(&required, &entries), ["Windows", "Debug"]);
        // A list without Windows keeps its order.
        let other = [entry("Posix", "psxss.exe"), entry("Debug", "winlogon.exe")];
        let required = units("Posix\0Debug\0\0");
        assert_eq!(ordered_names(&required, &other), ["Posix", "Debug"]);
        // A listed name with no entry is left out; an empty list orders nothing.
        let required = units("Missing\0Debug\0Windows\0\0");
        assert_eq!(ordered_names(&required, &entries), ["Windows", "Debug"]);
        assert!(ordered_names(&[], &entries).is_empty());
        // The order holds at most MAX_ENTRIES entries.
        let many: Vec<Entry> = (0..MAX_ENTRIES + 1)
            .map(|index| entry(&format!("S{index}"), "x.exe"))
            .chain([entry("Windows", "csrss.exe")])
            .collect();
        let required: Vec<u16> = many
            .iter()
            .map(|entry| shown(entry.name()))
            .collect::<Vec<String>>()
            .join("\0")
            .encode_utf16()
            .chain([0, 0])
            .collect();
        let order = start_order(&required, &many);
        assert_eq!(order.get().len(), MAX_ENTRIES);
        assert_eq!(shown(order.get()[0].unwrap().name()), "Windows");
    }
}
