//! Level tokens: the processor's interrupt level as a type, and the kernel state each level owns.
//!
//! # The model
//!
//! A token [`At<L>`] is a zero-sized proof that the processor runs at exactly level `L` (a marker
//! type: [`Passive`], [`Apc`], [`Dispatch`], [`Ide`], [`Mouse`], [`Keyboard`], [`Clock`],
//! [`High`]), held by the code that put it there. It is neither `Copy` nor `Send`, so it cannot be
//! duplicated or carried to another thread. There are two ways to get one. An entry point that the
//! hardware or the kernel runs at a known level makes it: the interrupt dispatch after the claim,
//! the DPC drain after its raise. Or code holding a lower token raises: [`At::raise`] borrows the
//! lower token and returns a guard that derefs to the higher one and lowers when dropped. Raises
//! only go up, which the compiler checks ([`Above`]).
//!
//! State is kept in a [`LevelCell<L, T>`]. [`LevelCell::get`] takes the cell's spin lock and hands
//! out a guard ([`Held`]) that derefs to the value, for as long as it borrows the caller's `At<L>`
//! mutably. That borrow is the whole discipline: while the state is held, the token cannot be used
//! for anything else, so the same cell cannot be held twice, a raise cannot start with the guard
//! alive (its own guard borrows the token too), and a call that takes the token cannot be made
//! with the guard alive. A token of another level opens nothing: access is at exactly the cell's
//! level, never "at or above" it.
//!
//! # Why exact-level access is sound: raise + lock
//!
//! Each processor runs its own levels, and a cell is shared by all of them, so two things exclude
//! the other holders of a cell's value: the level excludes everything on the holder's processor,
//! and the cell's spin lock excludes every other processor. [`raised`] then [`LevelCell::get`] is
//! KeAcquireSpinLock (for a dispatch-level cell; an interrupt's synchronize level for the others):
//! the raise first, then the lock, and the guard frees the lock before the raise's guard lowers.
//!
//! On the holder's processor: code at level L can be interrupted only by an interrupt above L, and
//! an interrupt handler only ever holds tokens for its own level and the levels it raises to,
//! which are above L as well. It cannot get an `At<L>`: the entries refuse to make one when the
//! processor is already at or above their level, and raising never goes down. So while an `At<L>`
//! is held, nothing else running on the processor can hold one, and nothing there can reach the
//! cell's lock while the holder has it (which would spin forever).
//!
//! That needs no thread switch while a cell is held. At the dispatch level and above that holds by
//! construction, because the clock cannot preempt a thread there and code at those levels does not
//! wait. At the passive and APC levels it does not: a tick can end the quantum and the interrupt
//! exit switches to another thread at the same level, which could then make its own token and spin
//! on the lock its own processor holds. So a cell exists only for the levels that implement
//! [`NoPreempt`] (dispatch and above), as a spin lock is only ever held there. The passive and APC
//! tokens still exist: they prove "may block", and they are what code raises from. State at those
//! levels needs a lock that waits, not a level.
//!
//! Across processors: the lock grants the value to one processor at a time, with acquire ordering
//! on the take and release ordering on the free, so the guard is the only reference to the value
//! anywhere, and each holder sees the writes of the one before.
//!
//! Deadlock: one token holds one cell at a time (the guard borrows it), and a held cell's token
//! cannot raise, so a processor takes cell locks only in rising level order, one per level, and an
//! interrupt never takes a cell below its own level. Every processor takes them in the same order,
//! the order of the levels, so no cycle of waiting processors can form: no lock-order table is
//! needed.
//!
//! # Windows 2000's rules
//!
//! This is Windows 2000's IRQL discipline, made static. KeRaiseIrql may not lower, KeLowerIrql
//! restores the caller's saved level (the guard's drop). Data a given IRQL protects is touched
//! only at that IRQL: the DPC queue with interrupts disabled (here [`High`], because interrupt
//! service routines insert), the clock's counters in the clock interrupt ([`Clock`]), the
//! dispatcher database at DISPATCH_LEVEL ([`Dispatch`]). An interrupt service routine never
//! touches dispatch-level data; it queues a DPC, which runs at DISPATCH_LEVEL with the dispatch
//! token. The one exception Windows makes, the clock interrupt reading the timer table's bucket
//! heads unlocked, stays an exception here too, behind its own narrow interface.
//!
//! # The values
//!
//! The types' order is static; their values are partly the HAL's. The architectural levels
//! (passive, APC, dispatch, clock, high) are ntddk.h's constants under every HAL. The device
//! levels ([`Ide`], [`Mouse`], [`Keyboard`]) are the personality's IRQL mapping, which it installs
//! at boot, before interrupts are enabled ([`install`]); the install checks the values rise in the
//! types' order, which every [`Above`] bound relies on. Until then, and in the host tests, the
//! table holds the standard PC's values.
//!
//! # The bridge
//!
//! Code that does not hold tokens yet reaches level state through [`raised`]: it raises to the
//! level, runs a closure with the token, and lowers. It checks at run time what tokens check at
//! compile time: it refuses (panics) when the processor is already at or above the level, which
//! is both the "touching lower state from above" case and the "same cell reached again from inside
//! its own borrow" case.
//!
//! # What the compiler rejects
//!
//! A cell held across a call that takes the same token:
//!
//! ```compile_fail,E0499
//! use f2k_kernel::level::{At, Dispatch, LevelCell};
//! fn switch(_: &mut At<Dispatch>) {}
//! fn misuse(cell: &LevelCell<Dispatch, u32>, dispatch: &mut At<Dispatch>) {
//!     let value = cell.get(dispatch);
//!     switch(dispatch);
//!     *value += 1;
//! }
//! ```
//!
//! A device level's token on dispatch-level state:
//!
//! ```compile_fail,E0308
//! use f2k_kernel::level::{At, Dispatch, Ide, LevelCell};
//! fn misuse(cell: &LevelCell<Dispatch, u32>, ide: &mut At<Ide>) {
//!     *cell.get(ide) += 1;
//! }
//! ```
//!
//! Raising downward:
//!
//! ```compile_fail,E0277
//! use f2k_kernel::level::{At, Clock, Dispatch};
//! fn misuse(clock: &mut At<Clock>) {
//!     let _lowered = clock.raise::<Dispatch>();
//! }
//! ```
//!
//! A cell at a level where the thread can be preempted:
//!
//! ```compile_fail,E0277
//! use f2k_kernel::level::{LevelCell, Passive};
//! static STATE: LevelCell<Passive, u32> = LevelCell::new(0);
//! ```

use core::cell::UnsafeCell;
use core::marker::PhantomData;
use core::mem::MaybeUninit;
use core::ops::{Deref, DerefMut};
use core::sync::atomic::{AtomicU8, Ordering};

use crate::interrupt::irql::{self, Irql, OldIrql};
use crate::pcr::pcr;
use crate::sync::spin::SpinLock;

mod sealed {
    pub trait Sealed {}
}

/// An interrupt level as a type: one of the marker types below, each with its ledger value.
pub trait Level: sealed::Sealed {
    /// The level's entry in the level table.
    const ID: LevelId;
    /// Where the level's value comes from: fixed by the architecture, or the HAL's.
    const SOURCE: Source;

    /// The level's value in the ledger: the architecture's constant, or the entry the HAL
    /// installed ([`install`]) for a device level. The match folds away per level.
    #[inline(always)]
    fn irql() -> Irql
    where
        Self: Sized,
    {
        match Self::SOURCE {
            Source::Fixed(irql) => irql,
            Source::Hal => installed(Self::ID),
        }
    }
}

/// Where a level's IRQL comes from.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Source {
    /// Fixed by the architecture, the same under every HAL (ntddk.h's PASSIVE_LEVEL, APC_LEVEL,
    /// DISPATCH_LEVEL, CLOCK2_LEVEL, HIGH_LEVEL).
    Fixed(Irql),
    /// A device level: the HAL personality's mapping, installed at boot ([`install`]).
    Hal,
}

/// The levels at which a thread cannot be preempted: dispatch and above. Only these have cells.
#[diagnostic::on_unimplemented(
    message = "`{Self}` can be preempted: level cells exist only at Dispatch and above",
    note = "a thread at this level can be switched away from, and another thread at the same level \
            could make its own token; state here needs a lock"
)]
pub trait NoPreempt: Level {}

/// `Self` is a higher level than `L`: a token at `L` may raise to `Self`.
#[diagnostic::on_unimplemented(
    message = "a level token can only raise: `{Self}` is not above `{L}`"
)]
pub trait Above<L: Level>: Level {}

macro_rules! levels {
    ($($(#[$doc:meta])* $name:ident = $source:expr;)*) => {
        $(
            $(#[$doc])*
            pub enum $name {}
            impl sealed::Sealed for $name {}
            impl Level for $name {
                const ID: LevelId = LevelId::$name;
                const SOURCE: Source = $source;
            }
        )*

        /// Each level type by name: its entry in the level table ([`LevelIrqls`]).
        #[derive(Clone, Copy, PartialEq, Eq, Debug)]
        pub enum LevelId {
            $($name),*
        }

        impl LevelId {
            /// Every level, in the order the types rise ([`Above`]): the order the installed
            /// values must keep.
            pub const ORDER: [LevelId; LEVEL_COUNT] = [$(LevelId::$name),*];

            /// Where the level's value comes from.
            pub const fn source(self) -> Source {
                match self {
                    $(LevelId::$name => <$name as Level>::SOURCE),*
                }
            }
        }

        /// How many level types there are.
        pub const LEVEL_COUNT: usize = [$(stringify!($name)),*].len();

        ordered!($($name),*);
    };
}

/// Each listed level is above every one listed before it.
macro_rules! ordered {
    ($low:ident $(, $high:ident)*) => {
        $(impl Above<$low> for $high {})*
        ordered!($($high),*);
    };
    () => {};
}

// In rising order: the order `ordered!` gives the types, and the order the table must keep.
levels! {
    /// Ordinary kernel code and user mode: a thread may block here.
    Passive = Source::Fixed(irql::PASSIVE);
    /// Asynchronous procedure calls are held off; a thread may still be preempted.
    Apc = Source::Fixed(irql::APC);
    /// Deferred procedure calls and the dispatcher: no preemption, no waits.
    Dispatch = Source::Fixed(irql::DISPATCH);
    /// The IDE disk's interrupt.
    Ide = Source::Hal;
    /// The PS/2 mouse's interrupt.
    Mouse = Source::Hal;
    /// The PS/2 keyboard's interrupt.
    Keyboard = Source::Hal;
    /// The interval clock's interrupt.
    Clock = Source::Fixed(irql::CLOCK);
    /// Every interrupt masked.
    High = Source::Fixed(irql::HIGH);
}

/// The IRQL each level type runs at under one HAL personality: the table the HAL fills at boot
/// ([`install`]). The architectural levels are the same under every HAL; the device levels are the
/// personality's (the standard PC's 8259 ranks a line at 27 less its IRQ, the MP HAL by the vector
/// it hands the line).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct LevelIrqls([Irql; LEVEL_COUNT]);

impl LevelIrqls {
    /// The standard PC's (hal.dll, the 8259 pair): the IDE disk on line 14 at 13, the mouse on
    /// line 12 at 15, the keyboard on line 1 at 26.
    pub const STANDARD_PC: LevelIrqls =
        LevelIrqls::with_devices(irql::IDE, irql::MOUSE, irql::KEYBOARD);

    /// The architectural levels at their fixed values, and the device levels at the given ones.
    pub const fn with_devices(ide: Irql, mouse: Irql, keyboard: Irql) -> LevelIrqls {
        let mut irqls = [Irql(0); LEVEL_COUNT];
        let mut index = 0;
        while index < LEVEL_COUNT {
            irqls[index] = match LevelId::ORDER[index].source() {
                Source::Fixed(irql) => irql,
                Source::Hal => Irql(0),
            };
            index += 1;
        }
        irqls[LevelId::Ide as usize] = ide;
        irqls[LevelId::Mouse as usize] = mouse;
        irqls[LevelId::Keyboard as usize] = keyboard;
        LevelIrqls(irqls)
    }

    /// The value for one level.
    pub const fn of(&self, level: LevelId) -> Irql {
        self.0[level as usize]
    }

    /// Whether the table is one the level types can run on: every architectural level at its
    /// fixed value, every device level a device IRQL (above the dispatch level, below the profile
    /// level, as Windows 2000's DIRQLs are), and the values strictly rising in the types' order,
    /// which the compile-time raises ([`Above`]) rely on.
    pub fn check(&self) -> Result<(), &'static str> {
        for level in LevelId::ORDER {
            let irql = self.of(level);
            match level.source() {
                Source::Fixed(fixed) if irql != fixed => {
                    return Err("an architectural level moved");
                }
                Source::Hal if irql <= irql::DISPATCH || irql >= irql::PROFILE => {
                    return Err("a device level outside the device IRQLs");
                }
                _ => {}
            }
        }
        if self.0.windows(2).any(|pair| pair[0] >= pair[1]) {
            return Err("the levels do not rise in the types' order");
        }
        Ok(())
    }
}

/// The installed table, one entry per level type. Starts as the standard PC's, so code that runs
/// before the HAL's install (and every host test) sees today's values. Written only by
/// [`install`], at boot, before interrupts are enabled and before any other processor starts;
/// read on every raise to a device level. Release and Acquire order the boot's write before any
/// other processor's read, whatever publishes that processor's start.
static INSTALLED: [AtomicU8; LEVEL_COUNT] = {
    let mut table = [const { AtomicU8::new(0) }; LEVEL_COUNT];
    let mut index = 0;
    while index < LEVEL_COUNT {
        table[index] = AtomicU8::new(LevelIrqls::STANDARD_PC.0[index].0);
        index += 1;
    }
    table
};

/// The installed value of one level.
#[inline(always)]
fn installed(level: LevelId) -> Irql {
    Irql(INSTALLED[level as usize].load(Ordering::Acquire))
}

/// Install the HAL personality's level table (its IRQL mapping): at boot, before interrupts are
/// enabled and before any other processor starts, so no raise or claim ever sees the table change.
///
/// # Panics
///
/// The table fails [`LevelIrqls::check`]: the boot's assertion of the levels' order.
pub fn install(irqls: LevelIrqls) {
    if let Err(problem) = irqls.check() {
        panic!("the HAL's level table: {problem}");
    }
    for (entry, irql) in INSTALLED.iter().zip(irqls.0) {
        entry.store(irql.0, Ordering::Release);
    }
}

impl NoPreempt for Dispatch {}
impl NoPreempt for Ide {}
impl NoPreempt for Mouse {}
impl NoPreempt for Keyboard {}
impl NoPreempt for Clock {}
impl NoPreempt for High {}

/// The proof that the processor runs at exactly level `L`, held by the code that put it there.
///
/// Zero-sized. Not `Copy`, so it is lent rather than duplicated; not `Send` or `Sync` (the raw
/// pointer in its marker), so it stays with the execution that made it.
pub struct At<L: Level> {
    _level: PhantomData<*mut L>,
}

impl<L: Level> At<L> {
    /// Make the token at an entry point that has just put the processor at exactly `L`.
    ///
    /// # Safety
    ///
    /// Only at such an entry: the interrupt dispatch once the claim has raised to the object's
    /// level, the dispatch-level work's entry ([`dispatch_entry`]) and [`raised`] once they have
    /// raised from below. The ledger must read `L`, it must have been below `L` before
    /// the entry's own raise (so no other token for `L` is live on the processor), and the token
    /// must be dropped before the entry lowers.
    ///
    /// The passive level is the exception, because nothing is exclusive there (no cell exists at
    /// it): its entries are where a thread starts running kernel code at the passive level, the
    /// system-call entry and, once they need one, a thread's startup and the boot. Every thread may
    /// hold its own passive token; the ledger must read the passive level, and the token must stay
    /// on the thread that made it.
    #[inline]
    pub(crate) unsafe fn enter() -> Self {
        At {
            _level: PhantomData,
        }
    }

    /// Raise to `M`, a higher level. The guard derefs to the `M` token and lowers back to `L` when
    /// dropped; until then it borrows this token, so nothing at `L` can run meanwhile.
    #[inline]
    pub fn raise<M: Above<L>>(&mut self) -> Raised<'_, L, M> {
        let previous = pcr().raise(M::irql());
        debug_assert_eq!(previous.level(), L::irql(), "a token outlived its level");
        // SAFETY: the processor was at exactly `L` (this token) and the raise just put it at `M`,
        // above `L`, so no other token for `M` is live; the guard drops the token as it lowers.
        let at = unsafe { At::enter() };
        Raised {
            at,
            previous,
            _lower: PhantomData,
        }
    }
}

/// A raise from `L` to `M`: derefs to the `M` token, lowers back to `L` when dropped.
pub struct Raised<'a, L: Level, M: Level> {
    at: At<M>,
    /// What the raise found: `L`, and the interrupt flag the lower puts back.
    previous: OldIrql,
    _lower: PhantomData<&'a mut At<L>>,
}

impl<L: Level, M: Level> Deref for Raised<'_, L, M> {
    type Target = At<M>;

    #[inline]
    fn deref(&self) -> &At<M> {
        &self.at
    }
}

impl<L: Level, M: Level> DerefMut for Raised<'_, L, M> {
    #[inline]
    fn deref_mut(&mut self) -> &mut At<M> {
        &mut self.at
    }
}

impl<L: Level, M: Level> Raised<'_, L, M> {
    /// Lower back to `L` for `f`, with an `L` token standing in for the one the raise borrowed,
    /// then raise to `M` again. The guard, and its `M` token, are borrowed meanwhile, so nothing at
    /// `M` runs inside `f`.
    #[cfg_attr(not(test), allow(dead_code))] // Until a send calls back to user mode.
    pub fn lowered<R>(&mut self, f: impl FnOnce(&mut At<L>) -> R) -> R {
        pcr().lower(self.previous);
        // SAFETY: the processor is back at exactly `L`, as the raise found it; the `L` token the
        // raise borrowed stays borrowed by this guard, so this one is the only one usable, and it
        // is dropped before the raise below.
        let mut at = unsafe { At::<L>::enter() };
        let result = f(&mut at);
        self.previous = pcr().raise(M::irql());
        debug_assert_eq!(
            self.previous.level(),
            L::irql(),
            "a token outlived its level"
        );
        result
    }
}

impl<L: Level, M: Level> Drop for Raised<'_, L, M> {
    #[inline]
    fn drop(&mut self) {
        pcr().lower(self.previous);
    }
}

/// The bridge for code that holds no token yet: raise to `L`, run `f` with the `L` token, lower.
///
/// # Panics
///
/// The processor is already at or above `L`: either lower code reaching up-level state from above,
/// or `f` (or something it calls) reaching state at `L` again from inside its own borrow.
pub fn raised<L: Level, R>(f: impl FnOnce(&mut At<L>) -> R) -> R {
    let Some(previous) = pcr().raise_from_below(L::irql()) else {
        panic!("a level bridge entered at or above its level");
    };
    let _lower = Lower(previous);
    // SAFETY: an entry: `raise_from_below` found the ledger below `L` and raised it there, with
    // interrupts masked across the test and the raise; the token is dropped before `_lower`
    // lowers.
    let mut at = unsafe { At::enter() };
    f(&mut at)
}

/// [`raised`] for an interrupt's entry before its claim (the performance trace's sample): the
/// lower runs none of the dispatch-level work [`crate::pcr::Pcr::lower`] runs on the way down,
/// which belongs after the interrupt's service, at its exit.
///
/// # Panics
///
/// As [`raised`].
#[cfg(feature = "perf-trace")]
pub(crate) fn raised_in_entry<L: Level, R>(f: impl FnOnce(&mut At<L>) -> R) -> R {
    let Some(previous) = pcr().raise_from_below(L::irql()) else {
        panic!("a level bridge entered at or above its level");
    };
    let result = {
        // SAFETY: an entry: as in `raised`; the token dies with this block, before the lower.
        let mut at = unsafe { At::enter() };
        f(&mut at)
    };
    pcr().lower_only(previous);
    result
}

/// The entry of the dispatch-level work a lower below the dispatch level owes (Windows 2000's
/// DISPATCH software interrupt: the DPC drain and the dispatch decision): raise to the dispatch
/// level when the processor is below it, run `f` with the token, and lower without running that
/// work again, since `f` is it. None, with nothing run, at or above the dispatch level.
pub(crate) fn dispatch_entry<R>(f: impl FnOnce(&mut At<Dispatch>) -> R) -> Option<R> {
    let previous = pcr().raise_from_below(Dispatch::irql())?;
    let result = {
        // SAFETY: an entry: `raise_from_below` found the ledger below the dispatch level and raised
        // it there, with interrupts masked across the test and the raise; the token dies with this
        // block, before the lower.
        let mut at = unsafe { At::enter() };
        f(&mut at)
    };
    pcr().lower_only(previous);
    Some(result)
}

/// Lowers the ledger back to what the bridge's raise found when dropped: the bridge's half of a
/// raise.
struct Lower(OldIrql);

impl Drop for Lower {
    #[inline]
    fn drop(&mut self) {
        pcr().lower(self.0);
    }
}

/// State that belongs to level `L`: reached only with the `L` token, under the cell's spin lock.
///
/// A cell holds its value from the start ([`LevelCell::new`]), or builds it in place at the first
/// borrow ([`LevelCell::in_place`]): the shape for state too large to pass through a stack by
/// value, as a constructor's return would (the dispatcher database).
pub struct LevelCell<L: NoPreempt, T> {
    /// Taken by [`LevelCell::get`] at the cell's level, freed by its guard: the cell's KSPIN_LOCK
    /// (for [`crate::sched::DISPATCHER`], KiDispatcherLock).
    lock: SpinLock,
    value: UnsafeCell<MaybeUninit<T>>,
    /// What builds the value at the first borrow; none once it is built (from the start, for a
    /// cell made with its value). Reached only under the lock, as the value is.
    build: UnsafeCell<Option<unsafe fn(*mut T)>>,
    _level: PhantomData<L>,
}

// SAFETY: the value and the build slot are reached only through `get`'s guard (or `get_mut`'s
// exclusive borrow). The guard holds the cell's spin lock, which grants it to one processor at a
// time; on that processor the `At<L>` it borrows is the only live one (see the module's model) and
// the guard lives no longer than that borrow, so no two references to the value are ever alive at
// once, whichever processor or thread makes them. `T: Send`, as for any lock: the value is reached
// from whichever processor holds it.
unsafe impl<L: NoPreempt, T: Send> Sync for LevelCell<L, T> {}

impl<L: NoPreempt, T> LevelCell<L, T> {
    /// A cell holding `value`.
    pub const fn new(value: T) -> Self {
        LevelCell {
            lock: SpinLock::new(),
            value: UnsafeCell::new(MaybeUninit::new(value)),
            build: UnsafeCell::new(None),
            _level: PhantomData,
        }
    }

    /// A cell whose value `build` writes in place at the first borrow, at the value's final
    /// address.
    ///
    /// # Safety
    ///
    /// `build`, handed a pointer valid for writes and aligned for a `T`, leaves a valid `T` there,
    /// and does not reach this cell itself (it runs inside the first borrow, under the lock).
    pub const unsafe fn in_place(build: unsafe fn(*mut T)) -> Self {
        LevelCell {
            lock: SpinLock::new(),
            value: UnsafeCell::new(MaybeUninit::uninit()),
            build: UnsafeCell::new(Some(build)),
            _level: PhantomData,
        }
    }

    /// The value, for as long as the token is lent: takes the cell's spin lock at the token's level
    /// (KeAcquireSpinLockAtDpcLevel), which the guard frees when dropped.
    ///
    /// # Panics
    ///
    /// The running processor holds the lock already: never, by the token discipline.
    #[inline]
    pub fn get<'a>(&'a self, at: &'a mut At<L>) -> Held<'a, L, T> {
        self.lock.acquire_at_dpc_level_raw();
        // SAFETY: the lock is held by this processor, whose one live `At<L>` is lent for `'a` (see
        // the `Sync` impl), so this is the only reference to the build slot. A cell with no build
        // pending holds a value (`new`'s, or an earlier build's); one with a build pending gets
        // its value here, from the build `in_place`'s caller vouched for, before it is read.
        let build = unsafe { &mut *self.build.get() };
        if let Some(write) = *build {
            // SAFETY: the build `in_place`'s caller vouched for, on the cell's own storage (a
            // `MaybeUninit<T>` is laid out as a `T`), reached by no one else under the lock.
            unsafe { write(self.value.get().cast::<T>()) };
            *build = None;
        }
        Held { cell: self, at }
    }

    /// Free the lock a guard handed over across a context switch ([`Held::hand_over`]): the
    /// resumed thread's half of the handover (KiUnlockDispatcherDatabase after SwapContext). The
    /// lock word names the processor, not the thread, so the thread the switch resumed frees what
    /// the thread it switched from took.
    ///
    /// # Safety
    ///
    /// The running processor holds the lock through a handed-over guard, and runs at the cell's
    /// level (no token is needed to prove it: a fresh thread has none yet).
    #[inline]
    pub(crate) unsafe fn free_handed_over(&self) {
        debug_assert!(
            self.lock.is_held_here(),
            "a handed-over lock is held by the processor freeing it"
        );
        // SAFETY: the caller's contract; the guard that took it reaches nothing any more.
        unsafe { self.lock.release_from_dpc_level_raw() };
    }

    /// The value, through exclusive ownership of the cell (no token needed).
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn get_mut(&mut self) -> &mut T {
        let value = self.value.get_mut();
        let build = self.build.get_mut();
        if let Some(write) = *build {
            // SAFETY: the build `in_place`'s caller vouched for, on the cell's own storage.
            unsafe { write(value.as_mut_ptr()) };
            *build = None;
        }
        // SAFETY: built just above, or holding its value from the start.
        unsafe { value.assume_init_mut() }
    }

    /// A boxed cell built in place: how a host test makes a large one without passing it through
    /// its stack.
    ///
    /// # Safety
    ///
    /// As [`LevelCell::in_place`].
    #[cfg(not(target_arch = "x86"))]
    pub unsafe fn boxed_in_place(build: unsafe fn(*mut T)) -> std::boxed::Box<Self> {
        let mut cell = std::boxed::Box::<Self>::new_uninit();
        let at = cell.as_mut_ptr();
        // SAFETY: the box's storage is valid for writes and aligned. The value stays uninitialized
        // (a `MaybeUninit`, valid so) with its build pending, the lock is written free, and the
        // marker takes no bytes, so the cell is whole once the two are written.
        unsafe { crate::sync::field::field_ptr!(at, Self, lock).write(SpinLock::new()) };
        let pending = UnsafeCell::new(Some(build));
        // SAFETY: as above.
        unsafe { crate::sync::field::field_ptr!(at, Self, build).write(pending) };
        // SAFETY: as above: both written.
        unsafe { cell.assume_init() }
    }

    /// The value's address, built if it was not yet: for a host test's rig, which reaches the
    /// value beside the code under test, one reference at a time by its own discipline.
    #[cfg(test)]
    pub(crate) fn as_ptr(&self) -> *mut T {
        // Built through a borrow, then named from the cell itself: a pointer derived from no
        // `&mut`, so the rig's later references (and the code's own borrows) do not invalidate it.
        raised::<L, _>(|at| {
            // The build only: the guard frees the lock at once, and the rig reaches the value
            // by its own discipline (this fn's note), so the immediate drop is the intent.
            drop(self.get(at));
        });
        self.value.get().cast::<T>()
    }
}

/// A held [`LevelCell`]: derefs to its value, and frees the cell's lock when dropped
/// (KeReleaseSpinLockFromDpcLevel). Borrows the token it was taken with, so it stays on its
/// processor (not `Send`) and nothing else at the level runs while it lives.
#[must_use = "dropping the guard frees the cell at once"]
pub struct Held<'a, L: NoPreempt, T> {
    cell: &'a LevelCell<L, T>,
    at: &'a mut At<L>,
}

impl<'a, L: NoPreempt, T> Held<'a, L, T> {
    /// Free the cell's lock now and hand back the token the guard borrowed: for a call that takes
    /// the token right after (a switch, another cell at the level).
    #[inline]
    pub fn release(self) -> &'a mut At<L> {
        let this = core::mem::ManuallyDrop::new(self);
        // SAFETY: `get` took the lock on this processor and no reference the guard handed out
        // outlives it (they borrow the guard, consumed here). The token's borrow is moved out of
        // the guard, which is not dropped, so it is the only copy.
        unsafe { this.cell.lock.release_from_dpc_level_raw() };
        // SAFETY: as above: the guard is never dropped, so the moved-out borrow is the only copy.
        unsafe { (&raw const this.at).read() }
    }

    /// End the guard with the cell's lock still held, and hand back the token: the context
    /// switch's half of the lock's handover. Windows 2000's SwapContext runs holding
    /// KiDispatcherLock, and the thread it resumes frees it ([`LevelCell::free_handed_over`]).
    ///
    /// # Safety
    ///
    /// The lock is freed on this processor, at the cell's level, by
    /// [`LevelCell::free_handed_over`], before the cell is taken again there; nothing reaches the
    /// value on the strength of this guard after the call.
    #[inline]
    pub(crate) unsafe fn hand_over(self) -> &'a mut At<L> {
        let this = core::mem::ManuallyDrop::new(self);
        // SAFETY: as in `release`: the token's borrow is moved out of a guard that is not dropped.
        unsafe { (&raw const this.at).read() }
    }
}

impl<L: NoPreempt, T> Deref for Held<'_, L, T> {
    type Target = T;

    #[inline]
    fn deref(&self) -> &T {
        // SAFETY: the guard holds the cell's lock with its token (see `get`), and `get` left the
        // value built; the reference lives no longer than the guard.
        unsafe { &*self.cell.value.get().cast::<T>() }
    }
}

impl<L: NoPreempt, T> DerefMut for Held<'_, L, T> {
    #[inline]
    fn deref_mut(&mut self) -> &mut T {
        // SAFETY: as in `deref`, and the guard is borrowed mutably for the reference's life.
        unsafe { &mut *self.cell.value.get().cast::<T>() }
    }
}

impl<L: NoPreempt, T> Drop for Held<'_, L, T> {
    #[inline]
    fn drop(&mut self) {
        // SAFETY: `get` took the lock on this processor (the guard cannot leave it), and no
        // reference the guard handed out outlives it.
        unsafe { self.cell.lock.release_from_dpc_level_raw() };
    }
}

impl<L: NoPreempt, T> Drop for LevelCell<L, T> {
    fn drop(&mut self) {
        if self.build.get_mut().is_none() {
            // SAFETY: no build pending, so the cell holds a value; it is dropped once, here.
            unsafe { self.value.get_mut().assume_init_drop() };
        }
    }
}

/// A passive token for a host test, which runs on a processor of its own, at the passive level.
#[cfg(test)]
pub(crate) fn passive_for_test() -> At<Passive> {
    assert_eq!(
        pcr().current(),
        irql::PASSIVE,
        "a passive token made above the passive level"
    );
    // SAFETY: a passive entry (see `At::enter`): the test's processor is at the passive level, and
    // the token stays on the test's thread (it is neither `Send` nor `Sync`).
    unsafe { At::enter() }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The marker values are the ledger's, in its order: the standard PC's table, the one
    /// installed until the HAL installs its own (and the one it installs on the standard PC).
    #[test]
    fn markers_carry_the_ledger_values() {
        assert_eq!(Passive::irql(), irql::PASSIVE);
        assert_eq!(Apc::irql(), irql::APC);
        assert_eq!(Dispatch::irql(), irql::DISPATCH);
        assert_eq!(Ide::irql(), irql::IDE);
        assert_eq!(Mouse::irql(), irql::MOUSE);
        assert_eq!(Keyboard::irql(), irql::KEYBOARD);
        assert_eq!(Clock::irql(), irql::CLOCK);
        assert_eq!(High::irql(), irql::HIGH);
        for level in LevelId::ORDER {
            assert_eq!(installed(level), LevelIrqls::STANDARD_PC.of(level));
        }
    }

    /// Installing the standard PC's table changes nothing (the boot's install on QEMU).
    #[test]
    fn installing_the_standard_pc_table_keeps_every_value() {
        install(LevelIrqls::STANDARD_PC);
        assert_eq!(Ide::irql(), irql::IDE);
        assert_eq!(Keyboard::irql(), irql::KEYBOARD);
    }

    /// The table's check: the standard PC's passes; a device level out of the device IRQLs, two
    /// device levels out of the types' order, or an architectural level moved each fail.
    #[test]
    fn the_level_table_keeps_the_types_order() {
        assert_eq!(LevelIrqls::STANDARD_PC.check(), Ok(()));
        // Another personality's device levels, still in order, pass.
        assert_eq!(
            LevelIrqls::with_devices(Irql(4), Irql(6), Irql(9)).check(),
            Ok(())
        );
        // The disk above the keyboard breaks the order `Above` was written for.
        assert!(LevelIrqls::with_devices(Irql(20), Irql(15), Irql(10))
            .check()
            .is_err());
        assert!(LevelIrqls::with_devices(Irql(10), Irql(10), Irql(12))
            .check()
            .is_err());
        // Device levels at the dispatch level or at the profile level are no DIRQLs.
        assert!(LevelIrqls::with_devices(irql::DISPATCH, Irql(8), Irql(10))
            .check()
            .is_err());
        assert!(LevelIrqls::with_devices(Irql(10), Irql(12), irql::PROFILE)
            .check()
            .is_err());
        // An architectural level is the same under every HAL.
        let mut moved = LevelIrqls::STANDARD_PC;
        moved.0[LevelId::Clock as usize] = Irql(27);
        assert_eq!(moved.check(), Err("an architectural level moved"));
    }

    /// A table out of order is refused at install: the boot's assertion.
    #[test]
    #[should_panic(expected = "the HAL's level table")]
    fn an_unordered_table_is_refused_at_install() {
        install(LevelIrqls::with_devices(Irql(20), Irql(15), Irql(10)));
    }

    /// The ids follow the types' declaration, so an id's discriminant is its place in the table.
    #[test]
    fn ids_index_the_table_in_order() {
        for (index, level) in LevelId::ORDER.iter().enumerate() {
            assert_eq!(*level as usize, index);
        }
        assert_eq!(LEVEL_COUNT, 8);
    }

    /// The token takes no space, and the guard only what its raise found.
    #[test]
    fn tokens_are_zero_sized() {
        assert_eq!(core::mem::size_of::<At<Dispatch>>(), 0);
        assert_eq!(
            core::mem::size_of::<Raised<'static, Dispatch, High>>(),
            core::mem::size_of::<OldIrql>()
        );
    }

    /// Raises nest and unwind: each guard puts the ledger at its level and back at the one below
    /// when dropped, and the transitions balance.
    #[test]
    fn raises_nest_and_lower_in_order() {
        raised::<Dispatch, _>(|dispatch| {
            assert_eq!(pcr().current(), irql::DISPATCH);
            {
                let mut clock = dispatch.raise::<Clock>();
                assert_eq!(pcr().current(), irql::CLOCK);
                {
                    let _high = clock.raise::<High>();
                    assert_eq!(pcr().current(), irql::HIGH);
                    assert!(!pcr().interrupts_enabled(), "high masks");
                }
                assert_eq!(pcr().current(), irql::CLOCK);
                assert!(!pcr().interrupts_enabled(), "the clock level masks");
            }
            assert_eq!(pcr().current(), irql::DISPATCH);
            assert!(pcr().interrupts_enabled(), "dispatch runs enabled");
        });
        assert_eq!(pcr().current(), irql::PASSIVE);
        assert_eq!(pcr().audit(), Ok(()));
    }

    /// The bridge refuses to run at or above its level: the level it would hand a token for is
    /// already someone else's.
    #[test]
    fn the_bridge_refuses_from_above() {
        let refused = std::panic::catch_unwind(|| {
            raised::<Dispatch, _>(|dispatch| {
                let _clock = dispatch.raise::<Clock>();
                raised::<Dispatch, _>(|_| ());
            })
        });
        assert!(refused.is_err());
    }

    /// The bridge refuses its own level too: a cell reached again from inside its borrow.
    #[test]
    fn the_bridge_refuses_its_own_level() {
        let refused = std::panic::catch_unwind(|| {
            raised::<High, _>(|_| raised::<High, _>(|_| ()));
        });
        assert!(refused.is_err());
    }

    /// A cell's value is reached with its level's token, and what is changed stays changed.
    #[test]
    fn a_cell_is_reached_with_its_token() {
        let cell: LevelCell<Dispatch, u32> = LevelCell::new(1);
        raised::<Dispatch, _>(|dispatch| *cell.get(dispatch) += 1);
        raised::<Dispatch, _>(|dispatch| assert_eq!(*cell.get(dispatch), 2));

        // A raise's guard reaches cells at its own level.
        let high_cell: LevelCell<High, u32> = LevelCell::new(5);
        raised::<Dispatch, _>(|dispatch| {
            let mut high = dispatch.raise::<High>();
            *high_cell.get(&mut high) *= 2;
        });
        let mut high_cell = high_cell;
        assert_eq!(*high_cell.get_mut(), 10);
    }

    /// The guard holds the cell's lock on its processor, and its drop frees it.
    #[test]
    fn the_guard_holds_the_cells_lock() {
        let cell: LevelCell<Dispatch, u32> = LevelCell::new(0);
        raised::<Dispatch, _>(|dispatch| {
            let held = cell.get(dispatch);
            assert!(cell.lock.is_held_here(), "the guard holds the lock");
            drop(held);
            assert!(!cell.lock.is_held(), "the drop frees it");
            let dispatch = cell.get(dispatch).release();
            assert!(!cell.lock.is_held(), "the release frees it");
            *cell.get(dispatch) += 1;
        });
    }

    /// A guard handed over keeps the lock held past its end, and the free that follows (the
    /// resumed thread's, after a switch) releases it for the next take.
    #[test]
    fn a_handed_over_lock_stays_held_until_freed() {
        let cell: LevelCell<Dispatch, u32> = LevelCell::new(0);
        raised::<Dispatch, _>(|dispatch| {
            let mut held = cell.get(dispatch);
            *held += 1;
            // SAFETY: freed below, on this processor, at the cell's level, before the next take.
            let dispatch = unsafe { held.hand_over() };
            assert!(cell.lock.is_held_here(), "the handover keeps the lock");
            // SAFETY: held through the guard handed over above, at the dispatch level.
            unsafe { cell.free_handed_over() };
            assert!(!cell.lock.is_held(), "the free releases it");
            assert_eq!(*cell.get(dispatch), 1);
        });
    }

    /// Processors (host threads) holding the same cell in turn exclude each other: a plain read,
    /// a window, and a write lose no update; raise + lock, as KeAcquireSpinLock.
    #[test]
    fn processors_holding_a_cell_exclude_each_other() {
        const PROCESSORS: usize = if cfg!(miri) { 3 } else { 8 };
        const TAKES: u64 = if cfg!(miri) { 50 } else { 20_000 };
        static CELL: LevelCell<Dispatch, u64> = LevelCell::new(0);
        let threads: std::vec::Vec<_> = (0..PROCESSORS)
            .map(|_| {
                std::thread::spawn(|| {
                    for _ in 0..TAKES {
                        raised::<Dispatch, _>(|dispatch| {
                            let mut held = CELL.get(dispatch);
                            let seen = core::hint::black_box(*held);
                            core::hint::spin_loop();
                            *held = seen + 1;
                        });
                    }
                    assert_eq!(pcr().current(), irql::PASSIVE, "each processor lowers back");
                })
            })
            .collect();
        for thread in threads {
            thread.join().expect("a processor panicked");
        }
        let total = raised::<Dispatch, _>(|dispatch| *CELL.get(dispatch));
        assert_eq!(total, PROCESSORS as u64 * TAKES);
    }

    /// A cell built in place gets its value at its first borrow, once, and keeps it.
    #[test]
    fn a_cell_built_in_place_is_built_at_its_first_borrow() {
        std::thread_local! {
            static BUILDS: core::cell::Cell<u32> = const { core::cell::Cell::new(0) };
        }
        /// Writes 40 at the cell's storage, counting the builds.
        unsafe fn build(at: *mut u64) {
            BUILDS.with(|builds| builds.set(builds.get() + 1));
            // SAFETY: the cell hands its own storage, valid for writes and aligned.
            unsafe { at.write(40) };
        }
        // SAFETY: `build` writes a whole value at the address it is handed, and reaches no cell.
        let cell: LevelCell<Dispatch, u64> = unsafe { LevelCell::in_place(build) };
        assert_eq!(BUILDS.with(|builds| builds.get()), 0, "nothing built yet");
        raised::<Dispatch, _>(|dispatch| *cell.get(dispatch) += 2);
        raised::<Dispatch, _>(|dispatch| assert_eq!(*cell.get(dispatch), 42));
        assert_eq!(BUILDS.with(|builds| builds.get()), 1, "built once");

        // SAFETY: as above.
        let boxed = unsafe { LevelCell::<Dispatch, u64>::boxed_in_place(build) };
        raised::<Dispatch, _>(|dispatch| assert_eq!(*boxed.get(dispatch), 40));
    }
}
