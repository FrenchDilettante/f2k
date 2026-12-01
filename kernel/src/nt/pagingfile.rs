//! NtCreatePagingFile(PageFileName, MinimumSize, MaximumSize, Priority): a paging file on the boot
//! volume, which smss creates at each boot from its `Memory Management\PagingFiles` value, as
//! Windows 2000's does. The memory manager's work is `mem::pagingfile`
//! ([`crate::mem::pagingfile`]'s `create`); this is the service's edge, in Windows 2000's order:
//!
//! 1. the caller's token must hold SeCreatePagefilePrivilege enabled (STATUS_PRIVILEGE_NOT_HELD);
//! 2. the two LARGE_INTEGER sizes read and checked (`check_sizes`: STATUS_INVALID_PARAMETER_2 for
//!    the minimum, STATUS_INVALID_PARAMETER_3 for the maximum);
//! 3. the name, an NT path (`\??\C:\pagefile.sys`), read (an empty one STATUS_OBJECT_NAME_INVALID)
//!    and resolved through the object namespace to the device it is on: a file below the boot
//!    volume's root (any other device, the volume itself or a directory's name:
//!    STATUS_OBJECT_NAME_INVALID);
//! 4. the file made or taken over, sized, and the commit limit raised: the memory manager's
//!    statuses (STATUS_DISK_FULL, STATUS_TOO_MANY_PAGING_FILES, STATUS_SHARING_VIOLATION for the
//!    paging file already in use).
//!
//! Priority is taken and unused, as on Windows 2000.

#[cfg(target_arch = "x86")]
pub use services::*;

#[cfg(target_arch = "x86")]
mod services {
    use super::super::attributes::Name;
    use super::super::call::{NtCall, NtResult, UserAddr, UserPtr};
    use super::super::file::name::{absolute, Absolute};
    use crate::mem::pagingfile;
    use crate::se::SE_CREATE_PAGEFILE_PRIVILEGE;
    use crate::status::*;

    /// The PageFileName UNICODE_STRING at `at`, its units into `name`: STATUS_OBJECT_NAME_INVALID
    /// for an empty or odd-length one, STATUS_NAME_TOO_LONG past the name's room.
    fn read_name(at: UserAddr, name: &mut Name) -> Result<(), NtStatus> {
        let string = at.cast::<rtl::nt::UnicodeString<u32>>().read()?;
        if string.length == 0 || string.length % 2 != 0 {
            return Err(STATUS_OBJECT_NAME_INVALID);
        }
        let units = name
            .try_extend_default(usize::from(string.length) / 2)
            .map_err(|_| STATUS_NAME_TOO_LONG)?;
        UserAddr(string.buffer).read_units(units)?;
        Ok(())
    }

    /// NtCreatePagingFile: see the module notes.
    pub fn create_paging_file(
        call: &mut NtCall,
        name: UserAddr,
        minimum: UserPtr<u64>,
        maximum: UserPtr<u64>,
        _priority: u32,
    ) -> NtResult {
        call.check_privilege(SE_CREATE_PAGEFILE_PRIVILEGE)?;
        let (minimum, maximum) = (minimum.read()? as i64, maximum.read()? as i64);
        let (minimum, maximum) = pagingfile::check_sizes(minimum, maximum)?;
        let mut units = Name::new();
        read_name(name, &mut units)?;
        let path = match absolute(None, &mut units)? {
            Absolute::Disk(path) if !path.volume && !path.trailing && !path.path().is_empty() => {
                path
            }
            _ => return Err(STATUS_OBJECT_NAME_INVALID),
        };
        pagingfile::create(path.path(), minimum, maximum)?;
        Ok(STATUS_SUCCESS)
    }
}

/// The host builds' service: the table names it; the paging file is the target's.
#[cfg(not(target_arch = "x86"))]
mod host {
    use super::super::call::{NtCall, NtResult, UserAddr, UserPtr};

    unserved! {
        create_paging_file(UserAddr, UserPtr<u64>, UserPtr<u64>, u32);
    }
}

#[cfg(not(target_arch = "x86"))]
pub use host::*;
