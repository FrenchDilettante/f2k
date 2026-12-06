/*
 * halvec - hal.dll's HalGetInterruptVector, from a driver: the system
 * vector, the device IRQL and the affinity the HAL computes for a bus
 * type, bus and level. It only computes: the driver never connects an
 * interrupt. The program is the companion of halvec.sys (built beside it
 * from halvecsys.c, common/f2kd.h), which runs each section; the program
 * loads it, prints what it returns, and unloads it (common/f2kdhost.h).
 *
 * The capture machine's HAL decides the mapping: the 8259 HALs ("Standard
 * PC", "ACPI PC") give level n vector 0x30 + n and IRQL 27 - n; the APIC
 * HALs ("MPS Multiprocessor PC", "ACPI Multiprocessor PC") allocate a
 * vector in a priority class the first time a level is asked for, so
 * theirs depend on what the boot's drivers asked for first. The corpus
 * takes it on the multiprocessor VM run with 1 CPU (timing's hal section
 * names its HAL). A level's vector and IRQL print as values; the
 * affinity as the active
 * processors or not; a real device's interrupt line, which differs
 * between VirtualBox and QEMU, only through relations. Irql and Affinity
 * are armed with sentinels before each call: "untouched" when the HAL
 * left them.
 *
 * Sections (run all with no argument, or one by name):
 *
 *   isa       Isa, bus 0, levels 0-15 (BusInterruptVector = the level):
 *             each one's vector, IRQL and affinity; then how many it
 *             maps and whether each mapped one is vector 0x30 + level,
 *             IRQL 27 - level, IRQL 28 - level (the 8259 HALs'); and
 *             whether each is in 0x50-0xCF, IRQL vector / 16 - 1, a
 *             vector no other level has (the APIC HALs')
 *   internal  the same for Internal, bus 0
 *   pci       the same for PCIBus, bus 0; then the first function on bus
 *             0 with an interrupt pin and a line 1-15 (HalGetBusData):
 *             whether there is one, and its line's vector and IRQL as
 *             relations to the line and to Isa's for the same level
 *   absent    PCIBus bus 255, Isa bus 1, Eisa and MicroChannel bus 0
 *             (none exists): the vector, IRQL and affinity
 *
 * Build (real Windows 2000 machine, MSVC 6 and the Windows 2000 DDK;
 * tests\build.bat halvec):
 *   cl /nologo /MD /I .. /DF2KT_SOURCE_CRC=0x%F2KT_CRC% halvec.c advapi32.lib
 *   and halvec.sys from halvecsys.c (tests\build.bat's :kernelmode)
 */

#define F2KD_NAME "halvec"
#include "../common/f2kt.h"
#include "../common/f2kdhost.h"

F2KD_SECTION(isa)
F2KD_SECTION(internal)
F2KD_SECTION(pci)
F2KD_SECTION(absent)

static const section_t sections[] = {
    { "isa", sec_isa, F2KT_ALWAYS },
    { "internal", sec_internal, F2KT_ALWAYS },
    { "pci", sec_pci, F2KT_ALWAYS },
    { "absent", sec_absent, F2KT_ALWAYS },
    { NULL, NULL, 0 }
};

int main(int argc, char **argv)
{
    return run_sections("halvec", sections, argc, argv);
}
