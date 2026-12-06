/*
 * mmio - ntoskrnl's I/O space mapping and register accessors, from a
 * driver: MmMapIoSpace and MmUnmapIoSpace, MmGetPhysicalAddress, and
 * READ_REGISTER_* and WRITE_REGISTER_* (UCHAR, USHORT, ULONG and their
 * BUFFER forms), which Windows 2000 exports from ntoskrnl.exe, not from
 * hal.dll, on x86. The program is the companion of mmio.sys (built beside
 * it from mmiosys.c, common/f2kd.h), which runs each section; the program
 * loads it, prints what it returns, and unloads it (common/f2kdhost.h).
 *
 * The accessors are pinned over RAM, which every machine has: a page of
 * the driver's nonpaged pool mapped a second time at its physical address
 * by MmMapIoSpace, each write through one mapping read back through the
 * other. Device memory is touched once, in lfb: one dword of the
 * display's frame buffer, saved, written, read back and restored at once
 * (VirtualBox's and QEMU's display devices differ; it prints relations
 * only). No address prints.
 *
 * Sections (run all with no argument, or one by name):
 *
 *   ram     a page of nonpaged pool (page-aligned?), MmMapIoSpace of its
 *           physical page with MmCached (another virtual address,
 *           MmGetPhysicalAddress of it the page's); READ_REGISTER_ULONG,
 *           _USHORT and _UCHAR against the pool, WRITE_REGISTER_ULONG,
 *           _USHORT and _UCHAR seen in the pool, the BUFFER forms both
 *           ways; MmUnmapIoSpace
 *   offset  MmMapIoSpace of the page + 0x10, 16 bytes: the mapping's
 *           byte offset, and the dword there
 *   phys    MmGetPhysicalAddress of a local on the kernel stack, a global
 *           of the driver's image and nonpaged pool (non-zero, the same
 *           byte offset), and of NULL (0)
 *   lfb     the first display device on bus 0 (HalGetBusData), its first
 *           memory BAR (assigned, decoding on), MmMapIoSpace of the BAR +
 *           512 KiB with MmNonCached, MmGetPhysicalAddress of it, and a
 *           dword written, read back and restored
 *
 * Build (real Windows 2000 machine, MSVC 6 and the Windows 2000 DDK;
 * tests\build.bat mmio):
 *   cl /nologo /MD /I .. /DF2KT_SOURCE_CRC=0x%F2KT_CRC% mmio.c advapi32.lib
 *   and mmio.sys from mmiosys.c (tests\build.bat's :kernelmode)
 */

#define F2KD_NAME "mmio"
#include "../common/f2kt.h"
#include "../common/f2kdhost.h"

F2KD_SECTION(ram)
F2KD_SECTION(offset)
F2KD_SECTION(phys)
F2KD_SECTION(lfb)

static const section_t sections[] = {
    { "ram", sec_ram, F2KT_ALWAYS },
    { "offset", sec_offset, F2KT_ALWAYS },
    { "phys", sec_phys, F2KT_ALWAYS },
    { "lfb", sec_lfb, F2KT_ALWAYS },
    { NULL, NULL, 0 }
};

int main(int argc, char **argv)
{
    return run_sections("mmio", sections, argc, argv);
}
