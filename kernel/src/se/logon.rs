//! The logons a token is made from: a [`Logon`] is what a token says of its holder before anything
//! changes it — its user, its groups, its privileges and their state, its defaults (owner, primary
//! group, DACL), its logon session's id (AuthenticationId) and its source.
//!
//! F2K has two, as a Windows 2000 machine at its console has:
//! - [`ADMINISTRATOR`]: the one interactive logon there is, an administrator's, as Windows 2000
//!   makes it (the account the corpus is captured on). The boot's programs run as it.
//! - `super::system::SYSTEM`: LocalSystem, the token the kernel makes for the System process
//!   (SeMakeSystemToken), which smss and the processes it starts inherit.
//!
//! The SIDs both name are here too, with the groups' attributes.

use rtl::nt::access::GENERIC_ALL;
use rtl::nt::LuidAndAttributes;

#[cfg(test)]
use super::Reply;
use super::{AclBytes, Put, SidBytes};
use crate::sec::DEFAULT_PRIVILEGES;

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

#[cfg(test)]
mod tests {
    use super::*;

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
}
