/*
 * halxlate - hal.dll's HalTranslateBusAddress, from a driver: the bus
 * address translated to a physical address, for the ISA and PCI buses.
 * The program is the companion of halxlate.sys (built beside it from
 * halxlatesys.c, common/f2kd.h), which runs each section; the program
 * loads it, prints what it returns, and unloads it (common/f2kdhost.h).
 *
 * HalTranslateBusAddress only computes an address: it maps nothing,
 * touches no hardware and starts no transfer, so the probes are safe on
 * any machine. Each translation prints relations only - the return, the
 * translated address the same as the bus address, the address space
 * unchanged - never an absolute translated value.
 *
 * Sections (run all with no argument, or one by name):
 *
 *   xlate      four translations (Isa and PCIBus, bus 0, memory space
 *             0xB8000 and port space 0x70): the return and the two
 *             relations
 *
 * Build (real Windows 2000 machine, MSVC 6 and the Windows 2000 DDK;
 * tests\build.bat halxlate):
 *   cl /nologo /MD /I .. /DF2KT_SOURCE_CRC=0x%F2KT_CRC% halxlate.c advapi32.lib
 *   and halxlate.sys from halxlatesys.c (tests\build.bat's :kernelmode)
 */

#define F2KD_NAME "halxlate"
#include "../common/f2kt.h"
#include "../common/f2kdhost.h"

F2KD_SECTION(xlate)

static const section_t sections[] = {
    { "xlate", sec_xlate, F2KT_ALWAYS },
    { NULL, NULL, 0 }
};

int main(int argc, char **argv)
{
    return run_sections("halxlate", sections, argc, argv);
}
