//! secur32's user-mode code: the Security Support Provider Interface's client side (the SSPI
//! calls and the LSA logon calls a client makes). Nothing is implemented yet: all 72 exports are
//! catalogued in exports.toml (name and ordinal), so the DLL builds empty and the generated
//! exports.rs has no bodies to include; the first implemented export moves its record to a
//! group's section with its prototype and its body, an `extern "system"` function named
//! `f2k_export_<Name>`, and this crate then includes the generated exports.rs as winmm's does
//! (the record format is kernel32's exports.toml's).

#![cfg_attr(not(test), no_std)]
