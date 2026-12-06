/*
 * dmabuf - hal.dll's DMA routines for a bus-master device, from a
 * driver: HalGetAdapter for a 32-bit scatter/gather PCI bus master (its
 * map register count), HalAllocateCommonBuffer of several sizes, cached
 * and not, each buffer's pages seen through ntoskrnl's
 * MmGetPhysicalAddress, HalFreeCommonBuffer with its five parameters, and
 * HalGetDmaAlignmentRequirement. No transfer is started and no device
 * touched. The program is the companion of dmabuf.sys (built beside it
 * from dmabufsys.c, common/f2kd.h), which runs each section; the program
 * loads it, prints what it returns, and unloads it (common/f2kdhost.h).
 *
 * Addresses print as relations: page-aligned, the logical address the
 * physical one, physically contiguous page by page, below 4 GiB. The
 * capture machine needs no memory above 4 GiB (a virtual machine with
 * less RAM has none).
 *
 * Sections (run all with no argument, or one by name):
 *
 *   adapter  HalGetAdapter with MaximumLength 4 KiB, 64 KiB and 1 MiB:
 *            the adapter (NULL or not) and the map register count
 *   common   HalAllocateCommonBuffer of 1 byte, 1 page, 3 pages and
 *            64 KiB, CacheEnabled TRUE then FALSE: the buffer, its
 *            virtual and logical addresses page-aligned, the logical
 *            address the virtual one's physical address, its pages
 *            physically contiguous and below 4 GiB, its bytes written and
 *            read back; HalFreeCommonBuffer
 *   small    two 16-byte common buffers at once: whether they share a
 *            page
 *   align    HalGetDmaAlignmentRequirement (on x86 the DDK's constant 1),
 *            and the driver's device's AlignmentRequirement against it
 *
 * Build (real Windows 2000 machine, MSVC 6 and the Windows 2000 DDK;
 * tests\build.bat dmabuf):
 *   cl /nologo /MD /I .. /DF2KT_SOURCE_CRC=0x%F2KT_CRC% dmabuf.c advapi32.lib
 *   and dmabuf.sys from dmabufsys.c (tests\build.bat's :kernelmode)
 */

#define F2KD_NAME "dmabuf"
#include "../common/f2kt.h"
#include "../common/f2kdhost.h"

F2KD_SECTION(adapter)
F2KD_SECTION(common)
F2KD_SECTION(small)
F2KD_SECTION(align)

static const section_t sections[] = {
    { "adapter", sec_adapter, F2KT_ALWAYS },
    { "common", sec_common, F2KT_ALWAYS },
    { "small", sec_small, F2KT_ALWAYS },
    { "align", sec_align, F2KT_ALWAYS },
    { NULL, NULL, 0 }
};

int main(int argc, char **argv)
{
    return run_sections("dmabuf", sections, argc, argv);
}
