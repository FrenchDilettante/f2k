//! The synchronization services: events, mutants, semaphores and timers, named in the object
//! namespace or not; the waits on any waitable object; the delays and the yield; handle
//! duplication; and user APCs. kernel32's waits, sleeps and object calls are Win32 code over these,
//! as on Windows 2000. The named objects' create and open are shared with the sections
//! (NtCreateSection, NtOpenSection) and the object directories (`super::directory`).
//!
//! The answers are Windows 2000's statuses: a wait returns STATUS_WAIT_0 + n,
//! STATUS_ABANDONED_WAIT_0 + n, STATUS_TIMEOUT, STATUS_USER_APC or STATUS_ALERTED; a create that
//! opens an existing object of its name returns STATUS_OBJECT_NAME_EXISTS. A BOOLEAN argument is
//! its low byte, as the platform reads it. A timeout is a LARGE_INTEGER: negative a relative
//! interval in 100 ns units, positive an absolute system time, none (a null pointer) forever.

use rtl::nt::OBJ_PERMANENT;
use rtl::pod::Pod;

use super::attributes::{self, Name, OBJ_OPENIF};
use super::call::{calling_process, Handle, NtCall, NtResult, UserAddr, UserPtr};
use super::signal::{self as rules, Bound, Signal};
use crate::level::{At, Dispatch, Passive};
use crate::nt::object::{is_console_handle, CURRENT_PROCESS, CURRENT_THREAD};
use crate::ob::access::{
    EVENT_MODIFY_STATE,
    SEMAPHORE_MODIFY_STATE,
    SYNCHRONIZE,
    TIMER_MODIFY_STATE,
};
use crate::ob::{self, ObjectId, ObjectType, Parsed};
use crate::sched::dispatcher::Dispatcher;
use crate::sched::event::EVENT_WAKE_INCREMENT;
use crate::sched::wait::{self, WaitMode, WaitReason, WaitableId, MAXIMUM_WAIT_OBJECTS};
use crate::sched::DISPATCHER;
use crate::status::*;
use crate::sync::ShortGuard;

// --- Naming --------------------------------------------------------------------------------------

/// What an OBJECT_ATTRIBUTES asks of a create or an open: the path (empty for an unnamed object),
/// the directory a RootDirectory handle names (referenced for the call; none for an absolute path),
/// whether the last component compares case-insensitively (OBJ_CASE_INSENSITIVE, or a directory's
/// create or open: its type is a case-insensitive one), the handle's inheritance, OBJ_OPENIF and
/// OBJ_PERMANENT.
pub(super) struct Request<'n> {
    path: &'n [u16],
    root: Option<ob::ObRef>,
    case_insensitive: bool,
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
    let mut request = Request {
        path: &[],
        root: None,
        case_insensitive: kind == ObjectType::Directory,
        inherit: false,
        open_if: false,
        permanent: false,
    };
    if attributes.is_null() {
        return Ok(request);
    }
    let read = attributes::read(attributes, name)?;
    request.inherit = read.inherit();
    request.case_insensitive |= read.case_insensitive();
    request.open_if = read.attributes & OBJ_OPENIF != 0;
    request.permanent = read.attributes & OBJ_PERMANENT != 0;
    request.path = read.units();
    if !request.path.is_empty() {
        request.root = attributes::root_directory(read.root)?;
    }
    Ok(request)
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
        let parsed = match request.path {
            [] => None,
            path => Some(directory.parse(root, path, request.case_insensitive)?),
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
    let existing = ob::reference_by_path(root, request.path, request.case_insensitive)?;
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

// --- Events --------------------------------------------------------------------------------------

/// NtCreateEvent: a NotificationEvent (0, manual-reset) or a SynchronizationEvent (1, auto-reset),
/// signaled when asked; or the named one already bound (see [`create`]).
pub fn create_event(
    call: &mut NtCall,
    slot: UserPtr<u32>,
    access: u32,
    attributes: UserAddr,
    event_type: u32,
    initial_state: bool,
) -> NtResult {
    let kind = rules::event_kind(event_type)?;
    create(
        call.passive(),
        slot,
        access,
        attributes,
        ObjectType::Event,
        |directory| directory.create_event(kind, initial_state),
    )
}

/// NtOpenEvent (see [`open`]).
pub fn open_event(
    _call: &mut NtCall,
    slot: UserPtr<u32>,
    access: u32,
    attributes: UserAddr,
) -> NtResult {
    open(slot, access, attributes, ObjectType::Event)
}

/// What the event services share: `change` on the event's body, at the dispatch level, and the
/// event's previous state into `previous` when given (probed before the event changes). The
/// handle must grant EVENT_MODIFY_STATE (STATUS_ACCESS_DENIED: a SYNCHRONIZE-only handle waits on
/// the event and no more).
fn with_event(
    passive: &mut At<Passive>,
    event: Handle,
    previous: UserPtr<i32>,
    change: impl FnOnce(&mut Dispatcher, WaitableId) -> i32,
) -> NtResult {
    previous.addr().probe(4)?;
    let reference = object_needing(event.raw(), ObjectType::Event, EVENT_MODIFY_STATE)?;
    let was = change(
        &mut DISPATCHER.get(&mut passive.raise::<Dispatch>()),
        reference.event(),
    );
    previous.write_optional(was)?;
    Ok(STATUS_SUCCESS)
}

/// NtSetEvent: signal the event, granting its waiters the event wake boost.
pub fn set_event(call: &mut NtCall, event: Handle, previous: UserPtr<i32>) -> NtResult {
    with_event(call.passive(), event, previous, |dispatcher, event| {
        dispatcher.set_event(event, EVENT_WAKE_INCREMENT)
    })
}

/// NtResetEvent: clear the event; a waiter parked on it stays parked.
pub fn reset_event(call: &mut NtCall, event: Handle, previous: UserPtr<i32>) -> NtResult {
    with_event(call.passive(), event, previous, Dispatcher::reset_event)
}

/// NtClearEvent: clear the event (NtResetEvent without the previous state; kernel32's ResetEvent
/// calls it).
pub fn clear_event(call: &mut NtCall, event: Handle) -> NtResult {
    with_event(
        call.passive(),
        event,
        UserPtr::at(0),
        Dispatcher::reset_event,
    )
}

/// NtPulseEvent: signal the event for the waiters present — all of them for a notification event,
/// one for a synchronization event — and leave it cleared either way.
pub fn pulse_event(call: &mut NtCall, event: Handle, previous: UserPtr<i32>) -> NtResult {
    with_event(call.passive(), event, previous, rules::pulse_event)
}

// --- Mutants and semaphores ----------------------------------------------------------------------

/// NtCreateMutant: a fresh mutant, owned by the caller when asked, or the named one already bound
/// (whose ownership the call then leaves alone; see [`create`]).
pub fn create_mutant(
    call: &mut NtCall,
    slot: UserPtr<u32>,
    access: u32,
    attributes: UserAddr,
    initial_owner: bool,
) -> NtResult {
    create(
        call.passive(),
        slot,
        access,
        attributes,
        ObjectType::Mutex,
        |directory| {
            let id = directory.create_mutex()?;
            if initial_owner {
                // Owned before the name is bound: no open of the name finds it free.
                let mutex = directory.mutex(id).expect("just created");
                DISPATCHER
                    .get(&mut directory.apc().raise::<Dispatch>())
                    .acquire_mutex(mutex, crate::sched::current_thread());
            }
            Some(id)
        },
    )
}

/// NtOpenMutant (see [`open`]).
pub fn open_mutant(
    _call: &mut NtCall,
    slot: UserPtr<u32>,
    access: u32,
    attributes: UserAddr,
) -> NtResult {
    open(slot, access, attributes, ObjectType::Mutex)
}

/// NtReleaseMutant: give up one unit of the caller's ownership (the last frees the mutant for its
/// oldest waiter); the previous count into `previous` when given. STATUS_MUTANT_NOT_OWNED unless
/// the caller owns it. The handle needs no right: only the owner releases a mutant, so Windows
/// 2000's NtReleaseMutant references its handle for no access (a SYNCHRONIZE-only handle that
/// waited on the mutant releases it).
pub fn release_mutant(call: &mut NtCall, mutant: Handle, previous: UserPtr<i32>) -> NtResult {
    previous.addr().probe(4)?;
    let reference = object_of(mutant.raw(), ObjectType::Mutex)?;
    let was = DISPATCHER
        .get(&mut call.passive().raise::<Dispatch>())
        .release_mutex(reference.mutex(), crate::sched::current_thread())?;
    previous.write_optional(was)?;
    Ok(STATUS_SUCCESS)
}

/// NtCreateSemaphore: a fresh semaphore at the initial count with the given maximum, or the named
/// one already bound (see [`create`]). STATUS_INVALID_PARAMETER unless 0 <= initial <= maximum and
/// the maximum is positive.
pub fn create_semaphore(
    call: &mut NtCall,
    slot: UserPtr<u32>,
    access: u32,
    attributes: UserAddr,
    initial: i32,
    maximum: i32,
) -> NtResult {
    rules::check_semaphore(initial, maximum)?;
    create(
        call.passive(),
        slot,
        access,
        attributes,
        ObjectType::Semaphore,
        |directory| directory.create_semaphore(initial, maximum),
    )
}

/// NtOpenSemaphore (see [`open`]).
pub fn open_semaphore(
    _call: &mut NtCall,
    slot: UserPtr<u32>,
    access: u32,
    attributes: UserAddr,
) -> NtResult {
    open(slot, access, attributes, ObjectType::Semaphore)
}

/// NtReleaseSemaphore: add the count, waking as many waiters as it covers; the previous count into
/// `previous` when given. STATUS_INVALID_PARAMETER for a count that is not positive,
/// STATUS_SEMAPHORE_LIMIT_EXCEEDED past the maximum (the count unchanged, `previous` unwritten).
/// The handle must grant SEMAPHORE_MODIFY_STATE (STATUS_ACCESS_DENIED).
pub fn release_semaphore(
    call: &mut NtCall,
    semaphore: Handle,
    count: i32,
    previous: UserPtr<i32>,
) -> NtResult {
    previous.addr().probe(4)?;
    rules::check_release_count(count)?;
    let reference = object_needing(
        semaphore.raw(),
        ObjectType::Semaphore,
        SEMAPHORE_MODIFY_STATE,
    )?;
    let was = rules::release_semaphore(
        &mut DISPATCHER.get(&mut call.passive().raise::<Dispatch>()),
        reference.semaphore(),
        count,
    )?;
    previous.write_optional(was)?;
    Ok(STATUS_SUCCESS)
}

// --- Timers --------------------------------------------------------------------------------------

/// NtCreateTimer: a NotificationTimer (0, manual-reset) or a SynchronizationTimer (1, auto-reset),
/// unarmed, or the named one already bound (see [`create`]).
pub fn create_timer(
    call: &mut NtCall,
    slot: UserPtr<u32>,
    access: u32,
    attributes: UserAddr,
    timer_type: u32,
) -> NtResult {
    let manual_reset = rules::timer_manual_reset(timer_type)?;
    create(
        call.passive(),
        slot,
        access,
        attributes,
        ObjectType::Timer,
        |directory| directory.create_timer(manual_reset),
    )
}

/// NtOpenTimer (see [`open`]).
pub fn open_timer(
    _call: &mut NtCall,
    slot: UserPtr<u32>,
    access: u32,
    attributes: UserAddr,
) -> NtResult {
    open(slot, access, attributes, ObjectType::Timer)
}

/// Write a BOOLEAN out argument, when given.
fn write_boolean(at: UserAddr, value: bool) -> Result<(), NtStatus> {
    if !at.is_null() {
        at.write(&[u8::from(value)])?;
    }
    Ok(())
}

/// NtSetTimer: arm the timer (see [`crate::sched::waitable_timer`]). The due time is absolute (a
/// system time) when positive, relative when negative, both on the timer table's one clock (see
/// [`wait::due_time`]); the period is in milliseconds, zero for a one-shot. A completion routine is
/// queued to the calling thread at each expiry, with its context and the time the timer was
/// signaled (a FILETIME's low and high dwords). Whether the timer was armed before goes into
/// `previous` when given. The resume flag is not supported: the set succeeds with
/// STATUS_TIMER_RESUME_IGNORED, as on a machine without power management.
/// STATUS_INVALID_PARAMETER for a negative period. The handle must grant TIMER_MODIFY_STATE
/// (STATUS_ACCESS_DENIED).
#[allow(clippy::too_many_arguments)]
pub fn set_timer(
    call: &mut NtCall,
    timer: Handle,
    due_time: UserPtr<u64>,
    routine: UserAddr,
    context: UserAddr,
    resume: bool,
    period: i32,
    previous: UserAddr,
) -> NtResult {
    previous.probe(1)?;
    let reference = object_needing(timer.raw(), ObjectType::Timer, TIMER_MODIFY_STATE)?;
    let due = due_time.read()? as i64;
    let period = rules::timer_period(period)?;
    let timer = reference.timer();
    let crate::sched::timer::TimerId::Waitable(index) = timer else {
        unreachable!("a timer object's body is a waitable timer");
    };
    let thread = crate::sched::current_thread();
    let armed = {
        let mut dispatch = call.passive().raise::<Dispatch>();
        // The clock's reading and the set as one step, masked: a tick between them would move the
        // clock under the set's due-time verdict (see `Dispatcher::insert_timer`).
        let _masked = crate::pcr::pcr().mask_guard();
        let (now, system_time) = crate::interrupt::clock::read_at(&mut *dispatch, |clock| {
            (clock.interrupt_time(), clock.system_time())
        });
        let signal_time =
            crate::time::boot_filetime_at(&mut dispatch.raise::<crate::level::Clock>())
                + system_time;
        let due = wait::due_time(due, now, signal_time);
        let mut dispatcher = DISPATCHER.get(&mut dispatch);
        // The cancel first: the APC record may still be queued from the previous set.
        let armed = dispatcher.cancel_waitable_timer(timer);
        let completion = !routine.is_null();
        if completion {
            crate::user::apc::init(
                &mut dispatcher.waitable_timer_mut(index).apc,
                thread,
                routine.raw(),
                context.raw(),
            );
        }
        dispatcher.set_waitable_timer(timer, due, now, period, completion, signal_time);
        armed
    };
    write_boolean(previous, armed)?;
    Ok(rules::set_timer_status(resume))
}

/// NtCancelTimer: disarm the timer, its period and any queued completion APC dropped; the signal
/// state is left as it was, and goes into `current` when given. The handle must grant
/// TIMER_MODIFY_STATE (STATUS_ACCESS_DENIED).
pub fn cancel_timer(call: &mut NtCall, timer: Handle, current: UserAddr) -> NtResult {
    current.probe(1)?;
    let reference = object_needing(timer.raw(), ObjectType::Timer, TIMER_MODIFY_STATE)?;
    let signaled = DISPATCHER
        .get(&mut call.passive().raise::<Dispatch>())
        .cancel_waitable_timer(reference.timer());
    write_boolean(current, signaled)?;
    Ok(STATUS_SUCCESS)
}

// --- Waits ----------------------------------------------------------------------------------------

/// A timeout argument as the waits take it: none (a null pointer) waits forever; otherwise the
/// interval from now, in 100 ns units ([`wait::wait_interval`]: negative values are relative
/// already, positive ones an absolute system time, one already past no interval, which the waits
/// complete at once). The longest relative interval stays the far future the wrap-safe due
/// arithmetic makes it.
fn timeout_of(at: UserPtr<u64>) -> Result<Option<i64>, NtStatus> {
    if at.is_null() {
        return Ok(None);
    }
    Ok(Some(interval_of(at.read()? as i64)))
}

/// A LARGE_INTEGER interval (see [`timeout_of`]) as a relative one.
fn interval_of(value: i64) -> i64 {
    wait::wait_interval(value, crate::time::system_filetime())
}

/// The waitable a handle names, with the object it belongs to (the wait holds it, which checks it
/// still lives): a table object's header, or the thread and process pseudo-handles' own objects.
/// A file object's is its own event, which its reads and writes clear and set (see
/// [`crate::nt::file`]'s `signal`). STATUS_INVALID_HANDLE for a handle naming nothing (a console
/// handle included), STATUS_OBJECT_TYPE_MISMATCH for an object no wait can name (a section, the
/// directory).
/// The handle must grant SYNCHRONIZE, checked before the kind as Windows 2000's waits reference
/// their handles for it (STATUS_ACCESS_DENIED: the threads capture's handle OpenThread made with
/// THREAD_QUERY_INFORMATION alone).
pub(crate) fn waitable_of(handle: u32) -> Result<(ObjectId, WaitableId), NtStatus> {
    let id = match handle {
        CURRENT_THREAD => ob::current_thread().ok_or(STATUS_INVALID_HANDLE)?,
        CURRENT_PROCESS => crate::process::current().object(),
        _ if is_console_handle(handle) => return Err(STATUS_INVALID_HANDLE),
        _ => {
            let entry = calling_process()
                .lookup_handle(handle)
                .ok_or(STATUS_INVALID_HANDLE)?;
            let id = entry.object_id().ok_or(STATUS_INVALID_HANDLE)?;
            ob::access::check(id.kind.granted(entry.access), SYNCHRONIZE)?;
            id
        }
    };
    if id.kind == ObjectType::File {
        // The file object's own event, at its record's address; the wait holds the object (an
        // object gone meanwhile fails the wait's hold, its address never waited on).
        let reference = ob::reference(id).ok_or(STATUS_INVALID_HANDLE)?;
        return Ok((id, ob::file_object(reference).completion()));
    }
    let waitable = id.waitable().ok_or(STATUS_OBJECT_TYPE_MISMATCH)?;
    Ok((id, waitable))
}

/// The single-object wait: the status as the wait completes it. A blocking wait parks the calling
/// thread; a kernel APC breaks it and the shared entry replays it after the delivery, the deadline
/// preserved. The wait holds its object throughout, replays included: a handle closed meanwhile
/// leaves it waiting on a live object. STATUS_INVALID_HANDLE when the object went before the wait
/// could hold it (another thread closed its last handle).
fn wait_one(
    waitable: (ObjectId, WaitableId),
    timeout: Option<i64>,
    alertable: bool,
) -> Result<NtStatus, NtStatus> {
    signal_and_wait_one(None, waitable, timeout, alertable)
}

/// [`wait_one`], with SignalAndWait's signal first in the same hold of the dispatcher lock as the
/// wait's start (KeSetEvent's Wait argument keeps the lock into the wait on Windows 2000): no
/// processor sees the signal before the caller waits. Made once, at the first start (a replay does
/// not signal again); its refusal fails the call, nothing waited.
fn signal_and_wait_one(
    mut signal: Option<Signal>,
    (object, waitable): (ObjectId, WaitableId),
    timeout: Option<i64>,
    alertable: bool,
) -> Result<NtStatus, NtStatus> {
    let mut refused = None;
    let status = ob::waiting(&[object], || {
        wait::wait_current_with(|dispatcher, thread, stamp, replay| {
            if let Some(signal) = signal.take() {
                if let Err(status) = rules::signal(dispatcher, signal, thread) {
                    refused = Some(status);
                    return wait::WaitDisposition::Complete(status);
                }
            }
            let timeout = wait::replay_timeout(
                dispatcher.thread(thread),
                replay,
                timeout,
                stamp.interrupt_time,
            );
            dispatcher.wait_for(
                thread,
                waitable,
                WaitReason::UserRequest,
                WaitMode::User,
                alertable,
                timeout,
                stamp,
            )
        })
    })
    .ok_or(STATUS_INVALID_HANDLE)?;
    refused.map_or(Ok(status), Err)
}

/// NtWaitForSingleObject: wait on the object the handle names (the thread and process
/// pseudo-handles included), alertably when asked — a user APC queued on the caller (or arriving
/// while it waits) runs, and the wait returns STATUS_USER_APC.
pub fn wait_for_single_object(
    _call: &mut NtCall,
    object: Handle,
    alertable: bool,
    timeout: UserPtr<u64>,
) -> NtResult {
    let timeout = timeout_of(timeout)?;
    let waitable = waitable_of(object.raw())?;
    wait_one(waitable, timeout, alertable)
}

/// NtWaitForMultipleObjects: wait on up to 64 objects at once — WaitAny (1: the lowest signaled
/// index, STATUS_WAIT_0 + n or STATUS_ABANDONED_WAIT_0 + n) or WaitAll (0: STATUS_WAIT_0, every
/// object taken at once). STATUS_INVALID_PARAMETER_1 for no objects or more than 64,
/// STATUS_INVALID_PARAMETER_3 for another wait type, STATUS_INVALID_PARAMETER_MIX for a wait-all
/// naming an object twice.
pub fn wait_for_multiple_objects(
    _call: &mut NtCall,
    count: u32,
    handles: UserAddr,
    wait_type: u32,
    alertable: bool,
    timeout: UserPtr<u64>,
) -> NtResult {
    let (count, wait_all) = super::wait::multiple_wait(count, wait_type)?;
    let timeout = timeout_of(timeout)?;
    let mut raw = [0u32; MAXIMUM_WAIT_OBJECTS];
    handles.read(&mut raw.as_bytes_mut()[..count * size_of::<u32>()])?;
    let mut objects = [WaitableId::Event(0); MAXIMUM_WAIT_OBJECTS];
    let mut held = [ObjectId {
        kind: ObjectType::Event,
        index: 0,
        generation: 0,
    }; MAXIMUM_WAIT_OBJECTS];
    for ((object, id), &handle) in objects.iter_mut().zip(&mut held).zip(&raw[..count]) {
        (*id, *object) = waitable_of(handle)?;
    }
    let objects = &objects[..count];
    super::wait::check_objects(objects, wait_all)?;
    // The wait holds every object it names throughout, replays included.
    let status = ob::waiting(&held[..count], || {
        wait::wait_current_with(|dispatcher, thread, stamp, replay| {
            let timeout = wait::replay_timeout(
                dispatcher.thread(thread),
                replay,
                timeout,
                stamp.interrupt_time,
            );
            dispatcher.wait_for_multiple(
                thread,
                objects,
                wait_all,
                WaitReason::UserRequest,
                WaitMode::User,
                alertable,
                timeout,
                stamp,
            )
        })
    });
    status.ok_or(STATUS_INVALID_HANDLE)
}

/// NtSignalAndWaitForSingleObject: signal one object — set an event, release a semaphore by one,
/// or release a mutant — and wait on another, as one step: the signal and the wait's start in one
/// hold of the dispatcher lock, so no thread the signal wakes, on any processor, acts before the
/// caller waits (see [`signal_and_wait_one`]). The signal's own
/// refusals fail the call before any wait: STATUS_SEMAPHORE_LIMIT_EXCEEDED,
/// STATUS_MUTANT_NOT_OWNED, or STATUS_OBJECT_TYPE_MISMATCH for an object that cannot be signaled.
/// The signal's handle must grant what signaling its kind needs (see [`ob::access::signal_right`]:
/// an event's EVENT_MODIFY_STATE, a semaphore's SEMAPHORE_MODIFY_STATE, nothing for a mutant's
/// owner), the wait's SYNCHRONIZE (STATUS_ACCESS_DENIED).
pub fn signal_and_wait_for_single_object(
    _call: &mut NtCall,
    signal: Handle,
    wait: Handle,
    alertable: bool,
    timeout: UserPtr<u64>,
) -> NtResult {
    let timeout = timeout_of(timeout)?;
    let waitable = waitable_of(wait.raw())?;
    let signal = signal.raw();
    let kind = if is_console_handle(signal) {
        None
    } else {
        calling_process()
            .lookup_handle(signal)
            .and_then(|entry| entry.object_id())
            .map(|id| id.kind)
    };
    let (kind, needed) = rules::signal_needs(kind)?;
    let reference = object_needing(signal, kind, needed)?;
    let signal = match kind {
        ObjectType::Event => Signal::Event(reference.event()),
        ObjectType::Semaphore => Signal::Semaphore(reference.semaphore()),
        _ => Signal::Mutant(reference.mutex()),
    };
    signal_and_wait_one(Some(signal), waitable, timeout, alertable)
}

/// NtDelayExecution: park the calling thread for the interval (see [`timeout_of`]) — the delay
/// discipline on the caller's own timer. An interval already past is the pure yield; the longest
/// relative one parks for good. A kernel APC breaks the delay and the shared entry replays it with
/// the remaining time; the delay completes as STATUS_SUCCESS, or STATUS_USER_APC when an alertable
/// one ran user APCs.
pub fn delay_execution(_call: &mut NtCall, alertable: bool, interval: UserPtr<u64>) -> NtResult {
    let interval = interval_of(interval.read()? as i64);
    let status = wait::wait_current_with(|dispatcher, thread, stamp, replay| {
        let interval = if replay {
            wait::replay_interval(
                dispatcher.thread(thread).timer.due_time,
                stamp.interrupt_time,
            )
        } else {
            interval
        };
        dispatcher.delay(thread, WaitMode::User, alertable, interval, stamp)
    });
    Ok(crate::sched::dispatcher::Dispatcher::delay_completed(
        status,
    ))
}

/// NtYieldExecution: hand the processor to any ready thread, a lower-priority one included (see
/// [`crate::sched::dispatcher::Dispatcher::yield_execution`]). STATUS_SUCCESS when another thread
/// ran, STATUS_NO_YIELD_PERFORMED when none was ready.
pub fn yield_execution(_call: &mut NtCall) -> NtResult {
    let status = wait::wait_current_with(|dispatcher, thread, _stamp, _replay| {
        if dispatcher.yield_execution(thread) {
            dispatcher.thread_mut(thread).wait_status = STATUS_SUCCESS;
            wait::WaitDisposition::Yield
        } else {
            wait::WaitDisposition::Complete(STATUS_NO_YIELD_PERFORMED)
        }
    });
    Ok(status)
}

// --- Handles and APCs ----------------------------------------------------------------------------

/// NtDuplicateObject: a new handle in the target process naming the object the source handle names
/// in the source process — any processes the caller holds handles with PROCESS_DUP_HANDLE to, its
/// own among them (see [`super::object::reference_process`]). The current-thread and
/// current-process pseudo-handles duplicate to real handles to their objects: the calling thread,
/// and the source process (a pseudo-handle is read in the source process's context, as MSDN's
/// DuplicateHandle reads the source handle). The duplicate has the access asked for (mapped as an
/// open's) or the source's (DUPLICATE_SAME_ACCESS), is inheritable as the attributes say
/// (OBJ_INHERIT), and the call optionally closes the source in its process
/// (DUPLICATE_CLOSE_SOURCE), which a found source is whatever happens next, its slot freed before
/// the duplicate is made (see [`super::object::duplicate_entry`]); with no target process, closing
/// it is all the call does. The new handle's value goes into the caller's memory: a target handle
/// the probe refuses fails the call before anything is looked up. A process that has ended is
/// STATUS_PROCESS_IS_TERMINATING on either side (its handles are gone with it).
#[allow(clippy::too_many_arguments)]
pub fn duplicate_object(
    _call: &mut NtCall,
    source_process: Handle,
    source: Handle,
    target_process: Handle,
    target: UserPtr<u32>,
    access: u32,
    attributes: u32,
    options: u32,
) -> NtResult {
    use super::object::{
        duplicate_entry,
        reference_process,
        DuplicateTables,
        TargetProcess,
        PROCESS_DUP_HANDLE,
    };
    use crate::ob::Target;
    use crate::process::pool::of_object;

    /// The two processes' tables, by their objects (the call holds both): an object's handle
    /// counts on the object (a file object's duplicate shares its position, as the files fixture's
    /// handles block shows).
    struct Tables {
        source: ObjectId,
        target: Option<ObjectId>,
    }
    impl Tables {
        fn target(&self) -> &'static crate::process::Process {
            of_object(self.target.expect("a duplicate has a target process"))
                .expect("the call holds its target process")
        }

        fn source(&self) -> &'static crate::process::Process {
            of_object(self.source).expect("the call holds its source process")
        }
    }
    impl DuplicateTables for Tables {
        fn insert(&mut self, entry: ob::Entry) -> Option<core::num::NonZeroU32> {
            let Target::Object(id) = entry.target;
            // The access asked for is mapped as an open's is (the source's, already mapped, stays).
            self.target()
                .insert_object(id, id.kind.granted(entry.access), entry.inherit)
        }

        fn close_duplicate(&mut self, handle: u32) {
            self.target().close_handle(handle);
        }

        fn take_source(&mut self, handle: u32) -> Option<ob::Entry> {
            self.source().take_handle(handle)
        }

        fn release_source(&mut self, entry: ob::Entry) {
            self.source().release_handle(entry);
        }
    }

    let source = source.raw();
    target.addr().probe(4)?;
    let source_process = reference_process(source_process.raw(), PROCESS_DUP_HANDLE)?;
    if source_process.ended() {
        return Err(STATUS_PROCESS_IS_TERMINATING);
    }
    let entry = if source == CURRENT_THREAD {
        let id = ob::current_thread().ok_or(STATUS_INVALID_HANDLE)?;
        ob::Entry::object(id, ob::THREAD_ALL_ACCESS, false)
    } else if source == CURRENT_PROCESS {
        // The pseudo-handle becomes a real handle to the process's object.
        ob::Entry::object(source_process.id(), ob::PROCESS_ALL_ACCESS, false)
    } else if is_console_handle(source) {
        return Err(STATUS_INVALID_HANDLE);
    } else {
        source_process
            .record()
            .lookup_handle(source)
            .ok_or(STATUS_INVALID_HANDLE)?
    };
    let closable = (source != CURRENT_THREAD && source != CURRENT_PROCESS).then_some(source);
    let reached = match target_process.raw() {
        0 => None,
        handle => Some(reference_process(handle, PROCESS_DUP_HANDLE)),
    };
    let target_process = match &reached {
        None => TargetProcess::None,
        Some(Err(status)) => TargetProcess::Refused(*status),
        Some(Ok(process)) if process.ended() => {
            TargetProcess::Refused(STATUS_PROCESS_IS_TERMINATING)
        }
        Some(Ok(_)) => TargetProcess::Reached,
    };
    let mut tables = Tables {
        source: source_process.id(),
        target: reached
            .as_ref()
            .and_then(|process| process.as_ref().ok())
            .map(|process| process.id()),
    };
    duplicate_entry(
        &mut tables,
        entry,
        closable,
        target_process,
        access,
        attributes,
        options,
        |handle| target.write_optional(handle),
    )
}

/// NtQueueApcThread: queue `routine` on the thread's user-APC queue, with its three arguments; it
/// runs when that thread next waits alertably (or before its first instruction, if it never ran),
/// and a thread waiting alertably now is woken for it. STATUS_INVALID_HANDLE for a handle
/// naming no thread, STATUS_NO_MEMORY when no page is left for the APC's record (Windows 2000's
/// KAPC from the nonpaged pool), STATUS_UNSUCCESSFUL for a thread that has ended.
pub fn queue_apc_thread(
    call: &mut NtCall,
    thread: Handle,
    routine: UserAddr,
    argument1: UserAddr,
    argument2: UserAddr,
    argument3: UserAddr,
) -> NtResult {
    let reference = if thread.raw() == CURRENT_THREAD {
        ob::current_thread()
            .and_then(ob::reference)
            .ok_or(STATUS_INVALID_HANDLE)?
    } else {
        let needed = crate::nt::object::THREAD_SET_CONTEXT;
        object_granting(thread.raw(), ObjectType::Thread, |access| {
            crate::nt::object::thread_access(access) & needed == needed
        })?
    };
    let target = reference.thread();
    let mut dispatch = call.passive().raise::<Dispatch>();
    let mut dispatcher = DISPATCHER.get(&mut dispatch);
    let apc = dispatcher
        .allocate_user_apc(&crate::slots::KERNEL_PAGES)
        .map_err(|_| STATUS_NO_MEMORY)?;
    crate::user::apc::init(
        dispatcher.apc_mut(apc),
        target,
        routine.raw(),
        argument1.raw(),
    );
    if dispatcher.queue_apc(apc, argument2.raw() as usize, argument3.raw() as usize, 0) {
        Ok(STATUS_SUCCESS)
    } else {
        dispatcher.free_user_apc(apc);
        Err(STATUS_UNSUCCESSFUL)
    }
}
