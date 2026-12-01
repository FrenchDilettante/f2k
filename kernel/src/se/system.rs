//! LocalSystem: the token the kernel makes for the System process (Windows 2000's
//! SeMakeSystemToken, at phase 0), which every process the System process starts inherits — smss,
//! and through it csrss and winlogon.
//!
//! Its contents, as SeMakeSystemToken makes them:
//! - the user NT AUTHORITY\SYSTEM (S-1-5-18);
//! - three groups: BUILTIN\Administrators, enabled and the owner-capable one (not mandatory), then
//!   Everyone and NT AUTHORITY\Authenticated Users, mandatory and enabled;
//! - the privileges of [`SYSTEM_PRIVILEGES`], most of them enabled by default — SeTcbPrivilege,
//!   SeCreatePermanentPrivilege, SeDebugPrivilege, SeAuditPrivilege among them — and the ones only
//!   a caller that means to use them enables (SeCreateTokenPrivilege,
//!   SeAssignPrimaryTokenPrivilege, SeBackupPrivilege, SeShutdownPrivilege, …) held disabled;
//! - the default owner BUILTIN\Administrators, the primary group SYSTEM;
//! - the default DACL: GENERIC_ALL to SYSTEM, GENERIC_READ | GENERIC_EXECUTE | READ_CONTROL to
//!   BUILTIN\Administrators;
//! - the source `*SYSTEM*` (its id zero), the system logon session's LUID 0x3E7 (SYSTEM_LUID), type
//!   primary, session 0, no expiry.
//!
//! The System process has no process object in F2K (`crate::ob::SYSTEM_PROCESS_INDEX`), so its
//! own token is never opened; [`system_token`] makes what it holds, and a process it starts gets a
//! primary copy ([`crate::se::TokenBody::subprocess`]), as PspInitializeProcessSecurity copies its
//! parent's.

use rtl::nt::access::{GENERIC_ALL, GENERIC_EXECUTE, GENERIC_READ, READ_CONTROL};
use rtl::nt::LuidAndAttributes;

use super::logon::{
    Logon,
    Sid,
    ADMINISTRATORS,
    AUTHENTICATED_USERS,
    EVERYONE,
    GROUP,
    LOCAL_SYSTEM,
    SE_GROUP_ENABLED,
    SE_GROUP_ENABLED_BY_DEFAULT,
    SE_GROUP_OWNER,
};
use super::TokenBody;
use crate::sec::*;

/// The system logon session's id (SYSTEM_LUID, 999).
pub const SYSTEM_LUID: u32 = 0x3E7;

/// A privilege SeMakeSystemToken enables by default.
const ON: u32 = SE_PRIVILEGE_ENABLED_BY_DEFAULT | SE_PRIVILEGE_ENABLED;

/// How many privileges the SYSTEM token holds.
pub const SYSTEM_HELD: usize = 22;

/// The SYSTEM token's privileges and their state, in SeMakeSystemToken's order. The first twenty
/// are the NT 4.0 list Windows 2000 keeps; SeSystemProfilePrivilege (enabled) and
/// SeUndockPrivilege (disabled), which later SYSTEM tokens are seen to hold, are appended. Their
/// place and state, and whether Windows 2000's token holds them at all, are to be pinned by a
/// capture (sminfo: OpenProcessToken on smss, TokenPrivileges).
pub const SYSTEM_PRIVILEGES: [LuidAndAttributes; SYSTEM_HELD] = [
    privilege(SE_TCB_PRIVILEGE, ON),
    privilege(SE_CREATE_TOKEN_PRIVILEGE, 0),
    privilege(SE_TAKE_OWNERSHIP_PRIVILEGE, 0),
    privilege(SE_CREATE_PAGEFILE_PRIVILEGE, ON),
    privilege(SE_LOCK_MEMORY_PRIVILEGE, ON),
    privilege(SE_ASSIGN_PRIMARY_TOKEN_PRIVILEGE, 0),
    privilege(SE_INCREASE_QUOTA_PRIVILEGE, 0),
    privilege(SE_INC_BASE_PRIORITY_PRIVILEGE, ON),
    privilege(SE_CREATE_PERMANENT_PRIVILEGE, ON),
    privilege(SE_DEBUG_PRIVILEGE, ON),
    privilege(SE_AUDIT_PRIVILEGE, ON),
    privilege(SE_SECURITY_PRIVILEGE, 0),
    privilege(SE_SYSTEM_ENVIRONMENT_PRIVILEGE, 0),
    privilege(SE_CHANGE_NOTIFY_PRIVILEGE, ON),
    privilege(SE_BACKUP_PRIVILEGE, 0),
    privilege(SE_RESTORE_PRIVILEGE, 0),
    privilege(SE_SHUTDOWN_PRIVILEGE, 0),
    privilege(SE_LOAD_DRIVER_PRIVILEGE, 0),
    privilege(SE_PROF_SINGLE_PROCESS_PRIVILEGE, ON),
    privilege(SE_SYSTEMTIME_PRIVILEGE, 0),
    privilege(SE_SYSTEM_PROFILE_PRIVILEGE, ON),
    privilege(SE_UNDOCK_PRIVILEGE, 0),
];

/// BUILTIN\Administrators as the SYSTEM token holds it: enabled, the owner it may name, not
/// mandatory (SeMakeSystemToken's OwnerFlags).
const OWNER_GROUP: u32 = SE_GROUP_ENABLED_BY_DEFAULT | SE_GROUP_ENABLED | SE_GROUP_OWNER;

/// The SYSTEM token's groups, in its order.
const SYSTEM_GROUPS: [(Sid, u32); 3] = [
    (ADMINISTRATORS, OWNER_GROUP),
    (EVERYONE, GROUP),
    (AUTHENTICATED_USERS, GROUP),
];

/// LocalSystem's logon (see the module notes).
pub static SYSTEM: Logon = Logon {
    user: LOCAL_SYSTEM,
    groups: &SYSTEM_GROUPS,
    privileges: &SYSTEM_PRIVILEGES,
    owner: ADMINISTRATORS,
    primary_group: LOCAL_SYSTEM,
    dacl: &[
        (GENERIC_ALL, LOCAL_SYSTEM),
        (
            GENERIC_READ | GENERIC_EXECUTE | READ_CONTROL,
            ADMINISTRATORS,
        ),
    ],
    id: SYSTEM_LUID,
    source: *b"*SYSTEM*",
    source_id: 0,
};

/// The System process's token (SeMakeSystemToken): of no process object (see the module notes).
pub fn system_token() -> TokenBody {
    TokenBody::new(None, &SYSTEM)
}

#[cfg(test)]
mod tests {
    use super::super::{Class, Reply};
    use super::*;

    const BASE: u32 = 0x0040_1000;

    fn word(reply: &[u8], at: usize) -> u32 {
        u32::from_le_bytes(reply[at..at + 4].try_into().unwrap())
    }

    fn answer(token: &TokenBody, class: Class) -> Reply {
        token.information(class, BASE).unwrap()
    }

    /// The user is SYSTEM, S-1-5-18; the owner BUILTIN\Administrators; the primary group SYSTEM.
    #[test]
    fn the_user_is_local_system() {
        let token = system_token();
        assert!(token.is_system());
        let user = answer(&token, Class::User);
        assert_eq!(user.len(), 20);
        assert_eq!(&user[8..], [1, 1, 0, 0, 0, 0, 0, 5, 18, 0, 0, 0]);
        assert!(ADMINISTRATORS.matches(&answer(&token, Class::Owner)[4..]));
        assert!(LOCAL_SYSTEM.matches(&answer(&token, Class::PrimaryGroup)[4..]));
    }

    /// Three groups: Administrators (0xE: enabled, owner, not mandatory), Everyone and
    /// Authenticated Users (0x7); no logon SID.
    #[test]
    fn the_groups_are_administrators_everyone_and_authenticated_users() {
        let groups = answer(&system_token(), Class::Groups);
        assert_eq!(word(&groups, 0), 3);
        let attributes: Vec<u32> = (0..3).map(|i| word(&groups, 8 + 8 * i)).collect();
        assert_eq!(attributes, [0xE, 0x7, 0x7]);
        let mut at = 4 + 8 * 3;
        for sid in [ADMINISTRATORS, EVERYONE, AUTHENTICATED_USERS] {
            assert!(sid.matches(&groups[at..]));
            at += sid.size();
        }
        assert_eq!(groups.len(), at);
    }

    /// The privileges: SeTcbPrivilege first and enabled by default; SeCreatePermanentPrivilege,
    /// SeDebugPrivilege, SeAuditPrivilege enabled; SeCreateTokenPrivilege, SeBackupPrivilege and
    /// SeShutdownPrivilege held disabled; SeRemoteShutdownPrivilege not held; each once.
    #[test]
    fn the_privileges_and_their_state() {
        let token = system_token();
        let privileges = answer(&token, Class::Privileges);
        assert_eq!(word(&privileges, 0), SYSTEM_HELD as u32);
        assert_eq!(privileges.len() as u32, privileges_size(SYSTEM_HELD));
        assert_eq!((word(&privileges, 4), word(&privileges, 12)), (7, 3));
        let state = |low: u32| {
            SYSTEM_PRIVILEGES
                .iter()
                .find(|p| p.luid.low_part == low)
                .map(|p| p.attributes)
        };
        for low in [
            SE_TCB_PRIVILEGE,
            SE_CREATE_PERMANENT_PRIVILEGE,
            SE_DEBUG_PRIVILEGE,
            SE_AUDIT_PRIVILEGE,
            SE_CREATE_PAGEFILE_PRIVILEGE,
            SE_CHANGE_NOTIFY_PRIVILEGE,
        ] {
            assert_eq!(state(low), Some(ON), "{low}");
            assert!(token.enabled(low), "{low}");
        }
        for low in [
            SE_CREATE_TOKEN_PRIVILEGE,
            SE_ASSIGN_PRIMARY_TOKEN_PRIVILEGE,
            SE_BACKUP_PRIVILEGE,
            SE_SHUTDOWN_PRIVILEGE,
            SE_LOAD_DRIVER_PRIVILEGE,
        ] {
            assert_eq!(state(low), Some(0), "{low}");
        }
        assert_eq!(state(SE_REMOTE_SHUTDOWN_PRIVILEGE), None);
        let mut lows: Vec<u32> = SYSTEM_PRIVILEGES.iter().map(|p| p.luid.low_part).collect();
        lows.sort();
        lows.dedup();
        assert_eq!(lows.len(), SYSTEM_HELD);
    }

    /// The default DACL: GENERIC_ALL to SYSTEM, then read, execute and READ_CONTROL to
    /// Administrators.
    #[test]
    fn the_default_dacl() {
        let dacl = answer(&system_token(), Class::DefaultDacl);
        assert_eq!(&dacl[4..12], [2, 0, 52, 0, 2, 0, 0, 0]);
        assert_eq!(word(&dacl, 16), GENERIC_ALL);
        assert!(LOCAL_SYSTEM.matches(&dacl[20..]));
        assert_eq!(word(&dacl, 36), 0xA002_0000);
        assert!(ADMINISTRATORS.matches(&dacl[40..]));
    }

    /// The source `*SYSTEM*` of id 0; the statistics: the system logon's LUID, a primary token, its
    /// counts the three groups' and the privileges'.
    #[test]
    fn the_source_and_the_statistics() {
        let token = system_token();
        let source = answer(&token, Class::Source);
        assert_eq!(&source[..], b"*SYSTEM*\0\0\0\0\0\0\0\0");
        let statistics = answer(&token, Class::Statistics);
        assert_eq!((word(&statistics, 8), word(&statistics, 12)), (0x3E7, 0));
        assert_eq!((word(&statistics, 24), word(&statistics, 28)), (1, 0));
        assert_eq!(
            (word(&statistics, 40), word(&statistics, 44)),
            (3, SYSTEM_HELD as u32)
        );
        assert_eq!(answer(&token, Class::SessionId).as_slice(), [0; 4]);
    }

    /// A process the System process starts gets a primary copy: its own TokenId, the same logon,
    /// the privileges' state as the parent's stands; an administrator's token is not SYSTEM's.
    #[test]
    fn a_subprocess_inherits_it() {
        let owner = crate::ob::ObjectId {
            kind: crate::ob::ObjectType::Process,
            index: 3,
            generation: 0,
        };
        let mut parent = system_token();
        let mut requests = Requests::new();
        requests.add(privilege(SE_SHUTDOWN_PRIVILEGE, SE_PRIVILEGE_ENABLED));
        parent.adjust(&Change::Set(requests), None).unwrap();
        let child = parent.subprocess(owner);
        assert_eq!(child.owner, Some(owner));
        assert!(child.is_system() && child.enabled(SE_SHUTDOWN_PRIVILEGE));
        let (mine, its) = (
            answer(&parent, Class::Statistics),
            answer(&child, Class::Statistics),
        );
        assert_ne!(word(&mine, 0), word(&its, 0));
        assert_eq!(word(&its, 8), SYSTEM_LUID);
        assert!(!TokenBody::of(owner).is_system());
    }
}
