/*
 * halsetbd - hal.dll's HalSetBusData, from a driver: the bus-data write
 * that starts at offset 0, over PCI configuration space. The program is
 * the companion of halsetbd.sys (built beside it from halsetbdsys.c,
 * common/f2kd.h), which runs the section; the program loads it, prints
 * what it returns, and unloads it (common/f2kdhost.h).
 *
 * The only bytes written are a present function's read-only ID
 * registers, read first and written back unchanged (the same shape
 * tests/hal/halbus captures for HalSetBusDataByOffset); everything else
 * reaches no device (a length of 0, an empty slot, a function that does
 * not exist, a bus that does not exist). The command register, the BARs
 * and the CMOS are never written. Devices are picked by what they are,
 * so the section prints alike on VirtualBox's and QEMU's buses; no id,
 * class or slot prints.
 *
 * Sections (run all with no argument, or one by name):
 *
 *   setbus   the first device on bus 0: its 4 ID bytes read, written
 *            back through HalSetBusData and read back unchanged, then
 *            2 bytes and 0 bytes; an empty slot, the function 1 of a
 *            single-function device, and bus 255: the returns
 *
 * Build (real Windows 2000 machine, MSVC 6 and the Windows 2000 DDK;
 * tests\build.bat halsetbd):
 *   cl /nologo /MD /I .. /DF2KT_SOURCE_CRC=0x%F2KT_CRC% halsetbd.c advapi32.lib
 *   and halsetbd.sys from halsetbdsys.c (tests\build.bat's :kernelmode)
 */

#define F2KD_NAME "halsetbd"
#include "../common/f2kt.h"
#include "../common/f2kdhost.h"

F2KD_SECTION(setbus)

static const section_t sections[] = {
    { "setbus", sec_setbus, F2KT_ALWAYS },
    { NULL, NULL, 0 }
};

int main(int argc, char **argv)
{
    return run_sections("halsetbd", sections, argc, argv);
}
