//! File objects: one CreateFile each, over the device context it opens, and the object's
//! synchronous-I/O lock (FILE_OBJECT's Busy, Waiters and Lock).

use core::cell::UnsafeCell;
use core::ptr::NonNull;
use core::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering};

use super::records::FileRecordId;
use crate::fs::search::Search;
use crate::sched::dispatcher::Dispatcher;
use crate::sched::event::{Event, EventKind};
use crate::sched::thread::ThreadId;
use crate::sched::wait::{ClockStamp, WaitDisposition, WaitMode, WaitReason, WaitableId};

/// The device a file object is open on, and that device's context for the open: what Windows
/// 2000's FILE_OBJECT names in its DeviceObject and its driver's FsContext and FsContext2
/// (FastFat's file control block and its per-open block). The file services make the I/O
/// manager's own checks on the object first (the handle, the rights, the I/O status block, the
/// event), then serve the request by the device the context names, one arm per device.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Context {
    /// A file or directory of the boot volume, served by the FAT file system: its file record. The
    /// open's own state (its position, its directory search) is the object's [`IoState`].
    Disk(FileRecordId),
    /// One end of a pipe instance, served by the named-pipe file system (NPFS's CCB and the end
    /// it opens, its FsContext and FsContext2).
    Pipe(crate::fs::pipes::PipeEnd),
    /// The null device (`\Device\Null`, the DOS device NUL): its reads find the end at once, its
    /// writes take every byte and keep none. It keeps no state of its own.
    Null,
    /// A device a loaded driver made, served by its driver through IRPs: the I/O manager's record
    /// of the open's FILE_OBJECT (see [`crate::dev::io`]).
    Device(crate::dev::io::DeviceFile),
}

/// A file object's body: one open of one file.
///
/// What its open set (its device's context, its access and rights, its sharing, its options) is
/// never written again once the object is published, and reads freely through a shared reference.
/// What its calls move, the position and the directory search ([`IoState`]), sits in a cell its
/// lock guards: only the lock's holder reaches it ([`FileObject::serialized`]).
pub struct FileObject {
    /// The device the object is open on, and its context there.
    pub context: Context,
    /// The access granted, as the share check reads it.
    pub access: u8,
    /// The access granted, the file rights the generic ones map to (FILE_READ_DATA,
    /// FILE_WRITE_ATTRIBUTES, DELETE, ...): what each service checks.
    pub granted: u32,
    /// The sharing allowed others.
    pub share: u8,
    /// Whether the file goes with this open's cleanup (FILE_DELETE_ON_CLOSE).
    pub delete_on_close: bool,
    /// Whether the object keeps a position (opened for synchronous I/O): a read or write without
    /// an offset uses and moves it.
    pub synchronous: bool,
    /// The synchronous-I/O lock: a call reading, writing or moving the position through the
    /// object holds it, so the position moves one call at a time (FO_SYNCHRONOUS_IO's
    /// serialization).
    pub lock: FileLock,
    /// The object's own event (FILE_OBJECT's Event): a notification event, clear at the open,
    /// cleared as each read or write starts and set as it completes when the caller named no event
    /// of its own or the object is synchronous (IopCompleteRequest's). A wait on the file's handle
    /// waits on it.
    completion: UnsafeCell<Event>,
    /// The position and the search, reached by the lock's holder only.
    io: UnsafeCell<IoState>,
}

/// What a file object's calls move under its lock.
pub struct IoState {
    /// Where the next read or write starts.
    pub position: u64,
    /// The directory search the object's queries continue (none before the first query): the
    /// file object's own, as Windows 2000 keeps it in the object's context block, so it goes with
    /// the object.
    pub search: Option<Search>,
}

impl FileObject {
    /// A file object open on `context`, at its start, synchronous; call [`FileObject::init`] at its
    /// final address.
    pub const fn new(context: Context, access: u8, granted: u32, share: u8) -> Self {
        FileObject {
            context,
            access,
            granted,
            share,
            delete_on_close: false,
            synchronous: true,
            lock: FileLock::new(),
            completion: UnsafeCell::new(Event::new(EventKind::Notification, false)),
            io: UnsafeCell::new(IoState {
                position: 0,
                search: None,
            }),
        }
    }

    /// A pool's fresh record: overwritten by the object manager's create before any use, so its
    /// context is never read.
    pub const fn none() -> Self {
        FileObject::new(Context::Disk(FileRecordId(0)), 0, 0, 0)
    }

    /// The record of the disk file the object opens; none for an object of another device. What
    /// only a disk file has (a section's pages, an image, a directory a name starts at) asks for it
    /// here, and refuses another device's object with its own status.
    pub fn disk(&self) -> Option<FileRecordId> {
        match self.context {
            Context::Disk(record) => Some(record),
            Context::Pipe(_) | Context::Null | Context::Device(_) => None,
        }
    }

    /// Name the lock's event and the object's own by their addresses; call once at the final
    /// address.
    pub fn init(&mut self) {
        self.lock.init();
        self.completion.get_mut().init();
    }

    /// The object's own event's name, as the dispatcher takes it: its header's address (no
    /// reference to the event is formed: the dispatcher may be walking its waiters meanwhile). It
    /// stays where it is while anything holds the object.
    pub fn completion(&self) -> WaitableId {
        let header = crate::sync::field::field_ptr!(self.completion.get(), Event, waitable);
        WaitableId::Embedded(NonNull::new(header).expect("an object is not null"))
    }

    /// Run `body` on the position and the search, holding the object's lock: taken first (blocking
    /// while another call holds it), released once `body` is done. The caller is inside a critical
    /// region, as for any lock held across a wait (the body's disk reads): see
    /// [`crate::fs::io::serialized`].
    #[cfg(target_arch = "x86")]
    pub fn serialized<R>(&self, body: impl FnOnce(&mut IoState) -> R) -> R {
        self.lock.acquire();
        // SAFETY: the running thread holds the lock, and every way to the cell goes through it, so
        // this is the only reference to the state until the release below.
        let result = body(unsafe { &mut *self.io.get() });
        self.lock.release();
        result
    }

    /// [`FileObject::serialized`] for a call that may wait as long as another party decides (a
    /// pipe's read until a writer comes), outside any critical region: taking the lock is a wait
    /// that ends the thread's termination interrupts, with the wait's status (STATUS_USER_APC),
    /// as Windows 2000's IopAcquireFileObjectLock reports an interrupted acquisition, and `body`
    /// is not run then.
    #[cfg(target_arch = "x86")]
    pub fn serialized_interruptible<R>(
        &self,
        body: impl FnOnce(&mut IoState) -> R,
    ) -> Result<R, crate::status::NtStatus> {
        self.lock.acquire_interruptible()?;
        // SAFETY: as in `serialized`: the running thread holds the lock until the release below.
        let result = body(unsafe { &mut *self.io.get() });
        self.lock.release();
        Ok(result)
    }
}

/// The priority increment a release grants the waiter its event wakes: none, as
/// IopReleaseFileObjectLock's KeSetEvent grants.
const RELEASE_INCREMENT: i8 = 0;

/// A file object's synchronous-I/O lock, in Windows 2000's shape: a busy flag, a count of the
/// threads waiting, and a synchronization event (FILE_OBJECT's Busy, Waiters and Lock).
///
/// Taking it sets the busy flag when it is clear (IopAcquireFastLock); otherwise the taker counts
/// itself among the waiters and loops: try the flag again, else wait on the event
/// (IopAcquireFileObjectLock). Releasing clears the flag and, when anyone waits, sets the event
/// with no priority increment (IopReleaseFileObjectLock). The release hands nothing over: the
/// waiter the event readies takes its chance when it runs, and the releasing thread may take the
/// lock straight back before then; a waiter that finds it taken again waits again. A signal set
/// while its waiter is not parked yet stays on the event and lets the next wait through, to try
/// the flag once more.
///
/// The holder may block under the lock (a read's disk waits), so it is taken only inside a
/// critical region. The holder is recorded, and a holder taking the lock again is refused: it
/// would wait for itself.
pub struct FileLock {
    busy: AtomicBool,
    waiters: AtomicU32,
    /// The holding thread ([`crate::block::lock::identity`]); 0 while the lock is free.
    owner: AtomicUsize,
    event: UnsafeCell<Event>,
}

impl FileLock {
    /// A free lock, its event clear (KeInitializeEvent(SynchronizationEvent, FALSE)). Call
    /// [`FileLock::init`] once it is at its final address.
    pub const fn new() -> Self {
        FileLock {
            busy: AtomicBool::new(false),
            waiters: AtomicU32::new(0),
            owner: AtomicUsize::new(0),
            event: UnsafeCell::new(Event::new(EventKind::Synchronization, false)),
        }
    }

    /// Name the event by its address; once, at the lock's final address.
    pub fn init(&mut self) {
        self.event.get_mut().init();
    }

    /// Whether a thread holds the lock.
    #[cfg(test)]
    fn is_busy(&self) -> bool {
        self.busy.load(Ordering::SeqCst)
    }

    /// The event's name, as the dispatcher takes it: its header's address. No reference to the
    /// event is formed: the dispatcher may be walking its waiters meanwhile.
    fn event(&self) -> WaitableId {
        let header = crate::sync::field::field_ptr!(self.event.get(), Event, waitable);
        WaitableId::Embedded(NonNull::new(header).expect("a lock is not null"))
    }

    /// Set the busy flag for `taker` if it is clear: whether `taker` holds the lock now.
    fn take(&self, taker: ThreadId) -> bool {
        let taker = crate::block::lock::identity(taker);
        assert_ne!(
            self.owner.load(Ordering::SeqCst),
            taker,
            "a file object's lock taken again by its owner"
        );
        if self.busy.swap(true, Ordering::SeqCst) {
            return false;
        }
        self.owner.store(taker, Ordering::SeqCst);
        true
    }

    /// Park `thread` on the event, or let it through at once when a signal waits there (the switch
    /// away is the caller's business, as with any wait).
    fn wait_for(
        &self,
        dispatcher: &mut Dispatcher,
        thread: ThreadId,
        stamp: ClockStamp,
    ) -> WaitDisposition {
        dispatcher.wait_for(
            thread,
            self.event(),
            WaitReason::Executive,
            WaitMode::Kernel,
            false,
            None,
            stamp,
        )
    }

    /// Clear the busy flag: whether anyone waits, so the event is to be set.
    fn free(&self) -> bool {
        self.owner.store(0, Ordering::SeqCst);
        assert!(
            self.busy.swap(false, Ordering::SeqCst),
            "releasing a file object's lock nobody holds"
        );
        self.waiters.load(Ordering::SeqCst) != 0
    }

    /// Give the lock up, setting the event when anyone waits (see [`FileLock`]).
    #[cfg(test)]
    fn release_with(&self, dispatcher: &mut Dispatcher) {
        if self.free() {
            dispatcher.set_event(self.event(), RELEASE_INCREMENT);
        }
    }

    /// Take the lock for the running thread, blocking while another holds it.
    #[cfg(target_arch = "x86")]
    fn acquire(&self) {
        let running = crate::sched::current_thread();
        if self.take(running) {
            return;
        }
        self.waiters.fetch_add(1, Ordering::SeqCst);
        while !self.take(running) {
            // A non-alertable kernel wait ends by the event's signal (a kernel APC's break
            // re-enters the same wait); the flag is tried again either way.
            let _ = crate::sched::wait::wait_current_with(|dispatcher, thread, stamp, _replay| {
                self.wait_for(dispatcher, thread, stamp)
            });
        }
        self.waiters.fetch_sub(1, Ordering::SeqCst);
    }

    /// Take the lock for the running thread, as [`FileLock::acquire`] does, its waits user-mode
    /// ones (Windows 2000 waits in the requestor's mode): a termination's exit, pending at the
    /// thread's return to user mode, ends the wait with STATUS_USER_APC, and the thread gives up
    /// without the lock, no longer counted among the waiters.
    #[cfg(target_arch = "x86")]
    fn acquire_interruptible(&self) -> Result<(), crate::status::NtStatus> {
        let running = crate::sched::current_thread();
        if self.take(running) {
            return Ok(());
        }
        self.waiters.fetch_add(1, Ordering::SeqCst);
        while !self.take(running) {
            let status =
                crate::sched::wait::wait_current_with(|dispatcher, thread, stamp, _replay| {
                    dispatcher.wait_for(
                        thread,
                        self.event(),
                        WaitReason::Executive,
                        WaitMode::User,
                        false,
                        None,
                        stamp,
                    )
                });
            if status == crate::status::STATUS_USER_APC {
                self.waiters.fetch_sub(1, Ordering::SeqCst);
                return Err(status);
            }
        }
        self.waiters.fetch_sub(1, Ordering::SeqCst);
        Ok(())
    }

    /// Give up the lock the running thread holds; the dispatcher is needed only to set the event.
    #[cfg(target_arch = "x86")]
    fn release(&self) {
        if self.free() {
            crate::level::raised::<crate::level::Dispatch, _>(|dispatch| {
                crate::sched::DISPATCHER
                    .get(dispatch)
                    .set_event(self.event(), RELEASE_INCREMENT);
            });
        }
    }
}

impl Default for FileLock {
    fn default() -> Self {
        FileLock::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sched::process::SchedProcess;
    use crate::sched::testkit::Rec;
    use crate::sched::thread::{Thread, ThreadState};

    const NOW: ClockStamp = ClockStamp {
        interrupt_time: 0,
        tick: 0,
    };

    fn dispatcher() -> crate::sched::testkit::Disp {
        crate::sched::testkit::dispatcher()
    }

    fn lock() -> &'static FileLock {
        let lock = Box::leak(Box::new(FileLock::new()));
        lock.init();
        lock
    }

    /// A running thread of the installed dispatcher, and its name.
    fn thread() -> (Rec<Thread>, ThreadId) {
        let process = Box::leak(Box::new(SchedProcess::new(
            crate::mem::phys::PhysAddr::new(0x0090_0000),
            8,
        )));
        let mut thread = crate::sched::testkit::thread(process);
        thread.state = ThreadState::Running;
        let id = ThreadId::from(&*thread);
        (thread, id)
    }

    /// The readied `thread` (the only one) selected and running.
    fn run(mut d: crate::sched::testkit::Disp, thread: &mut Rec<Thread>, id: ThreadId) {
        assert_eq!(d.select_next(), Some(id));
        thread.state = ThreadState::Running;
    }

    fn signaled(lock: &FileLock) -> bool {
        // SAFETY: a test's lock, on one thread: nothing else reaches the event meanwhile.
        unsafe { (*lock.event.get()).signaled() }
    }

    /// The acquisition's slow path up to its wait: the taker counted among the waiters, the flag
    /// tried, and the wait on the event entered.
    fn contend(
        mut d: crate::sched::testkit::Disp,
        lock: &FileLock,
        taker: ThreadId,
    ) -> WaitDisposition {
        lock.waiters.fetch_add(1, Ordering::SeqCst);
        assert!(!lock.take(taker), "the flag is set");
        lock.wait_for(&mut d, taker, NOW)
    }

    /// A free lock is taken at once and leaves the event alone; a second taker finds the flag set
    /// and parks on the event.
    #[test]
    fn a_held_lock_parks_the_second_taker() {
        let d = dispatcher();
        let lock = lock();
        let (_holder, h) = thread();
        let (waiter, w) = thread();
        assert!(!lock.is_busy());
        assert!(lock.take(h));
        assert!(lock.is_busy());
        assert!(!signaled(lock));
        assert_eq!(contend(d, lock, w), WaitDisposition::Yield);
        assert_eq!(waiter.state(), ThreadState::Waiting);
    }

    /// Windows 2000's release hands nothing over: it frees the lock and readies the waiter, and
    /// the releasing thread may take the lock straight back before the waiter runs; the waiter
    /// then finds it taken and waits again. A release with nobody waiting leaves the event clear.
    #[test]
    fn the_release_readies_a_waiter_without_handing_it_the_lock() {
        let mut d = dispatcher();
        let lock = lock();
        let (_holder, h) = thread();
        let (mut waiter, w) = thread();
        assert!(lock.take(h));
        assert_eq!(contend(d, lock, w), WaitDisposition::Yield);

        lock.release_with(&mut d);
        assert_ne!(waiter.state(), ThreadState::Waiting, "the event readies it");
        assert!(!lock.is_busy(), "and the lock is left free");
        assert!(!signaled(lock), "the signal served the waiter");
        assert!(lock.take(h), "the releasing thread takes it straight back");

        // The waiter runs: the flag is set again, so it waits again.
        run(d, &mut waiter, w);
        assert!(!lock.take(w));
        assert_eq!(lock.wait_for(&mut d, w, NOW), WaitDisposition::Yield);

        lock.release_with(&mut d);
        run(d, &mut waiter, w);
        assert!(lock.take(w), "the woken waiter takes the free lock");
        lock.waiters.fetch_sub(1, Ordering::SeqCst);
        lock.release_with(&mut d);
        assert!(!lock.is_busy());
        assert!(!signaled(lock), "nobody waits: the event is not set");
    }

    /// A release while its waiter is counted but not parked yet leaves the signal on the event:
    /// the waiter takes the free flag without waiting, and the signal lets the next wait through
    /// once, to try the flag again.
    #[test]
    fn a_signal_left_on_the_event_lets_one_wait_through() {
        let mut d = dispatcher();
        let lock = lock();
        let (_first, a) = thread();
        let (_second, b) = thread();
        assert!(lock.take(a));
        lock.waiters.fetch_add(1, Ordering::SeqCst);
        assert!(!lock.take(b));
        lock.release_with(&mut d);
        assert!(signaled(lock), "nobody parked: the signal stays");
        assert!(lock.take(b), "the counted waiter finds the flag clear");
        lock.waiters.fetch_sub(1, Ordering::SeqCst);

        assert!(matches!(contend(d, lock, a), WaitDisposition::Complete(_)));
        assert!(!signaled(lock), "the wait consumed the signal");
        assert!(!lock.take(a), "the flag is still set");
        assert_eq!(lock.wait_for(&mut d, a, NOW), WaitDisposition::Yield);
    }

    /// The holder taking the lock again would wait for itself: refused.
    #[test]
    #[should_panic(expected = "taken again by its owner")]
    fn the_holder_taking_the_lock_again_is_refused() {
        let _d = dispatcher();
        let lock = lock();
        let (_holder, h) = thread();
        assert!(lock.take(h));
        lock.take(h);
    }

    #[test]
    #[should_panic(expected = "nobody holds")]
    fn releasing_a_free_lock_is_a_contract_violation() {
        lock().release_with(&mut dispatcher());
    }

    /// A file object's own event (a wait on its handle waits on it) is a notification event, clear
    /// at the open: a waiter parks on it; a request's completion sets it, readying the waiter, and
    /// it stays set for every later wait until the next request clears it.
    #[test]
    fn a_file_object_s_own_event_is_a_notification_event() {
        let mut d = dispatcher();
        let object = Box::leak(Box::new(FileObject::none()));
        object.init();
        let own = object.completion();
        assert!(matches!(own, WaitableId::Embedded(_)));
        let (mut waiter, w) = thread();
        let wait = |mut d: crate::sched::testkit::Disp, thread| {
            d.wait_for(
                thread,
                own,
                WaitReason::UserRequest,
                WaitMode::User,
                false,
                None,
                NOW,
            )
        };
        assert_eq!(wait(d, w), WaitDisposition::Yield, "clear at the open");
        d.set_event(own, 0);
        run(d, &mut waiter, w);
        assert!(
            matches!(wait(d, w), WaitDisposition::Complete(_)),
            "set: a wait passes"
        );
        assert!(
            matches!(wait(d, w), WaitDisposition::Complete(_)),
            "and it stays set"
        );
        d.reset_event(own);
        assert_eq!(
            wait(d, w),
            WaitDisposition::Yield,
            "cleared by the next request"
        );
    }
}
