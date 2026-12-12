// Not yet wired into a caller; consumed as the slices land.
#![allow(dead_code)]
//! The object namespace: one tree of object directories from the root `\`, as Windows 2000's
//! object manager keeps it.
//!
//! The kernel makes the root, `\ObjectTypes` (a type object per kind the object manager names, as
//! ObInitSystem and each executive component's initialization make theirs), then `\??`, the
//! devices, `\Driver`, `\FileSystem`, their links and `\BaseNamedObjects`
//! ([`super::links::STEPS`]), all permanent, at the namespace's first need. Programs make
//! directories of their own (NtCreateDirectoryObject), and every named object is a name in one
//! directory, bound to it by [`Directory::bind_in`] (see the names' notes: a name holds its
//! directory).
//!
//! A path resolves from the root, or from a directory a RootDirectory handle names, component
//! by component ([`Directory::parse`], ObpLookupObjectName's walk): each component but the last
//! must name a directory, the last names the object or the place a create puts it. Everything
//! happens in one hold of the directory's lock, so a create's look-up, its creation and its name's
//! binding are one step, and nothing in the walk outlives the hold. A symbolic link on the way
//! sends the walk back to the root at its target, and a device ends it ([`super::links`]).
//!
//! Permanence (OBJ_PERMANENT, NtMakeTemporaryObject) is the header's flag ([`Counts`]): a
//! permanent object keeps its name past its last handle, its name's reference keeping it.

use rtl::array_vec::ArrayVec;

use super::links::{splice, Lookup, DOS_DEVICES, MAX_REPARSE, NAMED_OBJECTS, STEPS};
use super::*;
use crate::status::*;

/// The namespace's own objects, made at its first need ([`Directory::namespace`]); each step
/// made once, so a refused one is taken up again by the next need.
#[derive(Clone, Copy)]
pub(super) struct Namespace {
    pub(super) root: Option<ObjectId>,
    pub(super) object_types: Option<ObjectId>,
    /// How many of [`TYPES`] have their type object.
    types: usize,
    /// How many of [`STEPS`] are made, and what each made.
    pub(super) steps: usize,
    pub(super) made: [Option<ObjectId>; STEPS.len()],
}

impl Namespace {
    pub(super) const NONE: Namespace = Namespace {
        root: None,
        object_types: None,
        types: 0,
        steps: 0,
        made: [None; STEPS.len()],
    };

    /// `\BaseNamedObjects`, once made.
    pub(super) fn named_objects(&self) -> Option<ObjectId> {
        self.made[NAMED_OBJECTS]
    }

    /// Everything made: the directories the kernel names.
    fn well_known(&self) -> Option<WellKnown> {
        if self.types != TYPES.len() || self.steps != STEPS.len() {
            return None;
        }
        Some(WellKnown {
            root: self.root?,
            object_types: self.object_types?,
            named_objects: self.made[NAMED_OBJECTS]?,
            dos_devices: self.made[DOS_DEVICES]?,
        })
    }
}

/// The namespace's directories the kernel names, made.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct WellKnown {
    pub root: ObjectId,
    pub object_types: ObjectId,
    pub named_objects: ObjectId,
    /// `\??`, the DOS devices' directory.
    pub dos_devices: ObjectId,
}

/// The kinds that have a type object in `\ObjectTypes`, in the order Windows 2000 makes theirs
/// (the object manager's, then the security reference monitor's, the process manager's, the
/// executive's, the memory manager's, the configuration manager's, LPC's and the I/O manager's).
/// win32k's GDI objects are no object manager types.
pub const TYPES: [ObjectType; 19] = [
    ObjectType::Type,
    ObjectType::Directory,
    ObjectType::SymbolicLink,
    ObjectType::Token,
    ObjectType::Process,
    ObjectType::Thread,
    ObjectType::Event,
    ObjectType::Mutex,
    ObjectType::Semaphore,
    ObjectType::Timer,
    ObjectType::WindowStation,
    ObjectType::Desktop,
    ObjectType::Section,
    ObjectType::Key,
    ObjectType::Port,
    ObjectType::WaitablePort,
    ObjectType::Device,
    ObjectType::Driver,
    ObjectType::File,
];

/// A type object's body: the kind it is the type of.
#[derive(Clone, Copy)]
pub struct TypeObject {
    #[cfg_attr(not(test), allow(dead_code))]
    pub kind: ObjectType,
}

impl TypeObject {
    /// A record holding no type (a pool's fresh record).
    pub const fn none() -> Self {
        TypeObject {
            kind: ObjectType::Type,
        }
    }
}

/// Where a path resolved: the object it names, the directory its last component would be made in
/// (the component starts at `start` in the path), or the device it ends at.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Parsed {
    Found(ObjectId),
    Missing {
        parent: ObjectId,
        start: usize,
    },
    /// A device, and where the rest of the path (empty, or from a separator) starts.
    Device {
        device: ObjectId,
        rest: usize,
    },
}

/// The path separator.
const SEPARATOR: u16 = b'\\' as u16;

/// The units of an ASCII name.
fn ascii(name: &str, out: &mut [u16; 32]) -> usize {
    rtl::cstr::ascii_into(out, name.as_bytes())
}

impl Directory {
    /// A fresh, empty object directory, holding its creator's reference; none when no page is
    /// left for its record.
    pub fn create_directory(&mut self) -> Option<ObjectId> {
        self.insert(DirectoryObject::empty())
    }

    /// The namespace's own objects, made at the first need: none when a page is wanting (what
    /// was made stays, for the next need). A create's pending descriptor is the caller's: it is
    /// kept aside meanwhile, so none of these takes it.
    pub fn namespace(&mut self) -> Option<WellKnown> {
        if let Some(made) = self.namespace.well_known() {
            return Some(made);
        }
        let pending = security::take_pending();
        let made = self.make_namespace();
        security::set_pending(pending);
        made
    }

    fn make_namespace(&mut self) -> Option<WellKnown> {
        let root = match self.namespace.root {
            Some(root) => root,
            None => {
                let root = self.create_directory()?;
                self.header(root)?.set_permanent(true);
                self.namespace.root = Some(root);
                root
            }
        };
        let mut units = [0u16; 32];
        let object_types = match self.namespace.object_types {
            Some(directory) => directory,
            None => {
                let count = ascii("ObjectTypes", &mut units);
                let directory = self.permanent_directory(root, &units[..count])?;
                self.namespace.object_types = Some(directory);
                directory
            }
        };
        while let Some(&kind) = TYPES.get(self.namespace.types) {
            let id = self.insert(TypeObject { kind })?;
            let count = ascii(crate::nt::object::type_name(kind), &mut units);
            if self.bind_in(object_types, &units[..count], id).is_err() {
                let _ = self.dereference(id);
                return None;
            }
            self.header(id)?.set_permanent(true);
            self.namespace.types += 1;
        }
        self.make_steps(root)?;
        self.namespace.well_known()
    }

    /// A permanent directory named `name` in `parent`, its creator's reference its name's.
    fn permanent_directory(&mut self, parent: ObjectId, name: &[u16]) -> Option<ObjectId> {
        let id = self.create_directory()?;
        if self.bind_in(parent, name, id).is_err() {
            let _ = self.dereference(id);
            return None;
        }
        self.header(id)?.set_permanent(true);
        Some(id)
    }

    /// `\BaseNamedObjects`, the named objects' directory (made with the namespace).
    #[cfg(test)]
    pub fn named_objects(&mut self) -> Option<ObjectId> {
        self.namespace().map(|namespace| namespace.named_objects)
    }

    /// Resolve `path` from the root (`start` none: the path must begin with a separator), or from
    /// the directory `start` (the path must not), ObpLookupObjectName's walk: each component but
    /// the last names a directory, compared without regard to case (a directory's type is a
    /// case-insensitive one); the last compares as `lookup` says. An empty path from a directory,
    /// and the lone separator, name the directory itself.
    ///
    /// A symbolic link met on the way (the last component too, unless `lookup` asks for the link
    /// itself) is replaced in `path` by its target, and the walk starts again from the root
    /// (see [`super::links`]); a device ends the walk, the rest of the path its own
    /// ([`Parsed::Device`]). What the answer's offsets index is `path` as the links left it.
    ///
    /// STATUS_OBJECT_PATH_SYNTAX_BAD for a path that begins wrong, STATUS_OBJECT_NAME_INVALID for
    /// an empty component (a doubled or trailing separator) or one past [`MAX_NAME`] units,
    /// STATUS_OBJECT_PATH_NOT_FOUND for a directory component naming nothing,
    /// STATUS_OBJECT_TYPE_MISMATCH for one naming another kind, STATUS_OBJECT_NAME_NOT_FOUND past
    /// [`MAX_REPARSE`] links, STATUS_NAME_TOO_LONG for a target that leaves no room for the path,
    /// STATUS_INSUFFICIENT_RESOURCES when the namespace cannot be made.
    pub fn parse<const N: usize>(
        &mut self,
        start: Option<ObjectId>,
        path: &mut ArrayVec<u16, N>,
        lookup: Lookup,
    ) -> Result<Parsed, NtStatus> {
        let namespace = self.namespace().ok_or(STATUS_INSUFFICIENT_RESOURCES)?;
        let mut start = start;
        let mut reparses = 0;
        'walk: loop {
            let (mut current, mut at) = match start {
                Some(_) if path.first() == Some(&SEPARATOR) => {
                    return Err(STATUS_OBJECT_PATH_SYNTAX_BAD)
                }
                Some(directory) if path.is_empty() => return Ok(Parsed::Found(directory)),
                Some(directory) => (directory, 0),
                None if path.first() != Some(&SEPARATOR) => {
                    return Err(STATUS_OBJECT_PATH_SYNTAX_BAD)
                }
                None if path.len() == 1 => return Ok(Parsed::Found(namespace.root)),
                None => (namespace.root, 1),
            };
            loop {
                let end = path[at..]
                    .iter()
                    .position(|&unit| unit == SEPARATOR)
                    .map_or(path.len(), |offset| at + offset);
                let component = &path[at..end];
                let last = end == path.len();
                if component.is_empty() || component.len() > MAX_NAME {
                    return Err(STATUS_OBJECT_NAME_INVALID);
                }
                let found = self.lookup_in(current, component, lookup.case_insensitive || !last);
                match found {
                    None if last => {
                        return Ok(Parsed::Missing {
                            parent: current,
                            start: at,
                        })
                    }
                    None => return Err(STATUS_OBJECT_PATH_NOT_FOUND),
                    Some(id)
                        if id.kind == ObjectType::SymbolicLink && !(last && lookup.open_link) =>
                    {
                        reparses += 1;
                        if reparses >= MAX_REPARSE {
                            return Err(STATUS_OBJECT_NAME_NOT_FOUND);
                        }
                        let target = self.link_target(id).ok_or(STATUS_OBJECT_PATH_NOT_FOUND)?;
                        splice(path, end, target)?;
                        start = None;
                        continue 'walk;
                    }
                    Some(id) if id.kind == ObjectType::Device => {
                        return Ok(Parsed::Device {
                            device: id,
                            rest: end,
                        })
                    }
                    Some(id) if last => return Ok(Parsed::Found(id)),
                    Some(id) if id.kind == ObjectType::Directory => {
                        current = id;
                        at = end + 1;
                    }
                    Some(_) => return Err(STATUS_OBJECT_TYPE_MISMATCH),
                }
            }
        }
    }

    /// The full name of `id` from the root into `out` (ObQueryNameString): the root's is `\`,
    /// a named object's each directory's name from the root down, then its own, each after a
    /// separator; a directory with no name on the way is `...`. The units written: 0 for an
    /// object without a name; none when `out` is too short.
    pub fn full_name(&self, id: ObjectId, out: &mut [u16]) -> Option<usize> {
        let root = self.namespace.root;
        if Some(id) == root {
            *out.first_mut()? = SEPARATOR;
            return Some(1);
        }
        if self.entry_of(id).is_none() {
            return Some(0);
        }
        // The length first, walking up; then the components, from the end back.
        const ELLIPSIS: [u16; 3] = [b'.' as u16; 3];
        let mut length = 0;
        let mut current = Some(id);
        let mut unreached = false;
        while let Some(object) = current.filter(|&object| Some(object) != root) {
            let Some((_, entry)) = self.entry_of(object) else {
                unreached = true;
                break;
            };
            length += 1 + entry.name().len();
            current = entry.parent;
        }
        if unreached {
            length += ELLIPSIS.len();
        }
        let out = out.get_mut(..length)?;
        let mut end = length;
        let mut current = Some(id);
        while let Some((_, entry)) = current
            .filter(|&object| Some(object) != root)
            .and_then(|object| self.entry_of(object))
        {
            let name = entry.name();
            out[end - name.len()..end].copy_from_slice(name);
            end -= name.len() + 1;
            out[end] = SEPARATOR;
            current = entry.parent;
        }
        if unreached {
            out[..ELLIPSIS.len()].copy_from_slice(&ELLIPSIS);
        }
        Some(length)
    }

    /// Make the object `id` permanent (OBJ_PERMANENT): its name stays past its last handle,
    /// and a reference, its name's, keeps it. Nothing for one permanent already.
    pub fn make_permanent(&mut self, id: ObjectId) {
        if let Some(counts) = self.header(id) {
            if !counts.set_permanent(true) {
                counts.add_held();
            }
        }
    }

    /// Make the object `id` temporary again (NtMakeTemporaryObject, ObMakeTemporaryObject): its
    /// name goes now if no handle is left, and the reference its permanence held goes with it.
    /// What a deletion leaves the caller to finish; nothing for an object not permanent.
    pub fn make_temporary(&mut self, id: ObjectId) -> Option<Followup> {
        let counts = self.header(id)?;
        if !counts.set_permanent(false) {
            return None;
        }
        if counts.snapshot().1 == 0 {
            self.forget_name(id);
        }
        self.dereference(id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ob::testkit::*;
    use crate::sched::event::EventKind;

    fn parse(
        directory: &mut Directory,
        start: Option<ObjectId>,
        path: &str,
        case_insensitive: bool,
    ) -> Result<Parsed, NtStatus> {
        let mut units = rtl::array_vec::ArrayVec::<u16, 1024>::new();
        units.try_extend_from_slice(&w(path)).unwrap();
        let lookup = Lookup {
            case_insensitive,
            open_link: false,
        };
        directory.parse(start, &mut units, lookup)
    }

    fn name(directory: &Directory, id: ObjectId) -> Option<String> {
        let mut out = [0u16; 128];
        directory
            .full_name(id, &mut out)
            .map(|count| String::from_utf16_lossy(&out[..count]))
    }

    /// The namespace from its first need: the root, `\ObjectTypes` with a type object per kind,
    /// `\BaseNamedObjects`; all permanent, made once.
    #[test]
    fn the_namespace_is_made_once() {
        let directory = directory();
        let made = directory.namespace().unwrap();
        assert_eq!(directory.namespace(), Some(made), "once");
        assert_eq!(directory.named_objects(), Some(made.named_objects));
        let found = |directory: &mut Directory, path| match parse(directory, None, path, false) {
            Ok(Parsed::Found(id)) => Some(id),
            _ => None,
        };
        assert_eq!(found(directory, "\\"), Some(made.root));
        assert_eq!(found(directory, "\\ObjectTypes"), Some(made.object_types));
        assert_eq!(
            parse(directory, None, "\\basenamedobjects", true),
            Ok(Parsed::Found(made.named_objects)),
            "a directory's open compares without regard to case"
        );
        let mutant = found(directory, "\\ObjectTypes\\Mutant").unwrap();
        assert_eq!(mutant.kind, ObjectType::Type);
        assert_eq!(
            directory.type_object(mutant).unwrap().kind,
            ObjectType::Mutex
        );
        let types: Vec<String> = directory
            .entries(made.object_types)
            .map(|(name, _)| String::from_utf16_lossy(name))
            .collect();
        assert_eq!(types.len(), TYPES.len());
        assert!(types.iter().any(|name| name == "Directory"));
        assert!(!types.iter().any(|name| name == "Dc"), "no GDI type");
        assert_eq!(sweep(directory).0, 0, "none of them is a leak");
        assert!(directory.is_live(made.root) && directory.is_live(mutant));
    }

    /// The hash is Windows 2000's: case folded, 37 buckets; an enumeration walks them in order,
    /// a bucket's newest name first.
    #[test]
    fn names_hang_off_windows_buckets() {
        assert_eq!(bucket(&w("A")), 65 % 37);
        assert_eq!(bucket(&w("a")), bucket(&w("A")));
        assert_eq!(bucket(&w("ab")), (65 + 130 + 32 + 66) % 37);
        assert_eq!(bucket(&w("Caf\u{E9}")), bucket(&w("CAF\u{C9}")));
        let directory = directory();
        let parent = directory.create_directory().unwrap();
        let ids: Vec<ObjectId> = (0..3)
            .map(|_| {
                directory
                    .create_event(EventKind::Notification, false)
                    .unwrap()
            })
            .collect();
        // A two-letter name in "A"'s bucket (28); "B" is in bucket 29.
        let same = (b'A'..=b'Z')
            .flat_map(|first| (b'A'..=b'Z').map(move |second| [first, second]))
            .map(|name| String::from_utf8_lossy(&name).into_owned())
            .find(|name| bucket(&w(name)) == 28)
            .unwrap();
        assert_eq!((bucket(&w("A")), bucket(&w("B"))), (28, 29));
        directory.bind_in(parent, &w("A"), ids[0]).unwrap();
        directory.bind_in(parent, &w("B"), ids[1]).unwrap();
        directory.bind_in(parent, &w(&same), ids[2]).unwrap();
        let order: Vec<String> = directory
            .entries(parent)
            .map(|(name, _)| String::from_utf16_lossy(name))
            .collect();
        assert_eq!(order, [same.as_str(), "A", "B"]);
        // Out of the middle of a chain, then its head.
        directory.forget_name(ids[0]);
        directory.forget_name(ids[2]);
        let order: Vec<_> = directory.entries(parent).map(|(_, id)| id).collect();
        assert_eq!(order, [ids[1]]);
        assert_eq!(directory.lookup_in(parent, &w("A"), true), None);
    }

    /// A path resolves from the root or from a directory, with Windows' statuses for each way it
    /// goes wrong.
    #[test]
    fn paths_resolve_with_windows_statuses() {
        let directory = directory();
        let made = directory.namespace().unwrap();
        let event = directory
            .create_event(EventKind::Notification, false)
            .unwrap();
        directory.bind_name(&w("E"), event).unwrap();
        let sub = directory.create_directory().unwrap();
        directory.bind_in(made.root, &w("Sub"), sub).unwrap();
        let cases: [(Option<ObjectId>, &str, Result<Parsed, NtStatus>); 16] = [
            (None, "\\BaseNamedObjects\\E", Ok(Parsed::Found(event))),
            (None, "\\BASENAMEDOBJECTS\\E", Ok(Parsed::Found(event))),
            (
                None,
                "\\BaseNamedObjects\\e",
                Ok(Parsed::Missing {
                    parent: made.named_objects,
                    start: 18,
                }),
            ),
            (
                None,
                "\\BaseNamedObjects\\Global\\E",
                Ok(Parsed::Found(event)),
            ),
            (
                None,
                "\\BaseNamedObjects\\Local\\E",
                Ok(Parsed::Found(event)),
            ),
            (Some(made.named_objects), "E", Ok(Parsed::Found(event))),
            (
                Some(made.named_objects),
                "",
                Ok(Parsed::Found(made.named_objects)),
            ),
            (
                Some(made.named_objects),
                "\\E",
                Err(STATUS_OBJECT_PATH_SYNTAX_BAD),
            ),
            (None, "E", Err(STATUS_OBJECT_PATH_SYNTAX_BAD)),
            (None, "\\Nowhere\\E", Err(STATUS_OBJECT_PATH_NOT_FOUND)),
            (
                None,
                "\\BaseNamedObjects\\E\\x",
                Err(STATUS_OBJECT_TYPE_MISMATCH),
            ),
            (
                None,
                "\\BaseNamedObjects\\",
                Err(STATUS_OBJECT_NAME_INVALID),
            ),
            (
                None,
                "\\\\BaseNamedObjects",
                Err(STATUS_OBJECT_NAME_INVALID),
            ),
            (
                None,
                "\\Sub\\x",
                Ok(Parsed::Missing {
                    parent: sub,
                    start: 5,
                }),
            ),
            (Some(made.root), "Sub", Ok(Parsed::Found(sub))),
            (Some(sub), "Global\\x", Err(STATUS_OBJECT_PATH_NOT_FOUND)),
        ];
        for (start, path, expected) in cases {
            assert_eq!(parse(directory, start, path, false), expected, "{path:?}");
        }
        assert_eq!(
            parse(directory, None, "\\BaseNamedObjects\\e", true),
            Ok(Parsed::Found(event)),
            "OBJ_CASE_INSENSITIVE"
        );
        let long = format!("\\BaseNamedObjects\\{}", "x".repeat(MAX_NAME + 1));
        assert_eq!(
            parse(directory, None, &long, false),
            Err(STATUS_OBJECT_NAME_INVALID)
        );
    }

    /// A name holds its directory: a temporary directory outlives its last handle while a name is
    /// in it, and goes with the last name; its own name goes with its last handle.
    #[test]
    fn a_name_holds_its_directory() {
        let directory = directory();
        let made = directory.namespace().unwrap();
        let sub = directory.create_directory().unwrap();
        directory.bind_in(made.root, &w("Sub"), sub).unwrap();
        published(directory, sub);
        let event = directory
            .create_event(EventKind::Notification, false)
            .unwrap();
        directory.bind_in(sub, &w("E"), event).unwrap();
        published(directory, event);
        assert_eq!(
            directory.counts(sub),
            Some((2, 1)),
            "its handle and the name in it"
        );
        assert_eq!(closed(directory, sub), vec![]);
        assert!(directory.is_live(sub), "the name in it holds it");
        assert_eq!(
            directory.lookup_in(made.root, &w("Sub"), false),
            None,
            "its name went"
        );
        assert_eq!(name(directory, event).as_deref(), Some("...\\E"));
        assert_eq!(closed(directory, event), vec![]);
        assert!(!directory.is_live(sub) && !directory.is_live(event));
    }

    /// The full names: the root's, a type's, a named object's, a nested one's, none for an
    /// object without a name, and refused when the room is short.
    #[test]
    fn full_names_walk_up_to_the_root() {
        let directory = directory();
        let made = directory.namespace().unwrap();
        assert_eq!(name(directory, made.root).as_deref(), Some("\\"));
        assert_eq!(
            name(directory, made.named_objects).as_deref(),
            Some("\\BaseNamedObjects")
        );
        let event = directory
            .create_event(EventKind::Notification, false)
            .unwrap();
        assert_eq!(name(directory, event).as_deref(), Some(""));
        directory.bind_name(&w("Global\\E"), event).unwrap();
        assert_eq!(
            name(directory, event).as_deref(),
            Some("\\BaseNamedObjects\\E")
        );
        let sub = directory.create_directory().unwrap();
        directory
            .bind_in(made.named_objects, &w("Sub"), sub)
            .unwrap();
        let inner = directory.create_mutex().unwrap();
        directory.bind_in(sub, &w("M"), inner).unwrap();
        assert_eq!(
            name(directory, inner).as_deref(),
            Some("\\BaseNamedObjects\\Sub\\M")
        );
        let mut short = [0u16; 20];
        assert_eq!(directory.full_name(inner, &mut short), None);
    }

    /// OBJ_PERMANENT: the name outlives the last handle; NtMakeTemporaryObject takes the
    /// permanence back, and the name with the next last handle.
    #[test]
    fn a_permanent_object_keeps_its_name() {
        let directory = directory();
        let event = directory
            .create_event(EventKind::Notification, false)
            .unwrap();
        directory.bind_name(&w("P"), event).unwrap();
        directory.make_permanent(event);
        directory.make_permanent(event);
        published(directory, event);
        assert_eq!(
            directory.counts(event),
            Some((2, 1)),
            "one reference for the name"
        );
        assert_eq!(closed(directory, event), vec![]);
        assert_eq!(directory.lookup_name(&w("P"), false), Some(event));
        assert_eq!(sweep(directory).0, 0, "a permanent object is no leak");
        assert!(directory.handle_opened(event));
        assert_eq!(directory.make_temporary(event), None);
        assert_eq!(directory.make_temporary(event), None, "temporary already");
        assert_eq!(
            directory.lookup_name(&w("P"), false),
            Some(event),
            "a handle is open"
        );
        assert_eq!(closed(directory, event), vec![]);
        assert_eq!(directory.lookup_name(&w("P"), false), None);
        assert!(!directory.is_live(event));
    }

    /// The sweep deletes a leaked directory with names in it: the names go first (each
    /// object's own sweep), then the directory, its own name with it.
    #[test]
    fn the_sweep_takes_a_leaked_directory() {
        let directory = directory();
        let made = directory.namespace().unwrap();
        let sub = directory.create_directory().unwrap();
        directory.bind_in(made.root, &w("Leak"), sub).unwrap();
        let inner = directory.create_directory().unwrap();
        directory.bind_in(sub, &w("Inner"), inner).unwrap();
        let event = directory
            .create_event(EventKind::Notification, false)
            .unwrap();
        directory.bind_in(inner, &w("E"), event).unwrap();
        assert_eq!(sweep(directory).0, 3);
        assert_eq!(directory.lookup_in(made.root, &w("Leak"), true), None);
        assert_eq!(
            directory.entries(made.root).count(),
            8,
            "ObjectTypes, ??, DosDevices, Device, Driver, FileSystem, SystemRoot, BaseNamedObjects"
        );
        assert!(!directory.is_live(sub) && !directory.is_live(inner));
    }
}
