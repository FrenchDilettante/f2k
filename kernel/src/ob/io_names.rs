//! The I/O manager's objects in the namespace: the loaded drivers (`\Driver\<service>`,
//! IopLoadDriver's name), the devices they name (IoCreateDevice) and the links they make
//! (IoCreateSymbolicLink).
//!
//! Each is made as Windows 2000's I/O manager makes it, in kernel mode: a permanent object inserted
//! under its absolute name (ObInsertObject with OBJ_PERMANENT), compared without regard to case
//! (the Device, Driver and SymbolicLink types are case-insensitive ones), its creator's reference
//! the permanence's ([`Directory::name_device`], [`Directory::name_driver`],
//! [`Directory::name_link`]). Its removal is ObMakeTemporaryObject's: no handle ever holds one of
//! them (a file open's walk ends at a device, and no service opens a driver), so the name and the
//! object go at once.
//!
//! A driver's or a device's object holds the address of its DRIVER_OBJECT or DEVICE_OBJECT, a
//! block of the I/O manager's (`crate::dev::io`), which finds the object again by that address
//! ([`Directory::unname_io_object`]) when the driver goes or the device is deleted. A device's name
//! goes before its block does, and a file open references the block in the hold of the directory
//! its walk found the name in, so a named device's block is always alive.

use rtl::array_vec::ArrayVec;

use super::links::MAX_TARGET;
use super::*;
use crate::status::*;

/// A driver object's body: its DRIVER_OBJECT's address.
#[derive(Clone, Copy)]
pub struct DriverBody {
    pub object: u32,
}

impl DriverBody {
    /// A record holding no driver (a pool's fresh record).
    pub const fn none() -> Self {
        DriverBody { object: 0 }
    }
}

/// How the I/O manager's names are looked up: without regard to case; a link's own name, not its
/// target, for a link's create or deletion.
fn lookup(link: bool) -> Lookup {
    Lookup {
        case_insensitive: true,
        open_link: link,
    }
}

impl Directory {
    /// The object `make` makes, made permanent under the absolute `path` (ObInsertObject's
    /// OBJ_PERMANENT, in kernel mode); the link itself is looked up for a link (`link`). Nothing is
    /// made unless the name is free: STATUS_OBJECT_NAME_COLLISION when it binds an object already
    /// (a device included), STATUS_OBJECT_TYPE_MISMATCH when the path goes on past a device
    /// (IopParseDevice without an open packet), the walk's statuses (STATUS_OBJECT_PATH_NOT_FOUND
    /// for a missing directory: see [`Directory::parse`]), STATUS_INSUFFICIENT_RESOURCES when no
    /// page is left.
    fn insert_permanent<const N: usize>(
        &mut self,
        path: &mut ArrayVec<u16, N>,
        link: bool,
        make: impl FnOnce(&mut Self) -> Option<ObjectId>,
    ) -> Result<ObjectId, NtStatus> {
        let (parent, start) = match self.parse(None, path, lookup(link))? {
            Parsed::Missing { parent, start } => (parent, start),
            Parsed::Found(_) => return Err(STATUS_OBJECT_NAME_COLLISION),
            // The device itself is the name taken; a path past it is the device's to parse.
            Parsed::Device { rest, .. } if rest == path.len() => {
                return Err(STATUS_OBJECT_NAME_COLLISION)
            }
            Parsed::Device { .. } => return Err(STATUS_OBJECT_TYPE_MISMATCH),
        };
        let id = make(self).ok_or(STATUS_INSUFFICIENT_RESOURCES)?;
        if self.bind_in(parent, &path[start..], id).is_err() {
            let _ = self.dereference(id);
            return Err(STATUS_INSUFFICIENT_RESOURCES);
        }
        self.header(id)
            .ok_or(STATUS_INSUFFICIENT_RESOURCES)?
            .set_permanent(true);
        Ok(id)
    }

    /// IoCreateDevice's name: a device at `path` holding the DEVICE_OBJECT at `device` (see
    /// [`Directory::insert_permanent`] for the refusals).
    pub fn name_device<const N: usize>(
        &mut self,
        path: &mut ArrayVec<u16, N>,
        device: u32,
    ) -> Result<(), NtStatus> {
        let kind = DeviceKind::Driver(device);
        self.insert_permanent(path, false, |directory| {
            directory.insert(DeviceObject { kind })
        })
        .map(|_| ())
    }

    /// IopLoadDriver's name: a driver at `path` (`\Driver\<service>`) holding the DRIVER_OBJECT at
    /// `object` (see [`Directory::insert_permanent`] for the refusals).
    pub fn name_driver<const N: usize>(
        &mut self,
        path: &mut ArrayVec<u16, N>,
        object: u32,
    ) -> Result<(), NtStatus> {
        self.insert_permanent(path, false, |directory| {
            directory.insert(DriverBody { object })
        })
        .map(|_| ())
    }

    /// IoCreateSymbolicLink: a permanent link at `path` to `target`, which nothing looks at until
    /// a walk follows it (see [`Directory::insert_permanent`] for the refusals);
    /// STATUS_NAME_TOO_LONG for a target past [`MAX_TARGET`] units.
    pub fn name_link<const N: usize>(
        &mut self,
        path: &mut ArrayVec<u16, N>,
        target: &[u16],
    ) -> Result<(), NtStatus> {
        if target.len() > MAX_TARGET {
            return Err(STATUS_NAME_TOO_LONG);
        }
        self.insert_permanent(path, true, |directory| {
            directory.create_symbolic_link(target)
        })
        .map(|_| ())
    }

    /// IoDeleteSymbolicLink: the link `path` names made temporary (ZwOpenSymbolicLinkObject, then
    /// ZwMakeTemporaryObject), its name and itself gone once no handle holds it; what its deletion
    /// leaves the caller. STATUS_OBJECT_NAME_NOT_FOUND for a name binding nothing,
    /// STATUS_OBJECT_TYPE_MISMATCH for one binding another kind (a device's included); the walk's
    /// statuses.
    pub fn unname_link<const N: usize>(
        &mut self,
        path: &mut ArrayVec<u16, N>,
    ) -> Result<Option<Followup>, NtStatus> {
        match self.parse(None, path, lookup(true))? {
            Parsed::Found(id) if id.kind == ObjectType::SymbolicLink => Ok(self.make_temporary(id)),
            Parsed::Found(_) | Parsed::Device { .. } => Err(STATUS_OBJECT_TYPE_MISMATCH),
            Parsed::Missing { .. } => Err(STATUS_OBJECT_NAME_NOT_FOUND),
        }
    }

    /// The DRIVER_OBJECT's address of the driver `path` names; none when it names no driver.
    pub fn driver_at<const N: usize>(&mut self, path: &mut ArrayVec<u16, N>) -> Option<u32> {
        match self.parse(None, path, lookup(false)).ok()? {
            Parsed::Found(id) => self.driver(id).map(|body| body.object),
            Parsed::Missing { .. } | Parsed::Device { .. } => None,
        }
    }

    /// The live object of `kind` (a driver, or a driver's device) holding the I/O manager's block
    /// at `address`.
    fn io_object(&self, kind: ObjectType, address: u32) -> Option<ObjectId> {
        match kind {
            ObjectType::Device => self
                .devices
                .iter()
                .find(|(_, record)| {
                    record.body.kind == DeviceKind::Driver(address) && !record.counts.unreferenced()
                })
                .map(|(id, _)| object_id(kind, id)),
            ObjectType::Driver => self
                .drivers
                .iter()
                .find(|(_, record)| record.body.object == address && !record.counts.unreferenced())
                .map(|(id, _)| object_id(kind, id)),
            _ => None,
        }
    }

    /// Whether a name holds the driver's device at `address` (a DEVICE_OBJECT whose block lives
    /// while it is named).
    pub fn names_device(&self, address: u32) -> bool {
        self.io_object(ObjectType::Device, address).is_some()
    }

    /// The driver or the device of `kind` at `address` made temporary, its name and itself gone
    /// (IoDeleteDevice's ObMakeTemporaryObject, and a driver's deletion's): what the deletion
    /// leaves the caller. Nothing for one without a name (an unnamed device).
    pub fn unname_io_object(&mut self, kind: ObjectType, address: u32) -> Option<Followup> {
        let id = self.io_object(kind, address)?;
        self.make_temporary(id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ob::testkit::*;

    type Path = ArrayVec<u16, 1024>;

    fn path(text: &str) -> Path {
        let mut path = Path::new();
        path.try_extend_from_slice(&w(text)).unwrap();
        path
    }

    fn text(units: &[u16]) -> String {
        String::from_utf16_lossy(units)
    }

    /// A file open's look-up: the device and the rest of the path.
    fn open(directory: &mut Directory, name: &str) -> Result<(DeviceKind, String), NtStatus> {
        let mut path = path(name);
        let (kind, rest) = directory.parse_device(None, &mut path)?;
        Ok((kind, text(&path[rest..])))
    }

    fn names(directory: &mut Directory, of: &str) -> Vec<(String, ObjectType)> {
        let Ok(Parsed::Found(id)) = directory.parse(None, &mut path(of), lookup(false)) else {
            panic!("{of} is a directory");
        };
        directory
            .entries(id)
            .map(|(name, id)| (text(name), id.kind))
            .collect()
    }

    /// A driver's device: named in `\Device`, reached by a file open (the rest of the path its
    /// own), refused where `drvload`'s `names` capture shows Windows 2000 refusing, and gone with
    /// its deletion.
    #[test]
    fn a_drivers_device_is_named_in_the_namespace() {
        let directory = directory();
        directory
            .name_device(&mut path("\\Device\\F2Kdrvload"), 0x1000)
            .unwrap();
        assert!(directory.names_device(0x1000) && !directory.names_device(0x2000));
        assert_eq!(
            open(directory, "\\Device\\F2Kdrvload"),
            Ok((DeviceKind::Driver(0x1000), "".into()))
        );
        assert_eq!(
            open(directory, "\\device\\f2kdrvload\\sub\\x"),
            Ok((DeviceKind::Driver(0x1000), "\\sub\\x".into()))
        );
        assert!(names(directory, "\\Device").contains(&("F2Kdrvload".into(), ObjectType::Device)));
        for (name, status) in [
            ("\\device\\F2KDRVLOAD", STATUS_OBJECT_NAME_COLLISION),
            (
                "\\F2KNoSuchDirectory\\F2Kdrvload",
                STATUS_OBJECT_PATH_NOT_FOUND,
            ),
            ("\\Device\\F2Kdrvload\\Inner", STATUS_OBJECT_TYPE_MISMATCH),
            ("Device\\X", STATUS_OBJECT_PATH_SYNTAX_BAD),
            ("\\Device\\\\X", STATUS_OBJECT_NAME_INVALID),
        ] {
            assert_eq!(
                directory.name_device(&mut path(name), 0x2000),
                Err(status),
                "{name}"
            );
        }
        assert_eq!(sweep(directory).0, 0, "a named device is no leak");
        assert_eq!(
            directory.unname_io_object(ObjectType::Device, 0x2000),
            None,
            "no device at that address"
        );
        assert_eq!(directory.unname_io_object(ObjectType::Device, 0x1000), None);
        assert_eq!(
            open(directory, "\\Device\\F2Kdrvload"),
            Err(STATUS_OBJECT_NAME_NOT_FOUND)
        );
        assert!(!directory.names_device(0x1000));
        assert_eq!(directory.live_objects(), 0);
    }

    /// A driver's links: in `\??` whether named through `\DosDevices` or not, followed by a file
    /// open to the device, permanent until deleted; the `names` capture's refusals.
    #[test]
    fn a_drivers_links_are_symbolic_links() {
        let directory = directory();
        directory
            .name_device(&mut path("\\Device\\F2Kdrvload"), 0x1000)
            .unwrap();
        let target = w("\\Device\\F2Kdrvload");
        directory
            .name_link(&mut path("\\DosDevices\\F2Kdrvload"), &target)
            .unwrap();
        assert!(names(directory, "\\??").contains(&("F2Kdrvload".into(), ObjectType::SymbolicLink)));
        assert_eq!(
            open(directory, "\\??\\f2kdrvload"),
            Ok((DeviceKind::Driver(0x1000), "".into()))
        );
        assert_eq!(
            open(directory, "\\DosDevices\\F2Kdrvload\\a"),
            Ok((DeviceKind::Driver(0x1000), "\\a".into()))
        );
        assert_eq!(
            directory.name_link(&mut path("\\DosDevices\\F2Kdrvload"), &target),
            Err(STATUS_OBJECT_NAME_COLLISION)
        );
        let mut other = path("\\DosDevices\\F2KdrvloadX");
        directory.name_link(&mut other, &target).unwrap();
        assert_eq!(directory.unname_link(&mut other), Ok(None));
        assert_eq!(
            directory.unname_link(&mut other),
            Err(STATUS_OBJECT_NAME_NOT_FOUND)
        );
        let mut dangling = path("\\DosDevices\\F2KdrvloadY");
        directory
            .name_link(&mut dangling, &w("\\Device\\F2KdrvloadNone"))
            .unwrap();
        assert_eq!(
            open(directory, "\\??\\F2KdrvloadY"),
            Err(STATUS_OBJECT_NAME_NOT_FOUND)
        );
        assert_eq!(
            directory.unname_link(&mut path("\\Device\\F2Kdrvload")),
            Err(STATUS_OBJECT_TYPE_MISMATCH),
            "a device is no link"
        );
        assert_eq!(
            directory.name_link(&mut path("\\??\\Long"), &vec![0x41; MAX_TARGET + 1]),
            Err(STATUS_NAME_TOO_LONG)
        );
        assert_eq!(sweep(directory).0, 0, "permanent links are no leaks");
        assert_eq!(directory.unname_link(&mut dangling), Ok(None));
        assert_eq!(
            directory.unname_link(&mut path("\\??\\F2Kdrvload")),
            Ok(None)
        );
        assert_eq!(directory.unname_io_object(ObjectType::Device, 0x1000), None);
        assert_eq!(directory.live_objects(), 0);
        assert!(!names(directory, "\\??")
            .iter()
            .any(|(name, _)| name.starts_with("F2Kdrvload")));
    }

    /// A loaded driver: `\Driver\<service>`, found by its name, no file open's (a driver is no
    /// device), gone with the driver.
    #[test]
    fn a_driver_is_named_in_its_directory() {
        let directory = directory();
        let mut name = path("\\Driver\\F2Kdrvload");
        directory.name_driver(&mut name, 0x3000).unwrap();
        assert_eq!(
            names(directory, "\\Driver"),
            [("F2Kdrvload".into(), ObjectType::Driver)]
        );
        assert_eq!(
            directory.driver_at(&mut path("\\driver\\F2KDRVLOAD")),
            Some(0x3000)
        );
        assert_eq!(directory.driver_at(&mut path("\\Driver\\Other")), None);
        assert_eq!(directory.driver_at(&mut path("\\Device\\Null")), None);
        assert_eq!(
            directory.name_driver(&mut name, 0x4000),
            Err(STATUS_OBJECT_NAME_COLLISION)
        );
        assert_eq!(
            open(directory, "\\Driver\\F2Kdrvload"),
            Err(STATUS_OBJECT_TYPE_MISMATCH)
        );
        assert_eq!(directory.unname_io_object(ObjectType::Driver, 0x3000), None);
        assert_eq!(directory.driver_at(&mut name), None);
        assert!(names(directory, "\\Driver").is_empty());
        assert!(names(directory, "\\FileSystem").is_empty());
        assert_eq!(directory.live_objects(), 0);
    }
}
