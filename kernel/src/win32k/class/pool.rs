//! The class pool: the class records, in slots grown a chunk at a time.

use super::*;
use crate::slots::{Id, LowestFirst, Record, Slots, PAGE};

/// The class-extra bytes a record holds (registrations asking more are refused: the record is
/// fixed-size, where a pool allocation of any size would do).
pub const MAX_CLASS_EXTRA: usize = 512;
/// The longest ANSI class name, in bytes.
pub const MAX_ANSI_NAME: usize = 256;
/// The longest menu name, in UTF-16 units.
pub const MAX_MENU_NAME: usize = 128;
/// The window manager itself as an owner: the desktop's own windows and their thread are its, not
/// any program's. The System process's index ([`crate::ob::SYSTEM_PROCESS_INDEX`]), which no
/// program's process takes.
pub const SYSTEM_OWNER: Owner = crate::ob::SYSTEM_PROCESS_INDEX;

/// The class pool's kind of id.
pub enum ClassTag {}

/// A window class's id: its slot in the class pool and the slot's uniqueness count, which moves
/// on when the class is freed, so a freed class's id names nothing.
pub type ClassId = Id<ClassTag>;

/// The flags a class record carries.
#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub(super) struct Flags {
    /// Registered by the window manager itself (a server-side wndproc).
    pub(super) server_side_proc: bool,
    /// A system class: linked into the system list.
    pub(super) system_class: bool,
    /// Registered with a server class id.
    pub(super) server_class: bool,
    /// The procedure takes the narrow forms of the messages (registered through an A call).
    pub(super) ansi_proc: bool,
    /// The small icon is the synthesized copy of the icon (destroyed and hidden as such).
    pub(super) cached_sm_icon: bool,
    /// A 16-bit class awaiting destroy: skipped by every lookup pass.
    pub(super) wow_defer_destroy: bool,
}

/// A class's menu name: none, an integer id, or a string copied into a fixed-size buffer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[allow(clippy::large_enum_variant)]
pub enum MenuName {
    None,
    Id(u16),
    Text {
        len: u16,
        units: [u16; MAX_MENU_NAME],
    },
}

impl MenuName {
    /// The raw form the caller passes: 0 for none, the id for an integer id, 0 for a string (its
    /// raw form is a pointer; the service answers the old name through its own out argument).
    pub(super) fn raw(self) -> u32 {
        match self {
            MenuName::None => 0,
            MenuName::Id(id) => id as u32,
            MenuName::Text { .. } => 0,
        }
    }
}

/// A window class: the record the class pool holds.
#[derive(Clone, Copy)]
pub struct Class {
    /// The class-name atom (a string atom, or the integer atom given).
    pub(super) atom: Atom,
    /// Whether the atom came from the table (only table atoms are deleted at teardown).
    pub(super) atom_added: bool,
    pub(super) style: u32,
    pub(super) wnd_proc: u32,
    /// The narrow form of a user32 control's procedure, which the windows a narrow caller creates
    /// take (0 for none): see [`Registry::set_narrow_procedure`].
    pub(super) wnd_proc_ansi: u32,
    pub(super) cb_cls_extra: i32,
    pub(super) cb_wnd_extra: i32,
    /// The module (hInstance) the class was registered under, as a value.
    pub(super) module: u32,
    pub(super) icon: Option<CursorId>,
    pub(super) cursor: Option<CursorId>,
    pub(super) icon_sm: Option<CursorId>,
    /// The background brush, as a value (a system color or a GDI handle; never validated here).
    pub(super) background: u32,
    pub(super) menu_name: MenuName,
    /// A string menu name's address in the registering process, as its caller handed it over
    /// (user32's own copy of the name, which GetClassInfo and GetClassLong answer: Windows 2000's
    /// client-side copies); 0 for none or an integer id.
    pub(super) menu_client: u32,
    /// The ANSI copy of the class name, NUL-terminated.
    pub(super) ansi_name: [u8; MAX_ANSI_NAME],
    pub(super) ansi_len: u16,
    /// How many windows of the class exist.
    pub(super) window_count: i32,
    pub(super) flags: Flags,
    /// The class DC, when the class has one (CS_CLASSDC); the GDI seam.
    pub(super) class_dc: Option<u32>,
    /// The desktop the class belongs to.
    pub(super) desktop: u32,
    /// The list link.
    pub(super) next: Option<ClassId>,
    /// The base record (the record itself for a base class; the base for a clone).
    pub(super) base: ClassId,
    /// The head of the clone list (base classes only).
    pub(super) clones: Option<ClassId>,
    /// The class-extra area, zeroed at registration, written by the positive class-data indexes.
    pub(super) extra: [u8; MAX_CLASS_EXTRA],
}

impl Class {
    /// A record holding no class (a pool's fresh record).
    fn empty() -> Self {
        Class {
            atom: 0,
            atom_added: false,
            style: 0,
            wnd_proc: 0,
            wnd_proc_ansi: 0,
            cb_cls_extra: 0,
            cb_wnd_extra: 0,
            module: 0,
            icon: None,
            cursor: None,
            icon_sm: None,
            background: 0,
            menu_name: MenuName::None,
            menu_client: 0,
            ansi_name: [0; MAX_ANSI_NAME],
            ansi_len: 0,
            window_count: 0,
            flags: Flags::default(),
            class_dc: None,
            desktop: 0,
            next: None,
            // No class: a count of 0 is never a live slot's.
            base: Id::new(0, 0),
            clones: None,
            extra: [0; MAX_CLASS_EXTRA],
        }
    }
}

// SAFETY: `write_fresh` writes a whole record.
unsafe impl Record for Class {
    unsafe fn write_fresh(at: *mut Self, _: u32) {
        // SAFETY: the caller's contract.
        unsafe { at.write(Class::empty()) };
    }
}

/// Class records to a chunk: two pages' worth, a slot being its record and 8 bytes.
pub(super) const CLASSES_PER_CHUNK: usize = 2 * PAGE / (core::mem::size_of::<Class>() + 8);

// The records hold no pointer, so the target's size and the host's agree.
const _: () = assert!(Slots::<Class, LowestFirst<ClassTag>, CLASSES_PER_CHUNK>::CHUNK_PAGES == 2);

/// The class pool: the records in slots of the slot pool ([`crate::slots`]), grown a chunk at a
/// time under the window manager's lock and kept at their peak, taken lowest free first as the
/// fixed array was. Every lookup is checked.
pub(super) struct ClassPool {
    pub(super) slots: Slots<Class, LowestFirst<ClassTag>, CLASSES_PER_CHUNK>,
}

impl ClassPool {
    /// A free record for a new class (renewed empty); none when no page is left to grow by.
    pub(super) fn allocate(&mut self) -> Option<ClassId> {
        let (id, record) = self
            .slots
            .allocate_or_grow(0, crate::win32k::pages())
            .ok()?;
        *record = Class::empty();
        Some(id)
    }

    /// Free `id`'s record: its count moves on, so the id resolves to nothing.
    pub(super) fn free(&mut self, id: ClassId) {
        let freed = self.slots.free(id);
        debug_assert!(freed, "a live class id");
    }

    /// The live record `id` names; a freed class's id stops here in every build rather than read
    /// the slot's next class.
    pub(super) fn at(&self, id: ClassId) -> &Class {
        self.slots.get(id).expect("a live class id")
    }

    pub(super) fn at_mut(&mut self, id: ClassId) -> &mut Class {
        self.slots.get_mut(id).expect("a live class id")
    }

    pub(super) fn is_live(&self, id: ClassId) -> bool {
        self.slots.get(id).is_some()
    }

    #[cfg(test)]
    pub(super) fn live(&self) -> u32 {
        self.slots.live()
    }
}

#[cfg(test)]
mod tests {
    use rtl::testing::wide;

    use super::*;
    use crate::win32k::class::testkit::*;

    /// More classes than the old fixed pool's 128, each its own record; unregistered, a class's
    /// id names nothing, and the next class takes the lowest free slot with its count moved on.
    #[test]
    fn the_pool_grows_and_a_freed_id_names_nothing() {
        let registry = registry();
        let wc = wnd_class();
        let names: Vec<_> = (0..200).map(|i| wide(&format!("Many{i}"))).collect();
        for name in &names {
            register(registry, Name::Text(name), &wc, compat40()).unwrap();
        }
        assert_eq!(registry.classes.live(), 200);
        let atoms: Vec<_> = names.iter().map(|n| registry.atoms.find(n)).collect();
        let ids: Vec<_> = atoms
            .iter()
            .map(|&atom| registry.class_ptr(atom, OWNER, MODULE).unwrap())
            .collect();
        for i in [150, 3] {
            registry
                .unregister_class(Name::Text(&names[i]), OWNER, MODULE)
                .unwrap();
            assert!(!registry.classes.is_live(ids[i]));
        }
        register(registry, Name::Text(&wide("Again")), &wc, compat40()).unwrap();
        let atom = registry.atoms.find(&wide("Again"));
        let again = registry.class_ptr(atom, OWNER, MODULE).unwrap();
        assert_eq!((again.index, again.uniq), (ids[3].index, ids[3].uniq + 1));
        assert!(
            !registry.classes.is_live(ids[3]),
            "the old id is not the new class"
        );
        assert!(!registry.classes.is_live(ClassId::new(again.index, 0)));
        assert!(!registry.classes.is_live(ClassId::new(0xFFFE, 1)));
    }
}
