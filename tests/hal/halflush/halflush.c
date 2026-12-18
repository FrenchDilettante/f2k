/*
 * halflush - hal.dll's common-buffer DMA round trip, from a driver:
 * HalGetAdapter, HalAllocateCommonBuffer, the buffer written and read
 * back by the processor, HalFlushCommonBuffer of the buffer, and
 * HalFreeCommonBuffer, with ntoskrnl's MmGetSystemRoutineAddress
 * resolving HalFlushCommonBuffer by name beside the call. The program is
 * the companion of halflush.sys (built beside it from halflushsys.c,
 * common/f2kd.h), which runs each section; the program loads it, prints
 * what it returns, and unloads it (common/f2kdhost.h).
 *
 * No transfer is started and no device is touched: the adapter is a
 * description of a 32-bit scatter/gather PCI bus master (as tests/hal/
 * dmabuf's), and the buffer is only written and read by the processor.
 *
 * HalFlushCommonBuffer has no Microsoft documentation, so the driver
 * writes its prototype as a plain fact on the owner's settled ruling (the
 * era hal.lib's _HalFlushCommonBuffer@20 decoration, cross-validated
 * against nine documented signatures in the same lib); the section
 * resolves the name through MmGetSystemRoutineAddress and then calls it on
 * the driver's own buffer, printing the return and a contents-unchanged
 * verdict.
 *
 * Sections (run all with no argument, or one by name):
 *
 *   flush      the adapter, one page's common buffer written and read
 *             back, HalFlushCommonBuffer resolved by name and called on
 *             the buffer (the return, the contents unchanged after the
 *             flush), the buffer freed
 *
 * Build (real Windows 2000 machine, MSVC 6 and the Windows 2000 DDK;
 * tests\build.bat halflush):
 *   cl /nologo /MD /I .. /DF2KT_SOURCE_CRC=0x%F2KT_CRC% halflush.c advapi32.lib
 *   and halflush.sys from halflushsys.c (tests\build.bat's :kernelmode)
 */

#define F2KD_NAME "halflush"
#include "../common/f2kt.h"
#include "../common/f2kdhost.h"

F2KD_SECTION(flush)

static const section_t sections[] = {
    { "flush", sec_flush, F2KT_ALWAYS },
    { NULL, NULL, 0 }
};

int main(int argc, char **argv)
{
    return run_sections("halflush", sections, argc, argv);
}
