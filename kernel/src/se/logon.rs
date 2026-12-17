//! The logons a token is made from: a [`Logon`] is what a token says of its holder before anything
//! changes it — its user, its groups, its privileges and their state, its defaults (owner, primary
//! group, DACL), its logon session's id (AuthenticationId) and its source.
//!
//! F2K has two, as a Windows 2000 machine at its console has:
//! - [`ADMINISTRATOR`]: the one interactive logon there is, an administrator's, as Windows 2000
//!   makes it (the account the corpus is captured on). The boot's programs run as it. The logon
//!   flow's token is made from it: the logon process applies it to the session's process, and the
//!   logon is recorded ([`record`], [`recorded`]).
//! - `super::system::SYSTEM`: LocalSystem, the token the kernel makes for the System process
//!   (SeMakeSystemToken), which smss and the processes it starts inherit.
//!
//! The SIDs both name are here too, with the groups' attributes.

use rtl::nt::access::GENERIC_ALL;
use rtl::nt::LuidAndAttributes;

#[cfg(test)]
use super::Reply;
use super::{AclBytes, Put, SidBytes, TokenBody};
use crate::level::{At, Passive};
use crate::ob::ObjectId;
use crate::sec::DEFAULT_PRIVILEGES;
use crate::status::{NtStatus, STATUS_PRIVILEGE_NOT_HELD};
use crate::sync::ShortLock;

/// The one interactive logon's id (its AuthenticationId: an interactive logon's, not the system's
/// 999), which its logon SID carries too.
pub const LOGON_ID: u32 = 0x0000_C1A5;

/// A SID (winnt.h's): revision 1, its identifier authority (the low byte of the six: no authority
/// F2K names is larger), its sub-authorities.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Sid {
    pub authority: u8,
    pub sub: &'static [u32],
}

impl Sid {
    /// Its bytes' count: the header, then a dword per sub-authority.
    pub const fn size(&self) -> usize {
        8 + 4 * self.sub.len()
    }

    /// Its bytes, onto `out`.
    pub(super) fn put(&self, out: &mut impl Put) {
        out.bytes(&[1, self.sub.len() as u8, 0, 0, 0, 0, 0, self.authority]);
        for &sub in self.sub {
            out.word(sub);
        }
    }

    /// Whether `bytes` begin with this SID's bytes.
    #[cfg(test)]
    pub fn matches(&self, bytes: &[u8]) -> bool {
        let mut mine = Reply::new();
        self.put(&mut mine);
        bytes.get(..self.size()) == Some(mine.as_slice())
    }
}

/// A SID's bytes, in a fresh buffer.
pub(crate) fn sid_bytes(sid: &Sid) -> SidBytes {
    let mut out = SidBytes::new();
    sid.put(&mut out);
    out
}

/// The machine's account domain (S-1-5-21-a-b-c), F2K's own numbers.
const DOMAIN: [u32; 4] = [21, 0x3B8F_43D1, 0x6A21_9C0E, 0x2E57_B6A9];

/// The well-known SIDs a token names.
pub const EVERYONE: Sid = Sid {
    authority: 1,
    sub: &[0],
};
pub const LOCAL: Sid = Sid {
    authority: 2,
    sub: &[0],
};
pub const INTERACTIVE: Sid = Sid {
    authority: 5,
    sub: &[4],
};
pub const AUTHENTICATED_USERS: Sid = Sid {
    authority: 5,
    sub: &[11],
};
pub const LOCAL_SYSTEM: Sid = Sid {
    authority: 5,
    sub: &[18],
};
pub const ADMINISTRATORS: Sid = Sid {
    authority: 5,
    sub: &[32, 544],
};
pub const USERS: Sid = Sid {
    authority: 5,
    sub: &[32, 545],
};
/// The logon's own SID, S-1-5-5-0-<its id>.
pub const LOGON: Sid = Sid {
    authority: 5,
    sub: &[5, 0, LOGON_ID],
};
/// The user: the account domain's first user (RID 1000), an administrator.
pub const USER: Sid = Sid {
    authority: 5,
    sub: &[DOMAIN[0], DOMAIN[1], DOMAIN[2], DOMAIN[3], 1000],
};
/// Its primary group: the account domain's "None" (RID 513), every local account's.
pub const PRIMARY_GROUP: Sid = Sid {
    authority: 5,
    sub: &[DOMAIN[0], DOMAIN[1], DOMAIN[2], DOMAIN[3], 513],
};

/// The groups' attributes (winnt.h's SE_GROUP_*).
pub const SE_GROUP_MANDATORY: u32 = 0x1;
pub const SE_GROUP_ENABLED_BY_DEFAULT: u32 = 0x2;
pub const SE_GROUP_ENABLED: u32 = 0x4;
pub const SE_GROUP_OWNER: u32 = 0x8;
pub const SE_GROUP_LOGON_ID: u32 = 0xC000_0000;
/// A group as a logon holds it: mandatory, enabled, as it was made.
pub(super) const GROUP: u32 = SE_GROUP_MANDATORY | SE_GROUP_ENABLED_BY_DEFAULT | SE_GROUP_ENABLED;

/// The most groups a logon gives a token (the administrator's eight).
pub const MOST_GROUPS: usize = 8;

/// The groups an interactive administrator's logon holds, with their attributes, in the order
/// Windows 2000 lists them: BUILTIN\Administrators may own what the token makes.
pub const GROUPS: [(Sid, u32); MOST_GROUPS] = [
    (PRIMARY_GROUP, GROUP),
    (EVERYONE, GROUP),
    (ADMINISTRATORS, GROUP | SE_GROUP_OWNER),
    (USERS, GROUP),
    (INTERACTIVE, GROUP),
    (AUTHENTICATED_USERS, GROUP),
    (LOGON, GROUP | SE_GROUP_LOGON_ID),
    (LOCAL, GROUP),
];

/// What a token is made from: its holder's logon (see the module notes).
#[derive(Debug, PartialEq, Eq)]
pub struct Logon {
    /// The user (TokenUser).
    pub user: Sid,
    /// The groups with their attributes, in the token's order (TokenGroups).
    pub groups: &'static [(Sid, u32)],
    /// The privileges and their state when the token is made, in the token's order.
    pub privileges: &'static [LuidAndAttributes],
    /// The default owner and the primary group a new token names.
    pub owner: Sid,
    pub primary_group: Sid,
    /// The default DACL's allow ACEs, each its mask and its SID, in order.
    pub dacl: &'static [(u32, Sid)],
    /// The logon session's id (TOKEN_STATISTICS' AuthenticationId, its low part).
    pub id: u32,
    /// The token source (TOKEN_SOURCE): its name and its id's low part.
    pub source: [u8; 8],
    pub source_id: u32,
}

impl Logon {
    /// The default DACL a token of this logon is made with, as bytes: an ACL of revision 2 holding
    /// [`Logon::dacl`]'s allow ACEs, no flags.
    pub(super) fn dacl_bytes(&self) -> AclBytes {
        let size: usize = 8 + self
            .dacl
            .iter()
            .map(|(_, sid)| 8 + sid.size())
            .sum::<usize>();
        let mut out = AclBytes::new();
        out.bytes(&[2, 0]);
        out.bytes(&(size as u16).to_le_bytes());
        out.bytes(&(self.dacl.len() as u16).to_le_bytes());
        out.bytes(&[0, 0]);
        for (mask, sid) in self.dacl {
            out.bytes(&[0, 0]);
            out.bytes(&((8 + sid.size()) as u16).to_le_bytes());
            out.word(*mask);
            sid.put(&mut out);
        }
        out
    }
}

/// The interactive administrator's logon: the account's user, the eight groups, an
/// administrator's nineteen privileges ([`DEFAULT_PRIVILEGES`]), BUILTIN\Administrators as owner,
/// the account domain's "None" as primary group, a DACL granting BUILTIN\Administrators and SYSTEM
/// GENERIC_ALL, the source "User32  " (the interactive logon's).
pub static ADMINISTRATOR: Logon = Logon {
    user: USER,
    groups: &GROUPS,
    privileges: &DEFAULT_PRIVILEGES,
    owner: ADMINISTRATORS,
    primary_group: PRIMARY_GROUP,
    dacl: &[(GENERIC_ALL, ADMINISTRATORS), (GENERIC_ALL, LOCAL_SYSTEM)],
    id: LOGON_ID,
    source: *b"User32  ",
    source_id: 0x0000_C1A4,
};

/// The session's logon, as recorded when the logon process applies the logon token to a process:
/// the logon session's id, the user the logon names, the process the token was given to (the
/// token's owner) and the token's id.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LogonRecord {
    /// The logon session's id (the token's AuthenticationId's low part).
    pub id: u32,
    /// The user the logon names (the token's TokenUser).
    pub user: Sid,
    /// The process the logon token was given to.
    pub owner: ObjectId,
    /// The logon token's TokenId.
    pub token_id: u32,
}

/// The recorded logon, behind its lock (held for each record or read, never across a wait or a copy
/// of user memory).
static RECORD: ShortLock<Option<LogonRecord>> = ShortLock::new(None);

/// Run `work` on the recorded logon, locked: the bridge for the static, which its callers reach
/// without a passive token of their own (the same entry the subsystem registry's uses).
fn with_record<R>(work: impl FnOnce(&mut Option<LogonRecord>) -> R) -> R {
    assert_eq!(
        crate::pcr::pcr().current(),
        crate::interrupt::irql::PASSIVE,
        "the logon record's lock taken above the passive level"
    );
    // SAFETY: a passive entry (see `At::enter`): the ledger reads the passive level, and the token
    // stays on this thread, dropped with this frame.
    let mut passive = unsafe { At::<Passive>::enter() };
    let mut record = RECORD.lock(&mut passive);
    work(&mut record)
}

/// Whether the token `caller` holds may apply the session's logon token to a process: only
/// LocalSystem's does (the assign-primary-token rule) — STATUS_PRIVILEGE_NOT_HELD otherwise.
pub fn may_apply(caller: &TokenBody) -> Result<(), NtStatus> {
    if caller.is_system() {
        Ok(())
    } else {
        Err(STATUS_PRIVILEGE_NOT_HELD)
    }
}

/// The logon token the logon flow gives a process: a new primary token of the interactive
/// administrator's logon ([`ADMINISTRATOR`]), owned by `owner`.
pub fn logon_token(owner: ObjectId) -> TokenBody {
    TokenBody::new(Some(owner), &ADMINISTRATOR)
}

/// Record the logon the applied token `body` names — its logon session's id, its user, its owner
/// and its TokenId — as the session's logon; the record. A later application replaces it (a new
/// logon).
pub fn record(body: &TokenBody) -> LogonRecord {
    let record = LogonRecord {
        id: body.logon.id,
        user: body.logon.user,
        owner: body.owner.expect("an applied token names its process"),
        token_id: body.id,
    };
    with_record(|slot| *slot = Some(record));
    record
}

/// The recorded logon; none before the logon process applies its token.
pub fn recorded() -> Option<LogonRecord> {
    with_record(|slot| *slot)
}

/// The internal logon-token service the dispatcher raises SYS_LOGON_TOKEN into: its one dword
/// argument — the client id of the process the session's logon token is given to (4 bytes) — and
/// its body.
pub const LOGON_SERVICE: (u32, crate::user::syscall::ServiceFn) = (4, logon_service);

/// The logon-token call's body: refuse a caller whose token is not LocalSystem's first (see
/// [`may_apply`]), then resolve the process of client id `target_id` and give it the logon token
/// ([`logon_token`]), recording the logon ([`record`]). An id naming no live process is
/// STATUS_INVALID_PARAMETER.
#[cfg(target_arch = "x86")]
pub fn logon_call(target_id: u32, caller: &crate::process::Process) -> crate::nt::call::NtResult {
    use crate::status::{STATUS_INSUFFICIENT_RESOURCES, STATUS_INVALID_PARAMETER, STATUS_SUCCESS};
    // The caller check first: a caller that does not hold LocalSystem's token is refused before
    // the target id is resolved, so a non-system caller always gets STATUS_PRIVILEGE_NOT_HELD,
    // whatever it names (no live-id oracle). `may_apply` checks it again, where the host tests
    // reach it.
    let caller_token = crate::ob::reference_process_token(caller.object())
        .and_then(|token| crate::ob::locked(|directory| directory.token(token.id()).copied()));
    let Some(body) = caller_token else {
        return Err(STATUS_INSUFFICIENT_RESOURCES);
    };
    may_apply(&body)?;
    let target = crate::process::pool::by_client_id(target_id)
        .and_then(crate::process::pool::of_object)
        .ok_or(STATUS_INVALID_PARAMETER)?;
    let applied = logon_token(target.object());
    // The target may have ended between its id's resolution and this give. The end check runs
    // immediately before the give: the directory lock and the process's state lock both assert
    // the passive level and raise it while held, so they cannot be nested to make the two one
    // hold; at the passive level on the boot's one processor no other thread runs between the
    // check and the give. And should a target end in that window anyway, nothing is unsafe: the
    // token is reference-counted and the end and deletion paths release it
    // (`release_process_token`), so the worst case is a token given to an ended process — which
    // the re-check below rolls back before the logon is recorded.
    if target.end().is_some() {
        return Err(STATUS_INVALID_PARAMETER);
    }
    crate::ob::locked(|directory| directory.give_process_token(target.object(), applied))
        .ok_or(STATUS_INSUFFICIENT_RESOURCES)?;
    if target.end().is_some() {
        crate::ob::locked(|directory| directory.take_process_token(target.object()));
        return Err(STATUS_INVALID_PARAMETER);
    }
    record(&applied);
    // Read the record back through the record itself, so the on-target line reports what the
    // session's logon actually recorded.
    let recorded = recorded().expect("the logon just recorded");
    crate::klog!(
        Debug,
        "se",
        "logon session {:#010x}: token {:#010x} given to process {} (logon recorded)",
        recorded.id,
        recorded.token_id,
        target.id()
    );
    Ok(STATUS_SUCCESS)
}

/// The service's dispatcher entry: its one dword argument and its body.
#[cfg(target_arch = "x86")]
fn logon_service(frame: &mut crate::user::TrapFrame, args: &[u32], passive: &mut At<Passive>) {
    use crate::nt::call::NtCall;
    let mut call = NtCall::new(frame, passive);
    let result = logon_call(args[0], call.process());
    call.finish(result);
}

/// Host builds compile the dispatch but never raise it.
#[cfg(not(target_arch = "x86"))]
fn logon_service(_frame: &mut crate::user::TrapFrame, _args: &[u32], _passive: &mut At<Passive>) {
    unreachable!("the gate is the target's");
}

/// The host tests' way to clear the recorded logon: the target's `record` records it (as one
/// logon), so a test that reads it starts from none.
#[cfg(test)]
pub fn clear_record_for_test() {
    with_record(|slot| *slot = None);
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use super::*;

    /// The tests that record the logon share it, so they run one at a time.
    static RECORD_LOCK: Mutex<()> = Mutex::new(());

    /// The administrator's groups: BUILTIN\Administrators its owner, the logon SID marked, eight
    /// in all, the most a logon gives.
    #[test]
    fn the_administrators_groups() {
        let admins = GROUPS
            .iter()
            .find(|(sid, _)| *sid == ADMINISTRATORS)
            .unwrap();
        assert_eq!(admins.1, 0xF);
        let logon = GROUPS.iter().find(|(sid, _)| *sid == LOGON).unwrap();
        assert_eq!(logon.1, 0xC000_0007);
        assert_eq!(ADMINISTRATOR.groups.len(), MOST_GROUPS);
    }

    /// The default DACL's bytes: the header's size and count, each ACE's header, mask and SID.
    #[test]
    fn the_dacl_bytes() {
        let dacl = ADMINISTRATOR.dacl_bytes();
        assert_eq!(dacl.len(), 52);
        assert_eq!(&dacl[..8], [2, 0, 52, 0, 2, 0, 0, 0]);
        assert_eq!(&dacl[8..12], [0, 0, 24, 0]);
        assert!(ADMINISTRATORS.matches(&dacl[16..]));
        assert!(LOCAL_SYSTEM.matches(&dacl[40..]));
    }

    fn process(index: u16) -> ObjectId {
        ObjectId {
            kind: crate::ob::ObjectType::Process,
            index,
            generation: 0,
        }
    }

    /// Only LocalSystem's token may apply the logon token: SYSTEM's may, the administrator's
    /// (the token the boot's programs hold) may not.
    #[test]
    fn only_a_system_token_applies_the_logon() {
        assert_eq!(may_apply(&super::super::system::system_token()), Ok(()));
        assert_eq!(
            may_apply(&TokenBody::of(process(1))),
            Err(STATUS_PRIVILEGE_NOT_HELD)
        );
    }

    /// The logon token is a primary token of the administrator's logon, owned by the process it is
    /// given to: the logon session's id, the account user, the eight groups, not LocalSystem's.
    #[test]
    fn the_logon_token_is_the_administrators_owned_by_its_process() {
        let token = logon_token(process(7));
        assert_eq!(token.owner, Some(process(7)));
        assert_eq!(token.logon.id, LOGON_ID);
        assert_eq!(token.logon.user, USER);
        assert_eq!(token.logon.groups.len(), MOST_GROUPS);
        assert!(!token.is_system());
        assert_eq!(
            token
                .information(crate::se::Class::Type, 0)
                .unwrap()
                .as_slice(),
            1u32.to_le_bytes()
        );
    }

    /// The record: none before the application, then the applied token's logon session id, user,
    /// owner and TokenId; a later application replaces it.
    #[test]
    fn the_logon_is_recorded_when_its_token_is_applied() {
        let _held = RECORD_LOCK.lock().unwrap();
        clear_record_for_test();
        assert_eq!(recorded(), None);
        let applied = logon_token(process(9));
        let first = record(&applied);
        assert_eq!(first.id, LOGON_ID);
        assert_eq!(first.user, USER);
        assert_eq!(first.owner, process(9));
        assert_eq!(first.token_id, applied.id);
        assert_eq!(recorded(), Some(first));
        let again = logon_token(process(11));
        let second = record(&again);
        assert_eq!(second.owner, process(11));
        assert_ne!(second.token_id, first.token_id);
        assert_eq!(recorded(), Some(second));
        clear_record_for_test();
    }
}
