//! A typed, safe layer over kernel32's ntdll imports: one function per import, taking references,
//! slices and `Option`s and answering a `Result` with the failed service's status, so the code over
//! them holds no `unsafe`. A success the caller tells apart (a wait's object, a timer's ignored
//! resume, a name that bound an existing object) comes back in the `Ok`. The structures the
//! services fill are `#[repr(C)]` types of their own here, and what kernel32 holds for a while is
//! an owned value released when dropped ([`ParametersBlock`], [`PebLock`], [`LoaderLock`]).
//!
//! Memory the kernel reads or writes for kernel32's caller (ReadProcessMemory's buffer, a timer's
//! due time) is never touched here: a [`Source`] or [`Destination`] is an address and a length the
//! service probes, made from kernel32's own slices or, at an export, from the caller's pointer
//! under the export's contract.

mod atoms;
mod environment;
mod exceptions;
mod files;
mod heaps;
mod loader;
mod locks;
mod memory;
mod messages;
mod objects;
mod paths;
mod pipes;
mod processes;
mod registry;
mod seam;
mod sections;
mod strings;
mod sync;
mod system;
mod threads;

pub use atoms::*;
pub use environment::*;
pub use exceptions::*;
pub use files::*;
pub use heaps::*;
pub use loader::*;
pub use locks::*;
pub use memory::*;
pub use messages::*;
pub use objects::*;
pub use paths::*;
pub use pipes::*;
pub use processes::*;
pub use registry::*;
pub use seam::*;
pub use sections::*;
pub use strings::*;
pub use sync::*;
pub use system::*;
pub use threads::*;
