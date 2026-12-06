/*
 * timing - which HAL runs and the timing answers it gives, from a driver
 * and from user mode: hal.dll's original file name, ntoskrnl's
 * KeQueryTimeIncrement, hal.dll's KeQueryPerformanceCounter (its
 * frequency), the clock tick's length measured by the counter across
 * KeQueryTickCount's steps, KeStallExecutionProcessor against the counter,
 * and NtQueryTimerResolution and GetSystemTimeAdjustment beside them. The
 * HAL plan's slices A5 and T1 take the tick, the counter's source and the
 * stall's accuracy from it. The program is the companion of timing.sys
 * (built beside it from timingsys.c, common/f2kd.h), which runs the
 * driver's sections; the program loads it, prints what it returns, and
 * unloads it (common/f2kdhost.h). The hal and resolution sections run in
 * the program alone.
 *
 * What the HAL alone decides prints as a value (its file name, the time
 * increment, the timer resolution's bounds); the counter's frequency as
 * the source it matches (the ACPI PM timer's 3579545 Hz, the 8254's
 * 1193182 Hz, or over 100 MHz: a processor's time-stamp counter), its
 * value on a line of its own that fixture.toml masks; measured times as
 * verdicts against bands, their values on masked lines too.
 *
 * Sections (run all with no argument, or one by name):
 *
 *   hal         %SystemRoot%\system32\hal.dll's version resource: its
 *               OriginalFilename (halmacpi.dll, halmps.dll, halaacpi.dll,
 *               halacpi.dll, hal.dll...), read through version.dll
 *   increment   KeQueryTimeIncrement: the value, and whether it is
 *               10.0144 ms or 15.625 ms
 *   counter     KeQueryPerformanceCounter's frequency: the source it
 *               matches, fits 32 bits, the same twice (the value: masked)
 *   tick        the counter across 10 steps of KeQueryTickCount, from a
 *               step's edge: each step one tick, the ten within 5% and
 *               within 1% of 10 times KeQueryTimeIncrement (one tick's
 *               measured length: masked)
 *   stall       KeStallExecutionProcessor of 10, 100, 1000 and 10000 us
 *               against the counter: at least the time asked, within 1.1
 *               times it plus 20 us, within 1.5 times it plus 100 us (what
 *               it took: masked)
 *   resolution  ntdll's NtQueryTimerResolution (the maximum and minimum,
 *               the current one between them and the maximum or not) and
 *               GetSystemTimeAdjustment's increment against them
 *
 * Build (real Windows 2000 machine, MSVC 6 and the Windows 2000 DDK;
 * tests\build.bat timing):
 *   cl /nologo /MD /I .. /DF2KT_SOURCE_CRC=0x%F2KT_CRC% timing.c advapi32.lib
 *   and timing.sys from timingsys.c (tests\build.bat's :kernelmode)
 */

#define F2KD_NAME "timing"
#include "../common/f2kt.h"
#include "../common/f2kdhost.h"

F2KD_SECTION(increment)
F2KD_SECTION(counter)
F2KD_SECTION(tick)
F2KD_SECTION(stall)

typedef DWORD (WINAPI *size_fn)(LPSTR, LPDWORD);
typedef BOOL (WINAPI *info_fn)(LPSTR, DWORD, DWORD, LPVOID);
typedef BOOL (WINAPI *query_fn)(LPVOID, LPSTR, LPVOID *, PUINT);
typedef LONG (WINAPI *resolution_fn)(PULONG, PULONG, PULONG);

/* hal.dll's OriginalFilename: version.dll reached through GetProcAddress,
 * so the program loads where it is missing. */
static void sec_hal(void)
{
    static char data[65536];
    char path[MAX_PATH + 16];
    char key[64];
    HMODULE version;
    size_fn size_of;
    info_fn info_of;
    query_fn query;
    DWORD ignored = 0;
    DWORD size;
    WORD *translation = NULL;
    char *name = NULL;
    UINT length = 0;

    version = LoadLibraryA("version.dll");
    if (version == NULL) {
        line("LoadLibraryA(version.dll): err=%lu", GetLastError());
        return;
    }
    size_of = (size_fn)GetProcAddress(version, "GetFileVersionInfoSizeA");
    info_of = (info_fn)GetProcAddress(version, "GetFileVersionInfoA");
    query = (query_fn)GetProcAddress(version, "VerQueryValueA");
    if (size_of == NULL || info_of == NULL || query == NULL) {
        line("version.dll's GetFileVersionInfoSizeA, GetFileVersionInfoA, VerQueryValueA: %s, %s, %s",
             size_of ? "found" : "missing", info_of ? "found" : "missing", query ? "found" : "missing");
        FreeLibrary(version);
        return;
    }
    GetSystemDirectoryA(path, MAX_PATH);
    strcat(path, "\\hal.dll");
    arm();
    size = size_of(path, &ignored);
    if (size == 0 || size > sizeof data) {
        line("GetFileVersionInfoSizeA(system32\\hal.dll): %lu, err=%s", size, leif(size == 0));
        FreeLibrary(version);
        return;
    }
    if (!info_of(path, 0, size, data)) {
        line("GetFileVersionInfoA(system32\\hal.dll): err=%lu", GetLastError());
        FreeLibrary(version);
        return;
    }
    if (!query(data, "\\VarFileInfo\\Translation", (LPVOID *)&translation, &length) || length < 4) {
        line("VerQueryValueA(\\VarFileInfo\\Translation): none");
        FreeLibrary(version);
        return;
    }
    sprintf(key, "\\StringFileInfo\\%04x%04x\\OriginalFilename", translation[0], translation[1]);
    if (!query(data, key, (LPVOID *)&name, &length) || name == NULL) {
        line("VerQueryValueA(OriginalFilename): none");
    } else {
        line("system32\\hal.dll's OriginalFilename: %s", name);
    }
    FreeLibrary(version);
}

/* ntdll's timer resolution and kernel32's time adjustment, in 100 ns
 * units. */
static void sec_resolution(void)
{
    resolution_fn query_resolution;
    ULONG maximum = 0, minimum = 0, current = 0;
    LONG status;
    DWORD adjustment = 0, increment = 0;
    BOOL disabled = FALSE;
    BOOL ret;

    query_resolution = (resolution_fn)GetProcAddress(GetModuleHandleA("ntdll.dll"), "NtQueryTimerResolution");
    if (query_resolution == NULL) {
        line("ntdll's NtQueryTimerResolution: missing");
    } else {
        status = query_resolution(&maximum, &minimum, &current);
        line("NtQueryTimerResolution: status=0x%08lX, maximum=%lu, minimum=%lu", (ULONG)status, maximum, minimum);
        line("  the current one between them: %s, the maximum: %s",
             yesno(current >= minimum && current <= maximum), yesno(current == maximum));
    }
    arm();
    ret = GetSystemTimeAdjustment(&adjustment, &increment, &disabled);
    line("GetSystemTimeAdjustment: ret=%d err=%s, increment=%lu, the adjustment disabled: %s", ret, leif(ret == 0),
         increment, yesno(disabled));
    line("  its increment the timer resolution's maximum: %s, its adjustment the increment: %s",
         yesno(increment == maximum), yesno(adjustment == increment));
}

static const section_t sections[] = {
    { "hal", sec_hal, F2KT_ALWAYS },
    { "increment", sec_increment, F2KT_ALWAYS },
    { "counter", sec_counter, F2KT_ALWAYS },
    { "tick", sec_tick, F2KT_ALWAYS },
    { "stall", sec_stall, F2KT_ALWAYS },
    { "resolution", sec_resolution, F2KT_ALWAYS },
    { NULL, NULL, 0 }
};

int main(int argc, char **argv)
{
    return run_sections("timing", sections, argc, argv);
}
