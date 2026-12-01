//! Symbolic links and devices in the object namespace, and the names the kernel makes with it.
//!
//! A symbolic link (Windows 2000's OBJECT_SYMBOLIC_LINK) holds a target, a path from the root: a
//! look-up that meets one replaces the path so far with the target and starts again from the root
//! ([`splice`], ObpParseSymbolicLink's reparse), unless the link is the path's last component and
//! the open asks for the link itself ([`Lookup::open_link`]). A path reparses at most
//! [`MAX_REPARSE`] times.
//!
//! A device object ends a look-up: the rest of the path is the device's own, for its file system
//! to walk (IopParseDevice's part), so only a file open makes something of it. The devices here
//! are the file systems' F2K has (the boot volume, the null device and the named-pipe file
//! system) and the loaded drivers' named devices, which hold their DEVICE_OBJECTs
//! ([`DeviceKind::Driver`], see [`super::io_names`]).
//!
//! The kernel makes, with the namespace ([`STEPS`]), what Windows 2000's ObInitSystem and I/O
//! manager make: `\??` and the `\DosDevices` link to it, `\Device` with its devices, `\Driver`
//! and `\FileSystem` (IopCreateRootDirectories'), `\??\C:` and the `\SystemRoot` link; `\??\NUL`,
//! which smss makes from the `DOS Devices` key on Windows 2000 (F2K's smss replaces this one with
//! its own: a boot without smss keeps the kernel's); and
//! `\BaseNamedObjects` with its `Global` and `Local` links to itself (basesrv's work in csrss on
//! Windows 2000, the kernel's here until csrss takes it).

use rtl::array_vec::ArrayVec;

use super::*;
use crate::status::*;

/// The longest link target, in units.
pub const MAX_TARGET: usize = 512;

/// How many times a look-up may start again at a link's target (OBJ_MAX_REPARSE_ATTEMPTS): the
/// one past them is STATUS_OBJECT_NAME_NOT_FOUND.
pub const MAX_REPARSE: usize = 32;

/// A symbolic link's body: its target's units.
#[derive(Clone, Copy)]
pub struct SymbolicLinkObject {
    length: u16,
    units: [u16; MAX_TARGET],
}

impl SymbolicLinkObject {
    /// A record holding no target (a pool's fresh record).
    pub const fn none() -> Self {
        SymbolicLinkObject {
            length: 0,
            units: [0; MAX_TARGET],
        }
    }

    /// A link to `target`; none past [`MAX_TARGET`] units.
    pub fn new(target: &[u16]) -> Option<Self> {
        let mut link = SymbolicLinkObject::none();
        link.units.get_mut(..target.len())?.copy_from_slice(target);
        link.length = target.len() as u16;
        Some(link)
    }

    /// The target's units.
    pub fn target(&self) -> &[u16] {
        &self.units[..usize::from(self.length)]
    }
}

/// The devices the namespace names.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum DeviceKind {
    /// The boot volume, `\Device\HarddiskVolume1`: the rest of a path is a path on it.
    BootVolume,
    /// The null device, `\Device\Null`.
    Null,
    /// The named-pipe file system, `\Device\NamedPipe`: the rest of a path is a pipe's name.
    NamedPipe,
    /// A loaded driver's device (IoCreateDevice's name): its DEVICE_OBJECT's address, the rest of
    /// a path the FILE_OBJECT's FileName.
    Driver(u32),
}

/// A device's body: which device it is.
#[derive(Clone, Copy)]
pub struct DeviceObject {
    pub kind: DeviceKind,
}

impl DeviceObject {
    /// A record holding no device in particular (a pool's fresh record).
    pub const fn none() -> Self {
        DeviceObject {
            kind: DeviceKind::Null,
        }
    }
}

/// How a look-up takes its path's last component.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct Lookup {
    /// OBJ_CASE_INSENSITIVE, or a case-insensitive type's look-up: the last component compares
    /// without regard to case (the others always do).
    pub case_insensitive: bool,
    /// The link itself, not its target, when it is the last component: a look-up for the
    /// SymbolicLink type (NtOpenSymbolicLinkObject's, a link's create), or OBJ_OPENLINK.
    pub open_link: bool,
}

/// Replace `path`'s units before `end` with `target` (the rest, from `end`, kept after it): a
/// link's reparse. STATUS_NAME_TOO_LONG when the new path does not fit.
pub fn splice<const N: usize>(
    path: &mut ArrayVec<u16, N>,
    end: usize,
    target: &[u16],
) -> Result<(), NtStatus> {
    let rest = path.len() - end;
    let length = target.len() + rest;
    if length > N {
        return Err(STATUS_NAME_TOO_LONG);
    }
    if length > path.len() {
        path.try_extend_default(length - path.len())
            .map_err(|_| STATUS_NAME_TOO_LONG)?;
    }
    path.copy_within(end..end + rest, target.len());
    path.truncate(length);
    path[..target.len()].copy_from_slice(target);
    Ok(())
}

/// Where a step's object goes: the root, or an earlier step's directory.
#[derive(Clone, Copy)]
pub(super) enum Parent {
    Root,
    Step(usize),
}

/// What a step makes.
#[derive(Clone, Copy)]
pub(super) enum Make {
    Directory,
    Link(&'static str),
    /// The `\SystemRoot` link: the boot volume's device and the system root's directory.
    SystemRoot,
    Device(DeviceKind),
}

/// One of the namespace's own objects, made at its first need after the root and the types.
pub(super) struct Step {
    pub(super) parent: Parent,
    pub(super) name: &'static str,
    pub(super) make: Make,
}

/// `\??`'s step.
pub(super) const DOS_DEVICES: usize = 0;
/// `\Device`'s step.
const DEVICES: usize = 2;
/// `\BaseNamedObjects`'s step.
pub(super) const NAMED_OBJECTS: usize = 11;

/// The boot volume's device name.
const BOOT_VOLUME: &str = "\\Device\\HarddiskVolume1";

/// The kernel's own names, in the order they are made (see the module notes).
pub(super) const STEPS: [Step; 14] = [
    Step {
        parent: Parent::Root,
        name: "??",
        make: Make::Directory,
    },
    Step {
        parent: Parent::Root,
        name: "DosDevices",
        make: Make::Link("\\??"),
    },
    Step {
        parent: Parent::Root,
        name: "Device",
        make: Make::Directory,
    },
    Step {
        parent: Parent::Step(DEVICES),
        name: "HarddiskVolume1",
        make: Make::Device(DeviceKind::BootVolume),
    },
    Step {
        parent: Parent::Step(DEVICES),
        name: "Null",
        make: Make::Device(DeviceKind::Null),
    },
    Step {
        parent: Parent::Step(DEVICES),
        name: "NamedPipe",
        make: Make::Device(DeviceKind::NamedPipe),
    },
    Step {
        parent: Parent::Root,
        name: "Driver",
        make: Make::Directory,
    },
    Step {
        parent: Parent::Root,
        name: "FileSystem",
        make: Make::Directory,
    },
    Step {
        parent: Parent::Step(DOS_DEVICES),
        name: "C:",
        make: Make::Link(BOOT_VOLUME),
    },
    Step {
        parent: Parent::Step(DOS_DEVICES),
        name: "NUL",
        make: Make::Link("\\Device\\Null"),
    },
    Step {
        parent: Parent::Root,
        name: "SystemRoot",
        make: Make::SystemRoot,
    },
    Step {
        parent: Parent::Root,
        name: "BaseNamedObjects",
        make: Make::Directory,
    },
    Step {
        parent: Parent::Step(NAMED_OBJECTS),
        name: "Global",
        make: Make::Link("\\BaseNamedObjects"),
    },
    Step {
        parent: Parent::Step(NAMED_OBJECTS),
        name: "Local",
        make: Make::Link("\\BaseNamedObjects"),
    },
];

/// The units of an ASCII text into `out`: how many.
fn ascii(text: &str, out: &mut [u16]) -> usize {
    rtl::cstr::ascii_into(out, text.as_bytes())
}

impl Directory {
    /// A new symbolic link to `target`, holding its creator's reference; none past
    /// [`MAX_TARGET`] units or when no page is left for its record.
    pub fn create_symbolic_link(&mut self, target: &[u16]) -> Option<ObjectId> {
        self.insert(SymbolicLinkObject::new(target)?)
    }

    /// The target of the live link `id` names.
    pub fn link_target(&mut self, id: ObjectId) -> Option<&[u16]> {
        self.symbolic_link(id).map(|link| link.target())
    }

    /// The kind of the live device `id` names.
    pub fn device_kind(&mut self, id: ObjectId) -> Option<DeviceKind> {
        self.device_object(id).map(|device| device.kind)
    }

    /// Make the namespace's [`STEPS`] not made yet, in order, each permanent, after the root:
    /// none when a page is wanting (what was made stays, for the next need).
    pub(super) fn make_steps(&mut self, root: ObjectId) -> Option<()> {
        let mut units = [0u16; 64];
        while let Some(step) = STEPS.get(self.namespace.steps) {
            let id = match step.make {
                Make::Directory => self.create_directory()?,
                Make::Device(kind) => self.insert(DeviceObject { kind })?,
                Make::Link(target) => {
                    let count = ascii(target, &mut units);
                    self.create_symbolic_link(&units[..count])?
                }
                Make::SystemRoot => {
                    // The system root (`C:\WINNT`) past its drive, on the boot volume's device.
                    let count = ascii(BOOT_VOLUME, &mut units);
                    let directory = &crate::user::shared::NT_SYSTEM_ROOT[2..];
                    let more = rtl::cstr::ascii_into(&mut units[count..], directory);
                    self.create_symbolic_link(&units[..count + more])?
                }
            };
            let parent = match step.parent {
                Parent::Root => root,
                Parent::Step(index) => self.namespace.made[index]?,
            };
            let count = ascii(step.name, &mut units);
            if self.bind_in(parent, &units[..count], id).is_err() {
                let _ = self.dereference(id);
                return None;
            }
            self.header(id)?.set_permanent(true);
            self.namespace.made[self.namespace.steps] = Some(id);
            self.namespace.steps += 1;
        }
        Some(())
    }

    /// A file open's look-up of `path` (from the root, or from the directory `start`): the
    /// device it ends at, and where the rest of the path, the device's own, starts in `path` (the
    /// path as the links left it). The look-up compares without regard to case (the File type is
    /// a case-insensitive one) and follows a link last as well. STATUS_OBJECT_TYPE_MISMATCH for a
    /// path naming another object (a directory, a link's own name), STATUS_OBJECT_NAME_NOT_FOUND
    /// for one naming nothing; the walk's own statuses (see [`Directory::parse`]).
    pub fn parse_device<const N: usize>(
        &mut self,
        start: Option<ObjectId>,
        path: &mut ArrayVec<u16, N>,
    ) -> Result<(DeviceKind, usize), NtStatus> {
        let lookup = Lookup {
            case_insensitive: true,
            open_link: false,
        };
        match self.parse(start, path, lookup)? {
            Parsed::Device { device, rest } => Ok((
                self.device_kind(device)
                    .ok_or(STATUS_OBJECT_NAME_NOT_FOUND)?,
                rest,
            )),
            Parsed::Found(_) => Err(STATUS_OBJECT_TYPE_MISMATCH),
            Parsed::Missing { .. } => Err(STATUS_OBJECT_NAME_NOT_FOUND),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ob::testkit::*;
    use crate::sched::event::EventKind;

    type Path = ArrayVec<u16, 1024>;

    fn path(text: &str) -> Path {
        let mut path = Path::new();
        path.try_extend_from_slice(&w(text)).unwrap();
        path
    }

    fn text(path: &[u16]) -> String {
        String::from_utf16_lossy(path)
    }

    fn look(directory: &mut Directory, name: &str, lookup: Lookup) -> Result<Parsed, NtStatus> {
        directory.parse(None, &mut path(name), lookup)
    }

    /// A file open's look-up: the device and the rest of the path (as the links left it).
    fn device(directory: &mut Directory, name: &str) -> Result<(DeviceKind, String), NtStatus> {
        let mut path = path(name);
        let (kind, rest) = directory.parse_device(None, &mut path)?;
        Ok((kind, text(&path[rest..])))
    }

    /// A splice replaces what was walked with the target, longer or shorter, and keeps the rest.
    #[test]
    fn a_splice_keeps_the_rest() {
        let mut grown = path("\\??\\C:\\A\\B");
        splice(&mut grown, 6, &w("\\Device\\HarddiskVolume1")).unwrap();
        assert_eq!(text(&grown), "\\Device\\HarddiskVolume1\\A\\B");
        let mut shrunk = path("\\BaseNamedObjects\\Global\\E");
        splice(&mut shrunk, 24, &w("\\X")).unwrap();
        assert_eq!(text(&shrunk), "\\X\\E");
        let mut whole = path("\\DosDevices");
        splice(&mut whole, 11, &w("\\??")).unwrap();
        assert_eq!(text(&whole), "\\??");
        let mut full = ArrayVec::<u16, 8>::new();
        full.try_extend_from_slice(&w("\\L\\abcd")).unwrap();
        assert_eq!(
            splice(&mut full, 2, &w("\\Long")),
            Err(STATUS_NAME_TOO_LONG)
        );
    }

    /// The kernel's names: `\??`'s drive and NUL, `\DosDevices`, the devices, `\SystemRoot`, the
    /// session links; all permanent, none a leak.
    #[test]
    fn the_kernel_makes_its_names() {
        let directory = directory();
        let made = directory.namespace().unwrap();
        let look = |directory: &mut Directory, name: &str, open_link: bool| {
            let lookup = Lookup {
                case_insensitive: true,
                open_link,
            };
            look(directory, name, lookup)
        };
        assert_eq!(
            look(directory, "\\??", false),
            Ok(Parsed::Found(made.dos_devices))
        );
        assert_eq!(
            look(directory, "\\DosDevices", false),
            Ok(Parsed::Found(made.dos_devices))
        );
        let Ok(Parsed::Found(link)) = look(directory, "\\DosDevices", true) else {
            panic!("the link itself");
        };
        assert_eq!(link.kind, ObjectType::SymbolicLink);
        assert_eq!(directory.link_target(link), Some(&w("\\??")[..]));
        for (name, target) in [
            ("\\??\\C:", "\\Device\\HarddiskVolume1"),
            ("\\??\\NUL", "\\Device\\Null"),
            ("\\SystemRoot", "\\Device\\HarddiskVolume1\\WINNT"),
            ("\\BaseNamedObjects\\Global", "\\BaseNamedObjects"),
            ("\\BaseNamedObjects\\Local", "\\BaseNamedObjects"),
        ] {
            let Ok(Parsed::Found(link)) = look(directory, name, true) else {
                panic!("{name}");
            };
            assert_eq!(directory.link_target(link), Some(&w(target)[..]), "{name}");
        }
        assert_eq!(
            look(directory, "\\BaseNamedObjects\\Global", false),
            Ok(Parsed::Found(made.named_objects))
        );
        assert_eq!(sweep(directory).0, 0, "none of them is a leak");
        assert_eq!(directory.namespace(), Some(made), "made once");
    }

    /// A file open's paths: through `\??` and `\DosDevices` to the boot volume, the null device
    /// and the named-pipe file system, with Windows' statuses for the rest.
    #[test]
    fn file_paths_end_at_their_device() {
        let directory = directory();
        let volume = |rest: &str| Ok((DeviceKind::BootVolume, rest.into()));
        assert_eq!(
            device(directory, "\\??\\C:\\A\\B.TXT"),
            volume("\\A\\B.TXT")
        );
        assert_eq!(device(directory, "\\??\\c:\\A\\"), volume("\\A\\"));
        assert_eq!(device(directory, "\\DosDevices\\C:\\"), volume("\\"));
        assert_eq!(device(directory, "\\??\\C:"), volume(""));
        assert_eq!(
            device(directory, "\\SystemRoot\\System32"),
            volume("\\WINNT\\System32")
        );
        assert_eq!(
            device(directory, "\\device\\harddiskvolume1\\X"),
            volume("\\X")
        );
        assert_eq!(
            device(directory, "\\??\\nul"),
            Ok((DeviceKind::Null, "".into()))
        );
        assert_eq!(
            device(directory, "\\Device\\NamedPipe\\a\\\\b"),
            Ok((DeviceKind::NamedPipe, "\\a\\\\b".into()))
        );
        for (name, status) in [
            ("\\??\\D:", STATUS_OBJECT_NAME_NOT_FOUND),
            ("\\??\\D:\\X", STATUS_OBJECT_PATH_NOT_FOUND),
            ("\\??\\UNC\\srv\\share", STATUS_OBJECT_PATH_NOT_FOUND),
            ("\\??\\", STATUS_OBJECT_NAME_INVALID),
            ("\\??", STATUS_OBJECT_TYPE_MISMATCH),
            ("\\Device\\Nullx", STATUS_OBJECT_NAME_NOT_FOUND),
            ("\\Device\\NamedPipeX\\a", STATUS_OBJECT_PATH_NOT_FOUND),
            ("C:\\X", STATUS_OBJECT_PATH_SYNTAX_BAD),
        ] {
            assert_eq!(device(directory, name), Err(status), "{name}");
        }
        // From a directory a RootDirectory handle names.
        let made = directory.namespace().unwrap();
        let mut relative = path("C:\\X");
        let (kind, rest) = directory
            .parse_device(Some(made.dos_devices), &mut relative)
            .unwrap();
        assert_eq!(
            (kind, text(&relative[rest..])),
            (DeviceKind::BootVolume, "\\X".into())
        );
    }

    /// Links a program makes: followed in the middle of a path and last, the link itself for an
    /// open that asks for it, a relative target refused, and a loop ended after the reparses
    /// Windows allows.
    #[test]
    fn links_reparse_from_the_root() {
        let directory = directory();
        let made = directory.namespace().unwrap();
        let event = directory
            .create_event(EventKind::Notification, false)
            .unwrap();
        directory
            .bind_in(made.named_objects, &w("E"), event)
            .unwrap();
        let mut link = |name: &str, target: &str| {
            let id = directory.create_symbolic_link(&w(target)).unwrap();
            directory.bind_in(made.root, &w(name), id).unwrap();
            id
        };
        let to_event = link("ToEvent", "\\BaseNamedObjects\\E");
        link("ToNamed", "\\BaseNamedObjects");
        link("Relative", "BaseNamedObjects");
        link("Loop", "\\Loop");
        link("Chain", "\\ToNamed\\Global");
        let plain = Lookup::default();
        assert_eq!(
            look(directory, "\\ToEvent", plain),
            Ok(Parsed::Found(event))
        );
        assert_eq!(
            look(
                directory,
                "\\ToEvent",
                Lookup {
                    open_link: true,
                    ..plain
                }
            ),
            Ok(Parsed::Found(to_event))
        );
        assert_eq!(
            look(directory, "\\ToNamed\\E", plain),
            Ok(Parsed::Found(event))
        );
        assert_eq!(
            look(directory, "\\Chain\\Local\\E", plain),
            Ok(Parsed::Found(event))
        );
        assert_eq!(
            look(directory, "\\Relative\\E", plain),
            Err(STATUS_OBJECT_PATH_SYNTAX_BAD)
        );
        assert_eq!(
            look(directory, "\\Loop", plain),
            Err(STATUS_OBJECT_NAME_NOT_FOUND)
        );
        // A missing last name, past a link: its directory, and where the name starts in the path
        // as the link left it.
        let mut created = path("\\ToNamed\\New");
        assert_eq!(
            directory.parse(None, &mut created, plain),
            Ok(Parsed::Missing {
                parent: made.named_objects,
                start: 18,
            })
        );
        assert_eq!(text(&created[18..]), "New");
    }
}
