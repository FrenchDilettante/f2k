//! The named objects' create and open, which every named kind shares (events, mutants,
//! semaphores, timers, sections, directories and symbolic links): an OBJECT_ATTRIBUTES' request
//! read, its path resolved in the namespace (see [`crate::ob::namespace`]), and the handle
//! delivered; and the references a service takes on the object a handle names.

use rtl::nt::{OBJ_OPENLINK, OBJ_PERMANENT};

use super::attributes::{self, Name, OBJ_OPENIF};
use super::call::{calling_process, NtResult, UserAddr, UserPtr};
use super::signal::{self as rules, Bound};
use crate::level::{At, Passive};
use crate::nt::object::is_console_handle;
use crate::ob::{self, Lookup, ObjectId, ObjectType, Parsed};
use crate::status::*;
use crate::sync::ShortGuard;

/// What an OBJECT_ATTRIBUTES asks of a create or an open: the path (empty for an unnamed object;
/// the look-up rewrites it as links send it elsewhere), the directory a RootDirectory handle names
/// (referenced for the call; none for an absolute path), how its last component is looked up
/// (OBJ_CASE_INSENSITIVE, or a directory's or a link's create or open: their types are
/// case-insensitive ones; a link's own, for the SymbolicLink type or OBJ_OPENLINK), the handle's
/// inheritance, OBJ_OPENIF and OBJ_PERMANENT.
pub(super) struct Request<'n> {
    path: &'n mut Name,
    root: Option<ob::ObRef>,
    lookup: Lookup,
    inherit: bool,
    open_if: bool,
    permanent: bool,
}

/// Read the request at `attributes` for an object of `kind`, its name into `name` (no
/// attributes: an unnamed object, a handle not inherited). A RootDirectory handle is read only for
/// a name: one naming no object directory is STATUS_OBJECT_TYPE_MISMATCH (see
/// [`attributes::root_directory`]).
pub(super) fn request<'n>(
    attributes: UserAddr,
    name: &'n mut Name,
    kind: ObjectType,
) -> Result<Request<'n>, NtStatus> {
    let link = kind == ObjectType::SymbolicLink;
    let mut lookup = Lookup {
        case_insensitive: kind == ObjectType::Directory || link,
        open_link: link,
    };
    if attributes.is_null() {
        name.clear();
        return Ok(Request {
            path: name,
            root: None,
            lookup,
            inherit: false,
            open_if: false,
            permanent: false,
        });
    }
    let read = attributes::read(attributes, &mut *name)?;
    let (root, inherit, flags) = (read.root, read.inherit(), read.attributes);
    lookup.case_insensitive |= read.case_insensitive();
    lookup.open_link |= flags & OBJ_OPENLINK != 0;
    let root = match name.is_empty() {
        true => None,
        false => attributes::root_directory(root)?,
    };
    Ok(Request {
        path: name,
        root,
        lookup,
        inherit,
        open_if: flags & OBJ_OPENIF != 0,
        permanent: flags & OBJ_PERMANENT != 0,
    })
}

/// The new handle into the caller's slot, with the call's status; a slot that faults takes the
/// handle back (STATUS_ACCESS_VIOLATION).
pub(super) fn deliver(slot: UserPtr<u32>, handle: u32, status: NtStatus) -> NtResult {
    if slot.write(handle).is_err() {
        calling_process().close_handle(handle);
        return Err(STATUS_ACCESS_VIOLATION);
    }
    Ok(status)
}

/// OBJ_PERMANENT's check (ObInsertObject's): a user-mode caller's token must have
/// SeCreatePermanentPrivilege enabled (SeSinglePrivilegeCheck), else STATUS_PRIVILEGE_NOT_HELD.
fn permanent_allowed() -> Result<(), NtStatus> {
    if ob::security::caller_mode() == crate::sec::CallerMode::Kernel {
        return Ok(());
    }
    let token = ob::reference_process_token(calling_process().object())
        .ok_or(STATUS_INSUFFICIENT_RESOURCES)?;
    let enabled = ob::locked(|directory| {
        directory
            .token(token.id())
            .is_some_and(|body| body.enabled(crate::se::SE_CREATE_PERMANENT_PRIVILEGE))
    });
    drop(token);
    enabled.then_some(()).ok_or(STATUS_PRIVILEGE_NOT_HELD)
}

/// What a create's one hold of the directory found: the object its name binds (referenced), or the
/// object it made (its creator's reference), named already.
enum Made {
    Existing(ObjectId),
    Created(ObjectId),
    /// The object made, whose name could not be bound: it goes again, outside the hold.
    Unnamed(ObjectId),
}

/// What a name binds, as the create and open rules for a `wanted` kind take it: a directory is
/// [`Bound::Directory`] to every other kind's create or open.
fn bound(found: ObjectType, wanted: ObjectType) -> Bound {
    match found {
        ObjectType::Directory if wanted != ObjectType::Directory => Bound::Directory,
        found => Bound::Object(found),
    }
}

/// The create every named kind shares (NtCreateEvent, NtCreateMutant, NtCreateSemaphore,
/// NtCreateTimer, NtCreateSection, NtCreateDirectoryObject): the path resolves in the namespace
/// (see [`ob::Directory::parse`]); a name that binds a live object opens it under OBJ_OPENIF when
/// the kinds agree (STATUS_OBJECT_NAME_EXISTS; the creation's other arguments ignored) and is
/// STATUS_OBJECT_TYPE_MISMATCH when they do not; without OBJ_OPENIF any bound name is
/// STATUS_OBJECT_NAME_COLLISION. Otherwise `make` creates the object, with the directory held, and
/// it is named in the directory its path's last component is in: the walk, the creation and the
/// name's binding are one step, which no other create of the name comes between. OBJ_PERMANENT
/// needs SeCreatePermanentPrivilege and makes the new object permanent. The object is then
/// published: its handle (with `access`) inserted, and its creator's reference dropped.
pub(super) fn create(
    passive: &mut At<Passive>,
    slot: UserPtr<u32>,
    access: u32,
    attributes: UserAddr,
    kind: ObjectType,
    make: impl FnOnce(&mut ShortGuard<'_, ob::Directory>) -> Option<ObjectId>,
) -> NtResult {
    let mut name = Name::new();
    let request = request(attributes, &mut name, kind)?;
    slot.addr().probe(4)?;
    let process = calling_process();
    // A full table refuses before an object is made.
    if process.handles_full() {
        return Err(STATUS_INSUFFICIENT_RESOURCES);
    }
    if request.permanent {
        permanent_allowed()?;
    }
    let root = request.root.as_ref().map(ob::ObRef::id);
    let made = {
        let mut directory = ob::lock(passive);
        let parsed = match request.path.is_empty() {
            true => None,
            false => Some(directory.parse(root, &mut *request.path, request.lookup)?),
        };
        let made = match parsed {
            Some(Parsed::Found(existing)) => {
                rules::create_over(bound(existing.kind, kind), kind, request.open_if)?;
                directory.reference(existing);
                Made::Existing(existing)
            }
            Some(Parsed::Missing { parent, start }) => {
                let id = make(&mut directory).ok_or(STATUS_INSUFFICIENT_RESOURCES)?;
                match directory.bind_in(parent, &request.path[start..], id) {
                    Err(_) => Made::Unnamed(id),
                    Ok(()) => Made::Created(id),
                }
            }
            // A device's parse is a file open's alone (IopParseDevice, without an open packet).
            Some(Parsed::Device { .. }) => return Err(STATUS_OBJECT_TYPE_MISMATCH),
            None => Made::Created(make(&mut directory).ok_or(STATUS_INSUFFICIENT_RESOURCES)?),
        };
        if let (Made::Created(id), true) = (&made, request.permanent) {
            directory.make_permanent(*id);
        }
        made
    };
    // The handle holds the object from here on: the look-up's or the creator's reference goes (a
    // refused handle takes a fresh object back with it).
    let (id, status) = match made {
        Made::Existing(id) => (id, STATUS_OBJECT_NAME_EXISTS),
        Made::Created(id) => (id, STATUS_SUCCESS),
        Made::Unnamed(id) => {
            ob::release(id);
            return Err(STATUS_INSUFFICIENT_RESOURCES);
        }
    };
    let handle =
        ob::publish(process, id, access, request.inherit).ok_or(STATUS_INSUFFICIENT_RESOURCES)?;
    deliver(slot, handle.get(), status)
}

/// The open every named kind shares (NtOpenEvent, NtOpenMutant, NtOpenSemaphore, NtOpenTimer,
/// NtOpenSection, NtOpenDirectoryObject): a new handle to the live object the path names (see
/// [`ob::Directory::parse`]), granted the access asked for (mapped: [`ob::ObjectType::granted`]).
/// STATUS_OBJECT_NAME_INVALID without a name, STATUS_OBJECT_NAME_NOT_FOUND when the last component
/// binds nothing, STATUS_OBJECT_TYPE_MISMATCH when it binds another kind, and
/// STATUS_ACCESS_DENIED for an open asking no access at all: Windows 2000's access check grants an
/// empty request nothing (OpenThread(0)'s capture shows it for a thread's open).
pub(super) fn open(
    slot: UserPtr<u32>,
    access: u32,
    attributes: UserAddr,
    kind: ObjectType,
) -> NtResult {
    if attributes.is_null() {
        return Err(STATUS_INVALID_PARAMETER);
    }
    let mut name = Name::new();
    let request = request(attributes, &mut name, kind)?;
    slot.addr().probe(4)?;
    if request.path.is_empty() {
        return Err(STATUS_OBJECT_NAME_INVALID);
    }
    let root = request.root.as_ref().map(ob::ObRef::id);
    // Referenced as it is found: the object cannot go before its handle holds it.
    let existing = ob::reference_by_path(root, &mut *request.path, request.lookup)?;
    rules::open_of(bound(existing.id().kind, kind), kind, access)?;
    let handle = ob::open(calling_process(), existing.id(), access, request.inherit)
        .ok_or(STATUS_INSUFFICIENT_RESOURCES)?;
    deliver(slot, handle.get(), STATUS_SUCCESS)
}

/// The object of `kind` `handle` names in the calling process, referenced for the caller's scope:
/// STATUS_INVALID_HANDLE for a handle naming nothing (a console handle included),
/// STATUS_OBJECT_TYPE_MISMATCH for one naming another kind.
pub(super) fn object_of(handle: u32, kind: ObjectType) -> Result<ob::ObRef, NtStatus> {
    object_granting(handle, kind, |_| true)
}

/// [`object_of`], the handle granted every right of `needed` (its access mapped as its kind maps
/// it: [`ob::ObjectType::granted`]); STATUS_ACCESS_DENIED for a handle short of them.
pub(super) fn object_needing(
    handle: u32,
    kind: ObjectType,
    needed: u32,
) -> Result<ob::ObRef, NtStatus> {
    object_granting(handle, kind, |access| {
        ob::access::check(kind.granted(access), needed).is_ok()
    })
}

/// [`object_of`], the handle's access checked by `granted` (which the access its entry holds must
/// satisfy) after the kind, as Windows' ObReferenceObjectByHandle checks it:
/// STATUS_ACCESS_DENIED for an access short of the service's.
pub(super) fn object_granting(
    handle: u32,
    kind: ObjectType,
    granted: impl FnOnce(u32) -> bool,
) -> Result<ob::ObRef, NtStatus> {
    if is_console_handle(handle) {
        return Err(STATUS_INVALID_HANDLE);
    }
    let entry = calling_process()
        .lookup_handle(handle)
        .ok_or(STATUS_INVALID_HANDLE)?;
    let id = entry.object_id().ok_or(STATUS_INVALID_HANDLE)?;
    if id.kind != kind {
        return Err(STATUS_OBJECT_TYPE_MISMATCH);
    }
    if !granted(entry.access) {
        return Err(STATUS_ACCESS_DENIED);
    }
    ob::reference(id).ok_or(STATUS_INVALID_HANDLE)
}
