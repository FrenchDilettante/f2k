/*
 * irql - hal.dll's IRQL, spin lock and timing routines, from a driver:
 * KeGetCurrentIrql, KeRaiseIrql/KeLowerIrql (KfRaiseIrql/KfLowerIrql),
 * KeRaiseIrqlToDpcLevel, KeAcquireSpinLock/KeReleaseSpinLock
 * (KfAcquireSpinLock/KfReleaseSpinLock), KeAcquireSpinLockAtDpcLevel and
 * KeReleaseSpinLockFromDpcLevel, KeStallExecutionProcessor and
 * KeQueryPerformanceCounter; and ntoskrnl's KeQueryTimeIncrement,
 * KeQueryTickCount and KeDelayExecutionThread beside them. The program
 * is the companion of irql.sys (built beside it from irqlsys.c,
 * common/f2kd.h), which runs each section; the program loads it, prints
 * what it returns, and unloads it (common/f2kdhost.h).
 *
 * IRQLs print as values. Timings print as verdicts against bands wide
 * enough for a virtual machine's: the counter's frequency and the clock's
 * time increment are the capture machine's HAL's (the 8254's 1193182 Hz
 * or the ACPI timer's 3579545 Hz; 10.0144 ms or 15.625 ms), so each also
 * prints on a line of its own that fixture.toml masks. The lock word's
 * state while held depends on the kernel's build (a uniprocessor kernel
 * never writes it): its line is masked too.
 *
 * Sections (run all with no argument, or one by name):
 *
 *   irql      KeGetCurrentIrql at the dispatch; KeRaiseIrql to APC_LEVEL,
 *             DISPATCH_LEVEL (twice), 12 and HIGH_LEVEL, each one's old
 *             IRQL and the IRQL after, then KeLowerIrql back step by
 *             step; KeRaiseIrqlToDpcLevel at PASSIVE_LEVEL and APC_LEVEL;
 *             PROFILE_LEVEL and CLOCK2_LEVEL
 *   spinlock  KeInitializeSpinLock's lock word; KeAcquireSpinLock and
 *             KeReleaseSpinLock at PASSIVE_LEVEL, APC_LEVEL and
 *             DISPATCH_LEVEL (old IRQL, IRQL, the lock word);
 *             KeAcquireSpinLockAtDpcLevel and
 *             KeReleaseSpinLockFromDpcLevel; two locks nested
 *   stall     KeStallExecutionProcessor of 0, 1, 50, 1000 and 10000 us
 *             against KeQueryPerformanceCounter: at least the time asked,
 *             under ten times it and 20 ms
 *   counter   KeQueryPerformanceCounter's frequency (at least 1 MHz, the
 *             same twice, the value: masked), 1000 reads never going
 *             backwards, and a 100 ms wait's counts against its ticks
 *   ticks     KeQueryTimeIncrement (in 1-20 ms; the value: masked), and
 *             KeQueryTickCount twice at once and across a 100 ms wait
 *
 * Build (real Windows 2000 machine, MSVC 6 and the Windows 2000 DDK;
 * tests\build.bat irql):
 *   cl /nologo /MD /I .. /DF2KT_SOURCE_CRC=0x%F2KT_CRC% irql.c advapi32.lib
 *   and irql.sys from irqlsys.c (tests\build.bat's :kernelmode)
 */

#define F2KD_NAME "irql"
#include "../common/f2kt.h"
#include "../common/f2kdhost.h"

F2KD_SECTION(irql)
F2KD_SECTION(spinlock)
F2KD_SECTION(stall)
F2KD_SECTION(counter)
F2KD_SECTION(ticks)

static const section_t sections[] = {
    { "irql", sec_irql, F2KT_ALWAYS },
    { "spinlock", sec_spinlock, F2KT_ALWAYS },
    { "stall", sec_stall, F2KT_ALWAYS },
    { "counter", sec_counter, F2KT_ALWAYS },
    { "ticks", sec_ticks, F2KT_ALWAYS },
    { NULL, NULL, 0 }
};

int main(int argc, char **argv)
{
    return run_sections("irql", sections, argc, argv);
}
