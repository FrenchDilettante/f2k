/*
 * mmiosys.c - mmio's driver, mmio.sys: ntoskrnl's MmMapIoSpace,
 * MmUnmapIoSpace and MmGetPhysicalAddress, and the register accessors
 * READ_REGISTER_* and WRITE_REGISTER_* (UCHAR, USHORT, ULONG, and their
 * BUFFER forms), which Windows 2000 exports from ntoskrnl on x86. mmio.c,
 * the companion program, describes the sections (common/f2kd.h, the
 * protocol).
 *
 * The accessors run over memory that is safe on any machine: a page of
 * the driver's own nonpaged pool, mapped a second time by MmMapIoSpace at
 * its physical address, so every write lands in the driver's own page
 * and is read back through the other mapping. The one device touched is
 * the display's frame buffer (the first memory BAR of the first display
 * device on bus 0, found with HalGetBusData): one dword 512 KiB in, saved,
 * written, read back and restored at once, a few pixels at worst for a
 * few microseconds; it prints only relations, as the display device, its
 * BARs and its addresses differ between VirtualBox and QEMU.
 *
 * Build: tests\build.bat mmio (its :kernelmode label: cl /Gz ... mmiosys.c,
 * link /DRIVER ... ntoskrnl.lib hal.lib /OUT:mmio.sys)
 */

#define F2KD_NAME "mmio"
#include "../common/f2kd.h"

#define TAG 0x644B3246ul    /* "F2Kd" in memory, as pool tags read */

/* A global of the driver's image, for MmGetPhysicalAddress. */
static ULONG image_global = 0x600DF00D;

/* --- RAM, mapped twice ----------------------------------------------- */

static void sec_ram(void)
{
    PULONG pool;
    PHYSICAL_ADDRESS physical;
    PHYSICAL_ADDRESS mapped_physical;
    PUCHAR map;
    ULONG longs[8];
    USHORT shorts[8];
    UCHAR bytes[8];
    ULONG i;
    int same;

    pool = (PULONG)ExAllocatePoolWithTag(NonPagedPool, PAGE_SIZE, TAG);
    line("a page of nonpaged pool: %s, page-aligned: %s", pool != NULL ? "allocated" : "NULL",
         yesno(pool != NULL && BYTE_OFFSET(pool) == 0));
    if (pool == NULL) {
        return;
    }
    for (i = 0; i < PAGE_SIZE / sizeof(ULONG); i++) {
        pool[i] = 0x01010101 * (i & 0xFF) ^ 0xA5C3E10F;
    }
    physical = MmGetPhysicalAddress(pool);
    map = (PUCHAR)MmMapIoSpace(physical, PAGE_SIZE, MmCached);
    line("MmMapIoSpace(the page's physical address, 1 page, MmCached): %s, another virtual address: %s",
         map != NULL ? "mapped" : "NULL", yesno(map != NULL && map != (PUCHAR)pool));
    if (map == NULL) {
        ExFreePool(pool);
        return;
    }
    mapped_physical = MmGetPhysicalAddress(map);
    line("MmGetPhysicalAddress(the mapping): the page's: %s", yesno(mapped_physical.QuadPart == physical.QuadPart));

    line("READ_REGISTER_ULONG: the pool's dword: %s", yesno(READ_REGISTER_ULONG((PULONG)map + 1) == pool[1]));
    line("READ_REGISTER_USHORT: the pool's word: %s",
         yesno(READ_REGISTER_USHORT((PUSHORT)map + 3) == ((PUSHORT)pool)[3]));
    line("READ_REGISTER_UCHAR: the pool's byte: %s", yesno(READ_REGISTER_UCHAR(map + 5) == ((PUCHAR)pool)[5]));

    WRITE_REGISTER_ULONG((PULONG)map + 2, 0x12345678);
    line("WRITE_REGISTER_ULONG: the pool sees it: %s", yesno(pool[2] == 0x12345678));
    WRITE_REGISTER_USHORT((PUSHORT)map + 7, 0xBEEF);
    line("WRITE_REGISTER_USHORT: the pool sees it: %s, its neighbours unchanged: %s",
         yesno(((PUSHORT)pool)[7] == 0xBEEF), yesno(((PUSHORT)pool)[6] == (USHORT)pool[3]));
    WRITE_REGISTER_UCHAR(map + 17, 0x5A);
    line("WRITE_REGISTER_UCHAR: the pool sees it: %s", yesno(((PUCHAR)pool)[17] == 0x5A));

    READ_REGISTER_BUFFER_ULONG((PULONG)map + 16, longs, 8);
    READ_REGISTER_BUFFER_USHORT((PUSHORT)map + 64, shorts, 8);
    READ_REGISTER_BUFFER_UCHAR(map + 200, bytes, 8);
    line("READ_REGISTER_BUFFER_ULONG/USHORT/UCHAR (8 each): the pool's: %s, %s, %s",
         yesno(RtlCompareMemory(longs, pool + 16, sizeof longs) == sizeof longs),
         yesno(RtlCompareMemory(shorts, (PUSHORT)pool + 64, sizeof shorts) == sizeof shorts),
         yesno(RtlCompareMemory(bytes, (PUCHAR)pool + 200, sizeof bytes) == sizeof bytes));

    for (i = 0; i < 8; i++) {
        longs[i] = 0xC0DE0000 + i;
        shorts[i] = (USHORT)(0xD00 + i);
        bytes[i] = (UCHAR)(0xE0 + i);
    }
    WRITE_REGISTER_BUFFER_ULONG((PULONG)map + 256, longs, 8);
    WRITE_REGISTER_BUFFER_USHORT((PUSHORT)map + 1024, shorts, 8);
    WRITE_REGISTER_BUFFER_UCHAR(map + 3000, bytes, 8);
    same = RtlCompareMemory(longs, pool + 256, sizeof longs) == sizeof longs;
    line("WRITE_REGISTER_BUFFER_ULONG/USHORT/UCHAR (8 each): the pool sees them: %s, %s, %s", yesno(same),
         yesno(RtlCompareMemory(shorts, (PUSHORT)pool + 1024, sizeof shorts) == sizeof shorts),
         yesno(RtlCompareMemory(bytes, (PUCHAR)pool + 3000, sizeof bytes) == sizeof bytes));

    MmUnmapIoSpace(map, PAGE_SIZE);
    line("MmUnmapIoSpace: returned; the pool's page intact: %s", yesno(pool[2] == 0x12345678));
    ExFreePool(pool);
}

/* A mapping that starts inside a page keeps the byte offset. */
static void sec_offset(void)
{
    PULONG pool;
    PHYSICAL_ADDRESS physical;
    PUCHAR map;

    pool = (PULONG)ExAllocatePoolWithTag(NonPagedPool, PAGE_SIZE, TAG);
    if (pool == NULL) {
        line("a page of nonpaged pool: NULL");
        return;
    }
    pool[4] = 0xFEEDFACE;
    physical = MmGetPhysicalAddress(pool);
    physical.QuadPart += 0x10;
    map = (PUCHAR)MmMapIoSpace(physical, 16, MmCached);
    line("MmMapIoSpace(the page + 0x10, 16 bytes, MmCached): %s", map != NULL ? "mapped" : "NULL");
    if (map != NULL) {
        line("  its byte offset in the page: 0x%03lX, the dword there the pool's: %s", BYTE_OFFSET(map),
             yesno(READ_REGISTER_ULONG((PULONG)map) == 0xFEEDFACE));
        MmUnmapIoSpace(map, 16);
    }
    ExFreePool(pool);
}

/* MmGetPhysicalAddress of the driver's own kinds of memory. */
static void sec_phys(void)
{
    ULONG local = 0;
    PVOID pool = ExAllocatePoolWithTag(NonPagedPool, 64, TAG);
    PHYSICAL_ADDRESS p;

    p = MmGetPhysicalAddress(&local);
    line("MmGetPhysicalAddress(a local, on the kernel stack): non-zero: %s, the same byte offset: %s",
         yesno(p.QuadPart != 0), yesno((p.LowPart & (PAGE_SIZE - 1)) == BYTE_OFFSET(&local)));
    p = MmGetPhysicalAddress(&image_global);
    line("MmGetPhysicalAddress(a global of the driver's image): non-zero: %s, the same byte offset: %s",
         yesno(p.QuadPart != 0), yesno((p.LowPart & (PAGE_SIZE - 1)) == BYTE_OFFSET(&image_global)));
    if (pool != NULL) {
        p = MmGetPhysicalAddress(pool);
        line("MmGetPhysicalAddress(nonpaged pool): non-zero: %s, the same byte offset: %s",
             yesno(p.QuadPart != 0), yesno((p.LowPart & (PAGE_SIZE - 1)) == BYTE_OFFSET(pool)));
        ExFreePool(pool);
    }
    p = MmGetPhysicalAddress(NULL);
    line("MmGetPhysicalAddress(NULL, mapped nowhere): 0: %s", yesno(p.QuadPart == 0));
}

/* --- The display's frame buffer -------------------------------------- */

static void sec_lfb(void)
{
    PCI_COMMON_CONFIG config;
    PCI_SLOT_NUMBER slot;
    ULONG device;
    ULONG function;
    ULONG functions;
    ULONG got;
    ULONG bar = 0;
    ULONG i;
    int found = 0;
    PHYSICAL_ADDRESS physical;
    PHYSICAL_ADDRESS mapped_physical;
    PULONG map;
    PULONG p;
    ULONG saved, back, restored;

    for (device = 0; device < PCI_MAX_DEVICES && !found; device++) {
        functions = 1;
        for (function = 0; function < functions && !found; function++) {
            slot.u.AsULONG = 0;
            slot.u.bits.DeviceNumber = device;
            slot.u.bits.FunctionNumber = function;
            got = HalGetBusData(PCIConfiguration, 0, slot.u.AsULONG, &config, PCI_COMMON_HDR_LENGTH);
            if (got < PCI_COMMON_HDR_LENGTH || config.VendorID == PCI_INVALID_VENDORID) {
                continue;
            }
            if (function == 0 && (config.HeaderType & PCI_MULTIFUNCTION)) {
                functions = PCI_MAX_FUNCTION;
            }
            found = config.BaseClass == PCI_CLASS_DISPLAY_CTLR && (config.HeaderType & 0x7F) == PCI_DEVICE_TYPE;
        }
    }
    line("a display device on bus 0: %s", yesno(found));
    if (!found) {
        return;
    }
    /* Its first memory BAR, 32-bit (or 64-bit below 4 GiB). */
    for (i = 0; i < PCI_TYPE0_ADDRESSES; i++) {
        ULONG value = config.u.type0.BaseAddresses[i];
        if (value == 0 || (value & PCI_ADDRESS_IO_SPACE)) {
            continue;
        }
        if ((value & PCI_ADDRESS_MEMORY_TYPE_MASK) == PCI_TYPE_64BIT
            && (i + 1 >= PCI_TYPE0_ADDRESSES || config.u.type0.BaseAddresses[i + 1] != 0)) {
            break;
        }
        bar = value & PCI_ADDRESS_MEMORY_ADDRESS_MASK;
        break;
    }
    line("  a memory BAR below 4 GiB, assigned above 1 MiB: %s, memory decoding on: %s", yesno(bar >= 0x100000),
         yesno((config.Command & PCI_ENABLE_MEMORY_SPACE) != 0));
    if (bar < 0x100000 || !(config.Command & PCI_ENABLE_MEMORY_SPACE)) {
        return;
    }
    physical.QuadPart = bar + 0x80000;
    map = (PULONG)MmMapIoSpace(physical, PAGE_SIZE, MmNonCached);
    line("  MmMapIoSpace(the BAR + 512 KiB, 1 page, MmNonCached): %s", map != NULL ? "mapped" : "NULL");
    if (map == NULL) {
        return;
    }
    mapped_physical = MmGetPhysicalAddress(map);
    p = map + 0x3F0 / sizeof(ULONG);
    saved = READ_REGISTER_ULONG(p);
    WRITE_REGISTER_ULONG(p, saved ^ 0x5AA5C33C);
    back = READ_REGISTER_ULONG(p);
    WRITE_REGISTER_ULONG(p, saved);
    restored = READ_REGISTER_ULONG(p);
    MmUnmapIoSpace(map, PAGE_SIZE);
    line("  MmGetPhysicalAddress(the mapping): the BAR + 512 KiB: %s",
         yesno(mapped_physical.QuadPart == physical.QuadPart));
    line("  a dword written and read back: %s, restored: %s", yesno(back == (saved ^ 0x5AA5C33C)),
         yesno(restored == saved));
}

static const f2kd_section_t sections[] = {
    { "ram", sec_ram },
    { "offset", sec_offset },
    { "phys", sec_phys },
    { "lfb", sec_lfb },
    { NULL, NULL }
};

F2KD_FIXTURE(sections, NULL, NULL, NULL, NULL)
