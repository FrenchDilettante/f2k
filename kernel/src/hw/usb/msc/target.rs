//! On target: the bulk pipe over a bound controller's registry slot, the table of discovered
//! LUNs, and the discovery wiring — an enumerated device whose configuration carries an MSC
//! interface (class 0x08/0x06/0x50) is probed (INQUIRY, TEST UNIT READY, READ CAPACITY) and
//! its LUN registered as a block device, so the boot's block scan walks it like any disk.

use super::lun::{MscLun, SECTOR_SIZE};
use super::{find_interface, BulkPipe, DirectPipe, PipeError};
use crate::block::BlockDevice;
use crate::hw::usb::hub::PortPath;
use crate::hw::usb::r#enum::DeviceInfo;
use crate::hw::usb::uhci::DATA_BYTES;
use crate::hw::usb::{HostController, Registry};
use crate::sync::SyncCell;

/// How many LUNs the table holds (one per enumerated MSC device, in discovery order).
pub const MAX_LUNS: usize = 4;

/// The discovered LUNs, owned by their slots. Filled at boot, single-threaded, while the device
/// tree is being filled; read afterwards, when the boot's block scan chains them in.
static LUN_SLOTS: SyncCell<[Option<MscLun<RegistryPipe>>; MAX_LUNS]> =
    SyncCell::new([None, None, None, None]);

/// The block devices the mass-storage slice found, in discovery order — chained into the
/// boot's block scan ([`crate::block::registry::boot_scan`]).
pub fn block_devices() -> impl Iterator<Item = &'static dyn BlockDevice> + 'static {
    // SAFETY: the table is a static filled at boot, single-threaded, before the kernel's
    // device table is built; afterwards it is read only, and the entries are never removed.
    let slots = unsafe { &*LUN_SLOTS.get() };
    slots
        .iter()
        .flatten()
        .map(|lun| lun as &'static dyn BlockDevice)
}

/// Add a discovered LUN to the table. False when the table is full.
fn register_lun(lun: MscLun<RegistryPipe>) -> bool {
    // SAFETY: the boot's discovery is single-threaded, and each slot is written once, while
    // empty.
    let slots = unsafe { &mut *LUN_SLOTS.get() };
    let Some(slot) = slots.iter_mut().find(|slot| slot.is_none()) else {
        return false;
    };
    *slot = Some(lun);
    true
}

/// The bulk pipe over the controller bound at `index` in the USB registry: the LUN's
/// transactions run on that controller after the boot's enumeration is done.
pub struct RegistryPipe {
    registry: &'static Registry,
    index: usize,
    address: u8,
}

impl BulkPipe for RegistryPipe {
    fn max_transfer(&self) -> usize {
        // The schedule's packet staging buffer: a bulk transfer stages its whole data there.
        DATA_BYTES
    }

    fn bulk_out(&mut self, ep: u8, data: &[u8]) -> Result<u32, PipeError> {
        let mut moved = None;
        let ran = self.registry.with_at(self.index, |controller| {
            moved = super::bulk_out(controller, self.address, ep, data, &mut |_| {}).ok();
        });
        if !ran {
            return Err(PipeError::Unavailable);
        }
        moved
            .map(|completion| completion.transferred)
            .ok_or(PipeError::Error)
    }

    fn bulk_in(&mut self, ep: u8, buffer: &mut [u8]) -> Result<u32, PipeError> {
        let mut moved = None;
        let ran = self.registry.with_at(self.index, |controller| {
            moved = super::bulk_in(controller, self.address, ep, buffer, &mut |_| {}).ok();
        });
        if !ran {
            return Err(PipeError::Unavailable);
        }
        moved
            .map(|completion| completion.transferred)
            .ok_or(PipeError::Error)
    }
}

/// Probe an enumerated device for mass storage and, when it is one, register its LUN as a block
/// device: read its configuration descriptor for the MSC interface ([`find_interface`]),
/// run the probe commands (INQUIRY/TEST UNIT READY/READ CAPACITY) and a sector-0 read over the
/// controller at hand, then build the LUN over its registry slot's pipe. Reported on COM1
/// either way. True when a LUN was registered.
pub fn attach<HC: HostController + ?Sized>(
    controller: &mut HC,
    info: &DeviceInfo,
    controller_index: usize,
    path: PortPath,
    pump: &mut dyn FnMut(&mut HC),
) -> bool {
    let Some(interface) = find_interface(controller, info.address, info.config_total_len, pump)
    else {
        return false;
    };
    let mut probe = MscLun::new(
        DirectPipe {
            controller,
            address: info.address,
        },
        info.address,
        interface,
    );
    if let Err(status) = probe.init() {
        crate::klog!(
            Debug,
            "usb",
            sos,
            "usb: port {path} address {}: msc probe failed, status {:#010x}",
            info.address,
            status.0
        );
        return false;
    }
    let sectors = probe.info().sectors;
    // Sector 0 through the same pipe: the LUN's first read, checked for the MBR signature.
    let mut sector = [0u8; SECTOR_SIZE];
    let mbr = match probe.read(0, &mut sector) {
        Ok(()) => sector[510] == 0x55 && sector[511] == 0xAA,
        Err(status) => {
            crate::klog!(
                Debug,
                "usb",
                sos,
                "usb: port {path} address {}: msc sector 0 read failed, status {:#010x}",
                info.address,
                status.0
            );
            return false;
        }
    };
    let pipe = RegistryPipe {
        registry: super::super::registry(),
        index: controller_index,
        address: info.address,
    };
    let lun = MscLun::adopted(pipe, info.address, interface, sectors, false);
    if !register_lun(lun) {
        crate::klog!(
            Debug,
            "usb",
            sos,
            "usb: port {path} address {}: no free LUN slot, not registered",
            info.address
        );
        return false;
    }
    crate::klog!(
        Debug,
        "usb",
        sos,
        "usb: port {path} address {}: msc lun {:#06x}:{:#06x}, {sectors} sectors of 512, removable, mbr {}",
        info.address,
        info.vendor,
        info.product,
        if mbr { "ok" } else { "missing" }
    );
    true
}
