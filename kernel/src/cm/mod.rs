//! The configuration manager: the registry, kept in kernel memory for the kernel's life (nothing is
//! saved to disk yet), which the key services (`nt::key`) open, read and change.
//!
//! The registry is a tree of keys, each holding named values of a type and some bytes. Names are
//! case-insensitive and case-preserving: lookups fold both sides to upper case
//! (`rtl::text::upcase`); a key or value keeps the spelling it was made with. A key's subkeys list
//! in their folded names' order, as Windows 2000's hives index them; its values in the order they
//! were first set.
//!
//! Keys and values are records in slot pools ([`Slots`](crate::slots::Slots)) that grow a chunk at
//! a time. A key is named by its record and the record's generation ([`Key`]): a deleted key's
//! record moves on a generation, so a key object still naming it ([`KeyBody`]) finds it gone
//! (STATUS_KEY_DELETED) rather than whatever reuses the record. The u16 record index bounds them
//! (65,535 of each), but the storage quota runs out long before, since every key and value has a
//! name.
//!
//! Names, classes and value data live in the registry's storage, taken from the nonpaged pool
//! ([`crate::mem::pool`]) as it grows, as Windows 2000 keeps its hives in pool memory:
//! [`CHUNK`](storage::CHUNK)-byte chunks, each a [`KernelHeap`](crate::mem::heap::KernelHeap), for
//! names, classes and data up to [`SMALL_DATA`](storage::SMALL_DATA) bytes, and pages of its own
//! for larger data (a hive cell of its own on Windows 2000 too). Each block is owned by the record
//! naming it and read through it, so no slice outlives its borrow and no stale name reads a freed
//! block. Three bounds keep one caller from taking the registry from every other:
//!
//! - a value's data is at most [`MAX_VALUE_DATA`] bytes, 1 MiB, the documented limit of Windows
//!   2000's hive format ("1 MB (standard format)"); more is STATUS_INSUFFICIENT_RESOURCES, Windows
//!   2000's answer to a hive cell it cannot allocate;
//! - the storage holds at most [`QUOTA_PAGES`](storage::QUOTA_PAGES) pages, 4 MiB, as Windows
//!   2000's registry quota (RegistrySizeLimit) bounds its hives; past it is
//!   STATUS_INSUFFICIENT_RESOURCES;
//! - large data never takes the quota's last [`RESERVE_PAGES`](storage::RESERVE_PAGES), kept for
//!   the chunks: a registry full of large values still takes a key, a name, a small value. Windows
//!   2000 has no such reserve; it shows only in a registry some 4 MiB full.
//!
//! The registry's steps run at the high level, where the pool (high-level state of its own) is out
//! of reach, so memory comes and goes between steps. A store that finds no room in the chunks, or
//! no record left in its pool, says so ([`Registry::need`]); its caller ([`storing`]) makes it from
//! the pool ([`Need::make`](registry::Need::make)), hands it in ([`Registry::supply`]) and runs the
//! step again. A large value's data comes on the pages the service copied it into from its caller,
//! which become the value's; pages a value lets go wait ([`Registry::take_released`]) to go back
//! after the step ([`settle`](kernel::settle)). Chunks are kept for the kernel's life. What a
//! service copies in from its caller or out to it (a name, a class, an answer) is staged on pages
//! of its own, outside the storage, so no copy of caller memory runs inside the registry, no answer
//! can starve a store, and a full storage still answers.
//!
//! At boot the registry holds Windows 2000's boot-time keys, reduced to what F2K needs: the root
//! `\Registry`; its `MACHINE` and `USER` roots (Windows 2000's spelling); the current user's hive
//! `\Registry\User\jeb` (Windows names it after the user's SID); the computer's name,
//! `\Registry\Machine\SYSTEM\CurrentControlSet\Control\ComputerName\ComputerName`'s `ComputerName`,
//! REG_SZ "QEMU"; the scheduler's priority separation,
//! `\Registry\Machine\SYSTEM\CurrentControlSet\Control\PriorityControl`'s
//! `Win32PrioritySeparation`, REG_DWORD 2 (Windows 2000 Professional's default; see
//! `crate::process::foreground`); and the user's wait at a session's end,
//! `\Registry\User\jeb\Control Panel\Desktop`'s `WaitToKillAppTimeout`, REG_SZ "20000" (Windows
//! 2000's default, digits as Windows keeps it; see `crate::session` and its kernel option
//! `session-wait`, with which a test boot seeds another wait). At every boot the kernel adds the
//! system values Windows 2000's CmpSetSystemValues writes under `Control`, `SystemStartOptions`
//! and `SystemBootDevice` (see `crate::process::smss`). The Session Manager's key,
//! `\Registry\Machine\SYSTEM\CurrentControlSet\Control\Session Manager`, holds smss's
//! configuration with Windows 2000's defaults (`session`); NtInitializeRegistry's once rules are
//! `initialize`'s. The Winlogon key,
//! `\Registry\Machine\SOFTWARE\Microsoft\Windows NT\CurrentVersion\Winlogon`, holds the logon
//! subsystem's configuration, its `GinaDll` value naming the GINA DLL (`winlogon`). A hive's root
//! (`\Registry`, its two roots, `SYSTEM`, the user's hive) cannot be deleted.

mod initialize;
mod kernel;
mod keys;
mod records;
mod registry;
mod seed;
mod session;
mod storage;
#[cfg(test)]
mod testkit;
mod values;
mod winlogon;

// Named by the target's services alone (NtInitializeRegistry).
#[cfg_attr(not(target_arch = "x86"), allow(unused_imports))]
pub use initialize::{initialize_registry, REG_INIT_BOOT_SM};
#[cfg(target_arch = "x86")]
pub use kernel::{
    held_frames,
    init,
    priority_separation,
    storing,
    wait_to_kill_app_timeout,
    with_registry,
};
pub use keys::KeyInfo;
pub use records::{Key, KeyBody};
pub use registry::Registry;
pub use storage::{allocate, Pages};
pub use values::ValueInfo;
// Named by the target's services alone (the key services, the shutdown).
#[cfg_attr(not(target_arch = "x86"), allow(unused_imports))]
pub use {
    kernel::flush_hives,
    keys::SEPARATOR,
    storage::{units, MAX_VALUE_DATA},
    values::MAX_VALUE_NAME,
};
