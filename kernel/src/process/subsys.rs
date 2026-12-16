//! The subsystem seam: a user process registered as a subsystem, and the reap path's
//! "a subsystem ended → stop".
//!
//! The session manager registers each subsystem it starts (name, type, image path) through the
//! internal service [`SYS_SUBSYS_REGISTER`](crate::user::syscall::SYS_SUBSYS_REGISTER), and reads
//! the registrations back through [`SYS_SUBSYS_QUERY`](crate::user::syscall::SYS_SUBSYS_QUERY).
//! The registration is kept in two places: the registry ([`REGISTRY`]), which answers queries by
//! name, and the process record's own state (see [`Process::subsystem`]), which the reap path
//! reads so a reaped process that is a registered subsystem stops the machine with
//! STATUS_SYSTEM_PROCESS_TERMINATED (the 0xC000021A stop, [`reaped`]), its exit status the stop's
//! first parameter — the shape of the session manager's own [`super::smss::ended_stop`].
//!
//! Only the boot's session manager may register ([`super::smss::is_session_manager`]): the service
//! refuses any other caller with STATUS_ACCESS_DENIED, so no user process can mark a process as a
//! subsystem and stop the machine by ending. The registered process is the one the call's last
//! argument names by its client id — the subsystem the session manager just started — not
//! necessarily the caller.
//!
//! A required subsystem that never started (its image missing) has no process whose reap could
//! stop the machine, so the session manager stops the machine itself through the internal service
//! [`SYS_SUBSYS_STOP`](crate::user::syscall::SYS_SUBSYS_STOP): [`stop`] raises the same
//! STATUS_SYSTEM_PROCESS_TERMINATED stop the reap path raises, the failure's status as the first
//! parameter ([`failed_stop`]). The stop service is restricted to the session manager as the
//! registration is: any other caller is refused with STATUS_ACCESS_DENIED.
//!
//! The registry is empty until a process registers, and nothing but the reap path reads it, so a
//! boot that registers no subsystem behaves exactly as before: the reap of an unregistered
//! process changes nothing. The boot-time table of kernel subsystems
//! ([`crate::boot::subsys`]) is a separate thing and stays as it is.

use super::Process;
use crate::level::{At, Passive};
use crate::status::NtStatus;
use crate::sync::ShortLock;

/// The most subsystems a boot can register: a handful on Windows 2000 (the console subsystem,
/// the logon one, and the optional ones), so a small fixed table holds them.
pub const MAX_SUBSYSTEMS: usize = 8;

/// The room for a subsystem's name: the room of the session manager's subsystem entry name
/// (`NAME` in `userland/smss/src/subsys.rs`, a separate crate, so the two are kept in step by
/// hand). Not the process-name room: a SubSystems value name may be longer than an image name.
pub const SUBSYSTEM_NAME_ROOM: usize = 32;

/// The room for a subsystem's image path: Win32's MAX_PATH.
pub const IMAGE_ROOM: usize = 260;

/// A subsystem registration: the name, the type and the image path a process registered itself
/// with. Fixed-size, so it rides in the process record and the registry without a heap.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Registration {
    /// The subsystem's name, NUL-padded.
    name: [u8; SUBSYSTEM_NAME_ROOM],
    /// The name's length in bytes.
    name_len: u16,
    /// The subsystem's type: an image-subsystem value (`rtl::image::SUBSYSTEM_*`, the SubSystems
    /// key's Type).
    pub kind: u32,
    /// The subsystem's image path, NUL-padded.
    image: [u8; IMAGE_ROOM],
    /// The image path's length in bytes.
    image_len: u16,
}

impl Registration {
    /// The registration of `name`, `kind`, `image`: STATUS_OBJECT_NAME_INVALID for an empty name or
    /// image, STATUS_NAME_TOO_LONG for one past its room.
    pub fn new(name: &[u8], kind: u32, image: &[u8]) -> Result<Registration, NtStatus> {
        use crate::status::*;
        if name.is_empty() || image.is_empty() {
            return Err(STATUS_OBJECT_NAME_INVALID);
        }
        if name.len() > SUBSYSTEM_NAME_ROOM || image.len() > IMAGE_ROOM {
            return Err(STATUS_NAME_TOO_LONG);
        }
        let mut fixed_name = [0u8; SUBSYSTEM_NAME_ROOM];
        fixed_name[..name.len()].copy_from_slice(name);
        let mut fixed_image = [0u8; IMAGE_ROOM];
        fixed_image[..image.len()].copy_from_slice(image);
        Ok(Registration {
            name: fixed_name,
            name_len: name.len() as u16,
            kind,
            image: fixed_image,
            image_len: image.len() as u16,
        })
    }

    /// The subsystem's name.
    pub fn name(&self) -> &str {
        core::str::from_utf8(&self.name[..self.name_len as usize]).unwrap_or("?")
    }

    /// The subsystem's image path.
    pub fn image(&self) -> &[u8] {
        &self.image[..self.image_len as usize]
    }
}

/// Whether two subsystem names are the same: object names compare case-insensitively.
fn same_name(a: &[u8], b: &[u8]) -> bool {
    a.eq_ignore_ascii_case(b)
}

/// One registry entry: a registration and the client id of the process that made it.
#[derive(Clone, Copy)]
struct Entry {
    registration: Registration,
    process: u32,
}

/// The subsystem registry: the registrations by name, in a fixed table.
struct Registry {
    entries: [Option<Entry>; MAX_SUBSYSTEMS],
}

impl Registry {
    /// An empty registry.
    const fn new() -> Self {
        Registry {
            entries: [None; MAX_SUBSYSTEMS],
        }
    }

    /// Register `process` `process_id` as the subsystem `name`, `kind`, `image`: the
    /// registration, or STATUS_OBJECT_NAME_COLLISION for a name registered already,
    /// STATUS_INSUFFICIENT_RESOURCES for a full table (the name and image checks are
    /// [`Registration::new`]'s).
    fn register(
        &mut self,
        process_id: u32,
        name: &[u8],
        kind: u32,
        image: &[u8],
    ) -> Result<Registration, NtStatus> {
        use crate::status::*;
        let registration = Registration::new(name, kind, image)?;
        if self.query(name).is_some() {
            return Err(STATUS_OBJECT_NAME_COLLISION);
        }
        let slot = self.entries.iter_mut().find(|entry| entry.is_none());
        let Some(slot) = slot else {
            return Err(STATUS_INSUFFICIENT_RESOURCES);
        };
        *slot = Some(Entry {
            registration,
            process: process_id,
        });
        Ok(registration)
    }

    /// The registration of the subsystem `name`, with the client id of the process that made it;
    /// none for a name not registered.
    fn query(&self, name: &[u8]) -> Option<(u32, Registration)> {
        self.entries
            .iter()
            .flatten()
            .find(|entry| {
                same_name(
                    &entry.registration.name[..entry.registration.name_len as usize],
                    name,
                )
            })
            .map(|entry| (entry.process, entry.registration))
    }

    /// Remove the registration of the subsystem `name`: none when it is not registered.
    fn unregister(&mut self, name: &[u8]) {
        let slot = self.entries.iter_mut().find(|entry| {
            entry.as_ref().is_some_and(|entry| {
                same_name(
                    &entry.registration.name[..entry.registration.name_len as usize],
                    name,
                )
            })
        });
        if let Some(slot) = slot {
            *slot = None;
        }
    }
}

/// The subsystem registry, behind its lock (held for each registration or query, never across a
/// wait or a copy of user memory).
static REGISTRY: ShortLock<Registry> = ShortLock::new(Registry::new());

/// Run `work` on the registry, locked: the bridge for the static, which its callers reach without a
/// passive token of their own (the same entry the process's parts use, see
/// [`super::eprocess`]).
fn with_registry<R>(work: impl FnOnce(&mut Registry) -> R) -> R {
    assert_eq!(
        crate::pcr::pcr().current(),
        crate::interrupt::irql::PASSIVE,
        "the subsystem registry's lock taken above the passive level"
    );
    // SAFETY: a passive entry (see `At::enter`): the ledger reads the passive level, and the token
    // stays on this thread, dropped with this frame.
    let mut passive = unsafe { At::<Passive>::enter() };
    let mut registry = REGISTRY.lock(&mut passive);
    work(&mut registry)
}

/// Register the `target` process as a subsystem (`name`, `kind`, `image`): the registration, kept
/// in the registry and in the target's own record. Only the boot's session manager may make the
/// call: STATUS_ACCESS_DENIED for any other `caller` (see [`super::smss::is_session_manager`]),
/// STATUS_OBJECT_NAME_COLLISION for a name registered already or for a target that registered
/// already — the first registration stands, and the target check runs before the registry is
/// touched, so the two records can never diverge — STATUS_INSUFFICIENT_RESOURCES for a full
/// registry, STATUS_INVALID_PARAMETER for a target that has ended (its reap is due or
/// done: the liveness check and the set hold the target's state lock together, so it cannot end
/// between them, and the registry entry is rolled back then).
pub fn register(
    caller: &Process,
    target: &Process,
    name: &[u8],
    kind: u32,
    image: &[u8],
) -> Result<Registration, NtStatus> {
    use crate::status::{STATUS_ACCESS_DENIED, STATUS_OBJECT_NAME_COLLISION};
    if !super::smss::is_session_manager(caller) {
        return Err(STATUS_ACCESS_DENIED);
    }
    if target.subsystem().is_some() && target.end().is_none() {
        // A live process registers at most once: refuse before the registry is touched, so the
        // registry and the process record can never diverge and no rollback is needed. An ended
        // target falls through to the set below, which refuses it and rolls the entry back.
        return Err(STATUS_OBJECT_NAME_COLLISION);
    }
    let registration = with_registry(|registry| registry.register(target.id(), name, kind, image))?;
    if let Err(status) = target.try_set_subsystem(registration) {
        // The target ended between its lookup and the set: drop the registry entry again, so a
        // reaped process is never left registered.
        with_registry(|registry| registry.unregister(name));
        return Err(status);
    }
    Ok(registration)
}

/// The registration of the subsystem `name`, with the client id of the process that made it; none
/// for a name not registered.
pub fn query(name: &[u8]) -> Option<(u32, Registration)> {
    with_registry(|registry| registry.query(name))
}

/// At a process's reap: when `process` is a registered subsystem and ended (`end`), the machine
/// stops with STATUS_SYSTEM_PROCESS_TERMINATED (the 0xC000021A stop), its exit status the stop's
/// first parameter ([`ended_stop`]). An unregistered process changes nothing.
#[cfg(target_arch = "x86")]
pub fn reaped(process: &Process, end: super::exit::ProcessEnd) {
    let Some(registration) = process.subsystem() else {
        return;
    };
    let status = ended_stop(end);
    crate::stop!(
        SYSTEM_PROCESS_TERMINATED,
        [status, 0, 0, 0],
        "process",
        "subsystem {} ended in phase 1 (status {status:#010x})",
        registration.name()
    )
}

/// The stop for a registered subsystem's end `end`: STATUS_SYSTEM_PROCESS_TERMINATED's first
/// parameter, the exit status — the shape of the session manager's own
/// [`super::smss::ended_stop`].
pub fn ended_stop(end: super::exit::ProcessEnd) -> u32 {
    end.exit_status()
}

/// The stop's four parameters for a required subsystem that failed with `status`: the failure's
/// status first, the rest zero — the same shape as a registered subsystem's end's stop
/// ([`ended_stop`]).
pub fn failed_stop(status: u32) -> [u32; 4] {
    [status, 0, 0, 0]
}

/// The stop for the required subsystem `name` that failed with `status`:
/// STATUS_SYSTEM_PROCESS_TERMINATED (the 0xC000021A stop), the failure's status as its first
/// parameter ([`failed_stop`]). Only the boot's session manager may raise it: STATUS_ACCESS_DENIED
/// for any other `caller`, checked before anything else, as the registration's caller check is. On
/// the target the stop never returns; the host build answers Ok(()) once the check passed, so its
/// tests pin the check and [`failed_stop`].
pub fn stop(caller: &Process, name: &[u8], status: u32) -> Result<(), NtStatus> {
    use crate::status::STATUS_ACCESS_DENIED;
    if !super::smss::is_session_manager(caller) {
        return Err(STATUS_ACCESS_DENIED);
    }
    raise(name, status);
    #[cfg(not(target_arch = "x86"))]
    Ok(())
}

/// Raise the stop for the subsystem `name` that failed with `status`: never returns.
#[cfg(target_arch = "x86")]
fn raise(name: &[u8], status: u32) -> ! {
    let [p1, p2, p3, p4] = failed_stop(status);
    crate::stop!(
        SYSTEM_PROCESS_TERMINATED,
        [p1, p2, p3, p4],
        "process",
        "subsystem {} not started (status {status:#010x})",
        core::str::from_utf8(name).unwrap_or("?")
    )
}

/// The host build's stand-in: the host stops nothing.
#[cfg(not(target_arch = "x86"))]
fn raise(_name: &[u8], _status: u32) {}

/// The service the dispatcher raises SYS_SUBSYS_REGISTER into: its six dword arguments — the
/// name's pointer and length, the subsystem type, the image path's pointer and length, and the
/// client id of the process to register (the subsystem the caller just started) — and its body.
pub const REGISTER_SERVICE: (u32, crate::user::syscall::ServiceFn) = (24, register_service);

/// The service the dispatcher raises SYS_SUBSYS_QUERY into: its four dword arguments — the name's
/// pointer and length, the answer buffer's pointer and its length in bytes — and its body.
pub const QUERY_SERVICE: (u32, crate::user::syscall::ServiceFn) = (16, query_service);

/// The service the dispatcher raises SYS_SUBSYS_STOP into: its three dword arguments — the
/// subsystem name's pointer and length, and the failure's status (12 bytes) — and its body.
pub const STOP_SERVICE: (u32, crate::user::syscall::ServiceFn) = (12, stop_service);

/// The query's answer, as written to the caller's buffer: the registering process's client id, the
/// subsystem type, the image path's length in bytes, then the path's bytes.
pub const QUERY_OUT_HEADER: usize = 12;

/// Register a process as a subsystem: read its name, type and image path from the caller's memory,
/// resolve the process the last argument names by its client id, and register it (see the module
/// notes).
#[cfg(target_arch = "x86")]
fn register_service(frame: &mut crate::user::TrapFrame, args: &[u32], passive: &mut At<Passive>) {
    use crate::nt::call::{NtCall, UserAddr};
    let mut call = NtCall::new(frame, passive);
    let result = register_call(
        UserAddr(args[0]),
        args[1],
        args[2],
        UserAddr(args[3]),
        args[4],
        args[5],
        call.process(),
    );
    call.finish(result);
}

/// Query the registrations by name: write the answer (see [`QUERY_OUT_HEADER`]) into the caller's
/// buffer, or STATUS_OBJECT_NAME_NOT_FOUND for a name not registered.
#[cfg(target_arch = "x86")]
fn query_service(frame: &mut crate::user::TrapFrame, args: &[u32], passive: &mut At<Passive>) {
    use crate::nt::call::{NtCall, UserAddr};
    let call = NtCall::new(frame, passive);
    let result = query_call(UserAddr(args[0]), args[1], UserAddr(args[2]), args[3]);
    call.finish(result);
}

/// The register call's body: refuse any caller that is not the boot's session manager first (see
/// [`register`]), then read the name and the image path from the caller's memory, resolve the
/// process of client id `target_id` (the subsystem the caller started), and register it. An
/// unreadable range is STATUS_ACCESS_VIOLATION; an id naming no live process is
/// STATUS_INVALID_PARAMETER.
#[cfg(target_arch = "x86")]
fn register_call(
    name_at: crate::nt::call::UserAddr,
    name_len: u32,
    kind: u32,
    image_at: crate::nt::call::UserAddr,
    image_len: u32,
    target_id: u32,
    caller: &Process,
) -> crate::nt::call::NtResult {
    use crate::status::*;
    // The caller check first: only the boot's session manager registers, and any other caller is
    // refused before anything else — before its memory is read or the target id resolved — so a
    // non-smss caller always gets STATUS_ACCESS_DENIED, whatever it points at (no live-id
    // oracle). `register` checks it again, where the host tests reach it.
    if !super::smss::is_session_manager(caller) {
        return Err(STATUS_ACCESS_DENIED);
    }
    let mut name_buffer = [0u8; SUBSYSTEM_NAME_ROOM];
    let name = read_counted(name_at, name_len, &mut name_buffer)?;
    let mut image_buffer = [0u8; IMAGE_ROOM];
    let image = read_counted(image_at, image_len, &mut image_buffer)?;
    let object = crate::process::pool::by_client_id(target_id)
        .and_then(crate::process::pool::of_object)
        .ok_or(STATUS_INVALID_PARAMETER)?;
    register(caller, object, name, kind, image)?;
    Ok(STATUS_SUCCESS)
}

/// The query call's body: the registration of `name`, written to the caller's buffer at `out` of
/// `out_len` bytes; STATUS_OBJECT_NAME_NOT_FOUND for a name not registered, STATUS_BUFFER_TOO_SMALL
/// for a buffer that cannot hold the answer.
#[cfg(target_arch = "x86")]
fn query_call(
    name_at: crate::nt::call::UserAddr,
    name_len: u32,
    out: crate::nt::call::UserAddr,
    out_len: u32,
) -> crate::nt::call::NtResult {
    use crate::status::*;
    let mut name_buffer = [0u8; SUBSYSTEM_NAME_ROOM];
    let name = read_counted(name_at, name_len, &mut name_buffer)?;
    let Some((process, registration)) = query(name) else {
        return Err(STATUS_OBJECT_NAME_NOT_FOUND);
    };
    let image = registration.image();
    let needed = (QUERY_OUT_HEADER + image.len()) as u32;
    if out_len < needed {
        return Err(STATUS_BUFFER_TOO_SMALL);
    }
    let mut answer = [0u8; QUERY_OUT_HEADER];
    answer[0..4].copy_from_slice(&process.to_ne_bytes());
    answer[4..8].copy_from_slice(&registration.kind.to_ne_bytes());
    answer[8..12].copy_from_slice(&(image.len() as u32).to_ne_bytes());
    crate::user::syscall::write_user(out.0, &answer)?;
    crate::user::syscall::write_user(out.0 + QUERY_OUT_HEADER as u32, image)?;
    Ok(STATUS_SUCCESS)
}

/// Read a counted byte string of `len` bytes at `at` into `buffer`, answering its first `len`
/// bytes: STATUS_NAME_TOO_LONG past the buffer's room, STATUS_ACCESS_VIOLATION for an unreadable
/// range.
#[cfg(target_arch = "x86")]
fn read_counted(
    at: crate::nt::call::UserAddr,
    len: u32,
    buffer: &mut [u8],
) -> Result<&[u8], NtStatus> {
    use crate::status::*;
    let length = len as usize;
    if length > buffer.len() {
        return Err(STATUS_NAME_TOO_LONG);
    }
    let bytes = &mut buffer[..length];
    crate::user::syscall::read_user(at.0, bytes)?;
    Ok(bytes)
}

/// Host builds compile the dispatch but never raise it.
#[cfg(not(target_arch = "x86"))]
fn register_service(
    _frame: &mut crate::user::TrapFrame,
    _args: &[u32],
    _passive: &mut At<Passive>,
) {
    unreachable!("the gate is the target's");
}

/// Stop the machine for the subsystem `name` that failed with `status`: refuse any caller that is
/// not the boot's session manager first (see [`stop`]), then read the name from the caller's
/// memory, a name too long or unreadable standing as `?`. A served call never returns.
#[cfg(target_arch = "x86")]
fn stop_call(
    name_at: crate::nt::call::UserAddr,
    name_len: u32,
    status: u32,
    caller: &Process,
) -> crate::nt::call::NtResult {
    use crate::status::*;
    // The caller check first: only the boot's session manager stops the machine, and any other
    // caller is refused before its memory is read — so a non-smss caller always gets
    // STATUS_ACCESS_DENIED, whatever it points at. `stop` checks it again, where the host tests
    // reach it.
    if !super::smss::is_session_manager(caller) {
        return Err(STATUS_ACCESS_DENIED);
    }
    // Past the check, nothing refuses the stop: the session manager asked to stop the machine,
    // and the name is only text on the stop screen, so a name too long or unreadable stops it
    // with a placeholder. A refusal here would leave the session manager with no way to stop.
    let mut name_buffer = [0u8; SUBSYSTEM_NAME_ROOM];
    let name = read_counted(name_at, name_len, &mut name_buffer).unwrap_or(b"?");
    stop(caller, name, status)?;
    Ok(STATUS_SUCCESS)
}

/// The stop service's dispatcher entry: its three dword arguments and its body (see
/// [`STOP_SERVICE`]).
#[cfg(target_arch = "x86")]
fn stop_service(frame: &mut crate::user::TrapFrame, args: &[u32], passive: &mut At<Passive>) {
    use crate::nt::call::{NtCall, UserAddr};
    let mut call = NtCall::new(frame, passive);
    let result = stop_call(UserAddr(args[0]), args[1], args[2], call.process());
    call.finish(result);
}

/// Host builds compile the dispatch but never raise it.
#[cfg(not(target_arch = "x86"))]
fn stop_service(_frame: &mut crate::user::TrapFrame, _args: &[u32], _passive: &mut At<Passive>) {
    unreachable!("the gate is the target's");
}

/// Host builds compile the dispatch but never raise it.
#[cfg(not(target_arch = "x86"))]
fn query_service(_frame: &mut crate::user::TrapFrame, _args: &[u32], _passive: &mut At<Passive>) {
    unreachable!("the gate is the target's");
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use super::*;
    use crate::process::eprocess::tests::{fresh_process, fresh_process_with_serial};
    use crate::process::exit::{Fault, ProcessEnd};
    use crate::status::*;

    /// The tests that record a session-manager serial share it, so they run one at a time.
    static SERIAL_LOCK: Mutex<()> = Mutex::new(());

    /// A registry as the tests build it, local to each test.
    fn registry() -> Registry {
        Registry::new()
    }

    /// Register and query round-trip: the registration comes back by name, with the registering
    /// process's id, name, type and image intact.
    #[test]
    fn register_and_query_round_trip() {
        let mut registry = registry();
        let registration = registry
            .register(0x44, b"csrss", 2, b"\\SystemRoot\\System32\\csrss.exe")
            .unwrap();
        assert_eq!(registration.name(), "csrss");
        assert_eq!(registration.kind, 2);
        assert_eq!(registration.image(), b"\\SystemRoot\\System32\\csrss.exe");
        let (process, found) = registry.query(b"csrss").unwrap();
        assert_eq!(process, 0x44);
        assert_eq!(found, registration);
        // The name compares case-insensitively, as an object name does.
        assert_eq!(registry.query(b"CSRSS"), Some((0x44, registration)));
        // A second name registers beside the first.
        registry
            .register(
                0x88,
                b"winlogon",
                2,
                b"\\SystemRoot\\System32\\winlogon.exe",
            )
            .unwrap();
        assert!(registry.query(b"csrss").is_some());
        assert_eq!(registry.query(b"winlogon").unwrap().0, 0x88);
    }

    /// A duplicate registration is refused: the name already registered, whatever its case, and
    /// the first registration stands.
    #[test]
    fn a_duplicate_registration_is_refused() {
        let mut registry = registry();
        registry.register(0x44, b"csrss", 2, b"csrss.exe").unwrap();
        assert_eq!(
            registry.register(0x88, b"CSRSS", 3, b"other.exe"),
            Err(STATUS_OBJECT_NAME_COLLISION)
        );
        assert_eq!(
            registry.query(b"csrss"),
            Some((0x44, Registration::new(b"csrss", 2, b"csrss.exe").unwrap()))
        );
    }

    /// A query of an unknown name finds nothing.
    #[test]
    fn a_query_of_an_unknown_name_finds_nothing() {
        let mut registry = registry();
        assert_eq!(registry.query(b"csrss"), None);
        registry.register(0x44, b"csrss", 2, b"csrss.exe").unwrap();
        assert_eq!(registry.query(b"winlogon"), None);
        assert_eq!(query(b"nosuchsubsystem"), None);
    }

    /// A name or image out of bounds is refused: empty as invalid, past its room as too long.
    #[test]
    fn a_name_or_image_out_of_bounds_is_refused() {
        let mut registry = registry();
        assert_eq!(
            registry.register(1, b"", 2, b"csrss.exe"),
            Err(STATUS_OBJECT_NAME_INVALID)
        );
        assert_eq!(
            registry.register(1, b"csrss", 2, b""),
            Err(STATUS_OBJECT_NAME_INVALID)
        );
        assert_eq!(
            registry.register(1, &[b'a'; SUBSYSTEM_NAME_ROOM + 1], 2, b"csrss.exe"),
            Err(STATUS_NAME_TOO_LONG)
        );
        assert_eq!(
            registry.register(1, b"csrss", 2, &[b'a'; IMAGE_ROOM + 1]),
            Err(STATUS_NAME_TOO_LONG)
        );
        // The bounds themselves pass.
        registry
            .register(1, &[b'a'; SUBSYSTEM_NAME_ROOM], 2, &[b'a'; IMAGE_ROOM])
            .unwrap();
    }

    /// A subsystem name takes the session manager's full entry name, 32 bytes, longer than a
    /// process name; one byte more is STATUS_NAME_TOO_LONG.
    #[test]
    fn a_subsystem_name_takes_32_bytes() {
        let mut registry = registry();
        registry.register(1, &[b'a'; 32], 2, b"csrss.exe").unwrap();
        assert_eq!(
            registry.register(2, &[b'b'; 33], 2, b"csrss.exe"),
            Err(STATUS_NAME_TOO_LONG)
        );
    }

    /// A full registry takes no more: the next registration is STATUS_INSUFFICIENT_RESOURCES.
    #[test]
    fn a_full_registry_takes_no_more() {
        let mut registry = registry();
        for index in 0..MAX_SUBSYSTEMS {
            let name = [b'a' + index as u8; 4];
            registry
                .register(index as u32, &name, 2, b"csrss.exe")
                .unwrap();
        }
        assert_eq!(
            registry.register(0xFF, b"zzzz", 2, b"csrss.exe"),
            Err(STATUS_INSUFFICIENT_RESOURCES)
        );
    }

    /// The registration rides in the registered process's own record for its lifetime: the
    /// session manager registers the process it started, which then carries the registration; a
    /// fresh process carries none.
    #[test]
    fn the_process_record_carries_its_registration() {
        let _lock = SERIAL_LOCK.lock().unwrap();
        let smss = fresh_process_with_serial(7);
        super::super::smss::set_recorded_serial_for_test(smss.serial() + 1);
        let process = fresh_process_with_serial(8);
        assert_eq!(
            process.subsystem(),
            None,
            "a fresh process registered nothing"
        );
        let registration = register(&smss, &process, b"testsrv", 2, b"testsrv.exe").unwrap();
        assert_eq!(process.subsystem(), Some(registration));
        assert_eq!(query(b"testsrv"), Some((process.id(), registration)));
        // The caller's own record is not marked: it started the subsystem, it is not one.
        assert_eq!(smss.subsystem(), None);
        // Another process's registration does not leak into this one's record.
        let other = fresh_process();
        assert_eq!(other.subsystem(), None);
    }

    /// Only the boot's session manager may register: any other caller is refused with
    /// STATUS_ACCESS_DENIED, and nothing is recorded — neither in the registry nor in the
    /// target's record.
    #[test]
    fn a_caller_that_is_not_the_session_manager_is_refused() {
        let _lock = SERIAL_LOCK.lock().unwrap();
        let smss = fresh_process_with_serial(7);
        super::super::smss::set_recorded_serial_for_test(smss.serial() + 1);
        let caller = fresh_process_with_serial(9);
        let target = fresh_process_with_serial(10);
        assert_eq!(
            register(&caller, &target, b"csrss", 2, b"csrss.exe"),
            Err(STATUS_ACCESS_DENIED)
        );
        assert_eq!(target.subsystem(), None);
        assert_eq!(query(b"csrss"), None);
        // Nothing recorded either (no session manager started at all): same refusal.
        super::super::smss::set_recorded_serial_for_test(0);
        assert_eq!(
            register(&smss, &target, b"csrss", 2, b"csrss.exe"),
            Err(STATUS_ACCESS_DENIED)
        );
        assert_eq!(query(b"csrss"), None);
    }

    /// The session manager's own call registers the process it names: the registration lands in the
    /// registry under the target's id and in the target's record.
    #[test]
    fn the_session_manager_registers_the_process_it_names() {
        let _lock = SERIAL_LOCK.lock().unwrap();
        let smss = fresh_process_with_serial(7);
        super::super::smss::set_recorded_serial_for_test(smss.serial() + 1);
        let target = fresh_process_with_serial(11);
        let registration = register(&smss, &target, b"Windows", 2, b"csrss.exe").unwrap();
        assert_eq!(registration.name(), "Windows");
        assert_eq!(target.subsystem(), Some(registration));
        assert_eq!(query(b"windows"), Some((target.id(), registration)));
        assert_eq!(smss.subsystem(), None, "the caller is not marked");
    }

    /// A target that has ended takes no registration: STATUS_INVALID_PARAMETER, the target's
    /// record is unchanged, and the registry entry is rolled back — a reaped process is never
    /// left registered (the 0xC000021A stop would never fire for one). The check and the set hold
    /// the target's state lock together, so the end cannot slip between them.
    #[test]
    fn a_target_that_has_ended_is_refused_and_rolled_back() {
        let _lock = SERIAL_LOCK.lock().unwrap();
        let smss = fresh_process_with_serial(7);
        super::super::smss::set_recorded_serial_for_test(smss.serial() + 1);
        let target = fresh_process_with_serial(12);
        let first = register(&smss, &target, b"Raced", 2, b"csrss.exe").unwrap();
        assert_eq!(target.subsystem(), Some(first));
        // The target ends (its reap is due): a second registration of another name is refused.
        target.set_end(ProcessEnd::Exited(0x2A));
        assert_eq!(
            register(&smss, &target, b"Posix", 2, b"psxss.exe"),
            Err(STATUS_INVALID_PARAMETER)
        );
        assert_eq!(target.subsystem(), Some(first), "the record is unchanged");
        assert_eq!(query(b"Posix"), None, "the registry entry is rolled back");
        assert_eq!(query(b"Raced"), Some((target.id(), first)));
    }

    /// The caller check comes before the target's liveness: a non-smss caller naming an ended (or
    /// unknown) target gets STATUS_ACCESS_DENIED, not STATUS_INVALID_PARAMETER — the refusal does
    /// not depend on any id being live.
    #[test]
    fn a_non_session_manager_caller_is_refused_before_the_target_is_looked_at() {
        let _lock = SERIAL_LOCK.lock().unwrap();
        let smss = fresh_process_with_serial(7);
        super::super::smss::set_recorded_serial_for_test(smss.serial() + 1);
        let caller = fresh_process_with_serial(13);
        let target = fresh_process_with_serial(14);
        target.set_end(ProcessEnd::Exited(0));
        assert_eq!(
            register(&caller, &target, b"csrss", 2, b"csrss.exe"),
            Err(STATUS_ACCESS_DENIED)
        );
        assert_eq!(target.subsystem(), None);
        assert_eq!(query(b"csrss"), None);
    }

    /// A target already registered cannot register again: the second registration is refused
    /// with STATUS_OBJECT_NAME_COLLISION before the registry is touched, the first registration
    /// stands in the registry and in the target's record, and a different process registering a
    /// different name is still fine.
    #[test]
    fn a_second_registration_by_a_registered_process_is_refused() {
        let _lock = SERIAL_LOCK.lock().unwrap();
        let smss = fresh_process_with_serial(7);
        super::super::smss::set_recorded_serial_for_test(smss.serial() + 1);
        let target = fresh_process_with_serial(20);
        let first = register(&smss, &target, b"dupesrv", 2, b"dupesrv.exe").unwrap();
        assert_eq!(target.subsystem(), Some(first));
        // The same target under another name: refused, before the registry is touched.
        assert_eq!(
            register(&smss, &target, b"othersrv", 3, b"other.exe"),
            Err(STATUS_OBJECT_NAME_COLLISION)
        );
        assert_eq!(target.subsystem(), Some(first));
        assert_eq!(query(b"dupesrv"), Some((target.id(), first)));
        assert_eq!(query(b"othersrv"), None);
        // A different process registering a different name still works.
        let other = fresh_process_with_serial(21);
        let second = register(&smss, &other, b"othersrv", 3, b"other.exe").unwrap();
        assert_eq!(other.subsystem(), Some(second));
        assert_eq!(query(b"othersrv"), Some((other.id(), second)));
        // And the first registration is unchanged.
        assert_eq!(target.subsystem(), Some(first));
        assert_eq!(query(b"dupesrv"), Some((target.id(), first)));
    }

    /// A registered subsystem's end stops with its exit status as the stop's first parameter: an
    /// exit code as it is, a fault's exception code.
    #[test]
    fn an_end_of_a_registered_subsystem_stops_with_its_status() {
        assert_eq!(ended_stop(ProcessEnd::Exited(0x2A)), 0x2A);
        assert_eq!(ended_stop(ProcessEnd::Exited(0)), 0);
        let fault = Fault {
            vector: 14,
            status: STATUS_ACCESS_VIOLATION.0,
            in_user_copy: false,
        };
        assert_eq!(ended_stop(ProcessEnd::Faulted(fault)), 0xC000_0005);
    }

    /// The reap of an unregistered process finds no subsystem: nothing to stop for.
    #[test]
    fn the_reap_of_an_unregistered_process_finds_no_subsystem() {
        let process = fresh_process();
        assert_eq!(process.subsystem(), None);
    }

    /// The stop for a required subsystem that failed: the failure's status as the stop's first
    /// parameter, the rest zero — the same shape as an end's stop.
    #[test]
    fn a_failed_subsystem_stops_with_its_status_first() {
        assert_eq!(failed_stop(0xC000_0034), [0xC000_0034, 0, 0, 0]);
        assert_eq!(failed_stop(0xC000_003A), [0xC000_003A, 0, 0, 0]);
        assert_eq!(failed_stop(0x2A), [0x2A, 0, 0, 0]);
        assert_eq!(failed_stop(0), [0, 0, 0, 0]);
    }

    /// Only the boot's session manager may stop the machine for a failed subsystem: any other
    /// caller is refused with STATUS_ACCESS_DENIED, and with no session manager started the
    /// refusal is the same. The session manager's own call passes the check (on the host the stop
    /// itself is stood in for; on the target it never returns).
    #[test]
    fn only_the_session_manager_may_stop_for_a_failed_subsystem() {
        let _lock = SERIAL_LOCK.lock().unwrap();
        let smss = fresh_process_with_serial(7);
        super::super::smss::set_recorded_serial_for_test(smss.serial() + 1);
        let caller = fresh_process_with_serial(30);
        assert_eq!(
            stop(&caller, b"Windows", 0xC000_0034),
            Err(STATUS_ACCESS_DENIED)
        );
        assert_eq!(stop(&smss, b"Windows", 0xC000_0034), Ok(()));
        // A name past the registry's room does not keep the session manager from stopping.
        let long = [b'a'; SUBSYSTEM_NAME_ROOM + 1];
        assert_eq!(stop(&smss, &long, 0xC000_0034), Ok(()));
        // Nothing recorded (no session manager started at all): same refusal.
        super::super::smss::set_recorded_serial_for_test(0);
        assert_eq!(
            stop(&smss, b"Windows", 0xC000_0034),
            Err(STATUS_ACCESS_DENIED)
        );
    }
}
