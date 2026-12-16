//! smss's work before the subsystems, from its configuration: the Session Manager key,
//! `\Registry\Machine\System\CurrentControlSet\Control\Session Manager` (smss.md §2.2, §4.4). Each
//! step's parsing is plain code, host-tested; its acting on the system (the native runtime's calls)
//! builds for the target alone.
//!
//! - [`config`]: the key and its subkeys opened, a value read as text, a REG_MULTI_SZ's strings.
//! - [`dosdev`]: the object directories of `ObjectDirectories` and the `\??` links of `DOS
//!   Devices`.
//! - [`execute`]: `BootExecute`'s programs run, each to its end.
//! - [`rename`]: `PendingFileRenameOperations`' renames and deletes, then the value deleted.
//! - [`knowndll`]: `\KnownDlls`, its `KnownDllPath` link and the sections of the `KnownDLLs` key's
//!   DLLs and of the modules they import.
//! - [`paging`]: `Memory Management\PagingFiles`' paging files created.
//! - [`environ`]: the processors' variables written into `Environment` at each boot, then the
//!   system environment set from `Environment` in smss's own.
//! - [`subsys`]: the `SubSystems` key's entries as the one-pass read keeps them, an entry's image
//!   and parameters split apart, the Initial Command's request to the session, and (on the target)
//!   the `Required` list's subsystems started and registered, the Initial Command sent through the
//!   started session, and the wait on the subsystems.
//!
//! smss's lines go to the debugger (DbgPrint), as Windows 2000's smss reports through KdPrint: on
//! F2K they reach COM1 under the kernel's `debugport` feature, inside QEMU alone.

#![cfg_attr(not(test), no_std)]

pub mod config;
pub mod dosdev;
pub mod environ;
pub mod execute;
pub mod knowndll;
pub mod paging;
pub mod rename;
pub mod subsys;
