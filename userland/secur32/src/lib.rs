//! secur32's user-mode code: the Security Support Provider Interface's client side (the SSPI
//! calls and the LSA logon calls a client makes). Nothing is implemented yet: every export is
//! catalogued in exports.toml, its name and ordinal; implementing one moves its record to a
//! group's section with its prototype and its body, an `extern "system"` function named
//! `f2k_export_<Name>` (see kernel32's exports.toml for the format and winmm's crate for the
//! shape a scaffolded DLL takes once its first export lands).

#![cfg_attr(not(test), no_std)]
