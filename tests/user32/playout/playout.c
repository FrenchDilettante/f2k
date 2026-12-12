/*
 * playout - user32's process default layout pair: GetProcessDefaultLayout
 * reads the process's default layout flags, SetProcessDefaultLayout sets
 * them. (On Windows 2000 the pair is exported by user32, not kernel32.)
 *
 * Both are reached through GetProcAddress on user32, loaded with
 * LoadLibraryA("user32.dll") first and found already loaded with
 * GetModuleHandleA as the fallback, so the fixture still runs where the
 * DLL is not pre-loaded and where F2K lacks the exports (each block prints
 * "exported no" and stops: the red path stays testable). Every call's line
 * prints its return and, through leif(), the last error only where the call
 * failed; a failed call that leaves the sentinel prints "-", pinning that
 * it set no error.
 *
 * The returned flags print as which bits are set (LAYOUT_RTL, any other),
 * never as a raw value. Sections (run all with no argument, or one by name):
 *
 *   get     GetProcessDefaultLayout into a DWORD: the success shape and the
 *           returned flag bits; the red path, a NULL pointer, with the last
 *           error (ERROR_INVALID_PARAMETER, 87, expected) and the set/not-set
 *           discipline
 *   set     SetProcessDefaultLayout: set 0 and read back, set LAYOUT_RTL (1)
 *           and read back; the red path, invalid flag bits (0xFFFFFFFE), with
 *           the last error and a get before and after proving the refused
 *           set left the stored value unchanged; the original restored
 *   both    the pair together, one line per step: the default at start, set
 *           LAYOUT_RTL, get, restore the original, get again
 *
 * Build (real Windows 2000 machine, MSVC 6; tests\build.bat playout):
 *   cl /nologo /MD /I .. /DF2KT_SOURCE_CRC=0x%F2KT_CRC% playout.c
 */

#include "../common/f2kt.h"

/* MSVC 6's headers predate these. */
#ifndef LAYOUT_RTL
#define LAYOUT_RTL 1
#endif
#ifndef ERROR_INVALID_PARAMETER
#define ERROR_INVALID_PARAMETER 87
#endif

typedef BOOL (WINAPI *get_layout_fn)(DWORD *pdwDefaultLayout);
typedef BOOL (WINAPI *set_layout_fn)(DWORD dwDefaultLayout);

/* user32's module: LoadLibraryA loads it where it is not pre-loaded (a
 * console-subsystem program that imports nothing from it), GetModuleHandleA
 * finds it where it is; NULL where neither works. */
static HMODULE user32_module(void)
{
    HMODULE h = LoadLibraryA("user32.dll");
    if (h == NULL) {
        h = GetModuleHandleA("user32.dll");
    }
    return h;
}

/* Resolve one of the pair by name; returns NULL where user32 cannot be
 * found or the export is not there. Never calls GetProcAddress on a NULL
 * module. */
static get_layout_fn get_getter(void)
{
    HMODULE h = user32_module();
    return h == NULL ? NULL : (get_layout_fn)GetProcAddress(h, "GetProcessDefaultLayout");
}

static set_layout_fn get_setter(void)
{
    HMODULE h = user32_module();
    return h == NULL ? NULL : (set_layout_fn)GetProcAddress(h, "SetProcessDefaultLayout");
}

/* A layout value as its flag bits: which of LAYOUT_RTL and any other bit
 * are set, not the raw value. */
static void layout_bits(const char *what, DWORD v)
{
    line("%s: LAYOUT_RTL %s, other bits %s", what, yesno((v & LAYOUT_RTL) != 0),
         yesno((v & ~LAYOUT_RTL) != 0));
}

/* One GetProcessDefaultLayout call: the return, the error gated on the
 * failure, and the returned bits on success. */
static void get_line(const char *label, get_layout_fn get_layout, DWORD *out, int ok_to_bits)
{
    BOOL r;

    arm();
    r = get_layout(out);
    line("%s: ret=%d err=%s", label, r, leif(r == 0));
    if (ok_to_bits && r != 0) {
        layout_bits("  returned", *out);
    }
}

/* --- get ----------------------------------------------------------- */

static void sec_get(void)
{
    get_layout_fn get_layout;
    DWORD layout;
    DWORD le;
    BOOL r;

    get_layout = get_getter();
    line("GetProcessDefaultLayout: exported %s", yesno(get_layout != NULL));
    if (get_layout == NULL) {
        return;
    }

    layout = 0xFFFFFFFFu;
    get_line("GetProcessDefaultLayout(&layout)", get_layout, &layout, 1);

    /* The red path: a NULL pointer. */
    arm();
    r = get_layout(NULL);
    le = GetLastError();
    line("GetProcessDefaultLayout(NULL): ret=%d err=%s", r, leif_of(le, r == 0));
    line("  the error is ERROR_INVALID_PARAMETER (87): %s, the error was set: %s",
         yesno(r == 0 && le == ERROR_INVALID_PARAMETER), yesno(r == 0 && le != F2KT_UNTOUCHED));
}

/* --- set ----------------------------------------------------------- */

static void sec_set(void)
{
    set_layout_fn set_layout;
    get_layout_fn get_layout;
    DWORD original, before, after, layout;
    DWORD le;
    int ok_before, ok_after;
    BOOL r;

    set_layout = get_setter();
    get_layout = get_getter();
    line("SetProcessDefaultLayout: exported %s", yesno(set_layout != NULL));
    line("GetProcessDefaultLayout: exported %s", yesno(get_layout != NULL));
    if (set_layout == NULL || get_layout == NULL) {
        return;
    }

    /* The stored value at start, kept to restore at the end. */
    original = 0;
    get_line("GetProcessDefaultLayout, the value at start", get_layout, &original, 1);

    /* Green: set 0, then read back. */
    arm();
    r = set_layout(0);
    line("SetProcessDefaultLayout(0): ret=%d err=%s", r, leif(r == 0));
    layout = 0xFFFFFFFFu;
    get_line("GetProcessDefaultLayout, read back after set 0", get_layout, &layout, 1);

    /* Green: a valid nonzero layout, LAYOUT_RTL, then read back. */
    arm();
    r = set_layout(LAYOUT_RTL);
    line("SetProcessDefaultLayout(LAYOUT_RTL=1): ret=%d err=%s", r, leif(r == 0));
    layout = 0xFFFFFFFFu;
    get_line("GetProcessDefaultLayout, read back after set LAYOUT_RTL", get_layout, &layout, 1);

    /* The red path: invalid flag bits; the stored value must not change. */
    before = 0xFFFFFFFFu;
    arm();
    r = get_layout(&before);
    ok_before = r != 0;
    line("GetProcessDefaultLayout, before the refused set: ret=%d err=%s", r, leif(r == 0));
    arm();
    r = set_layout(0xFFFFFFFEu);
    le = GetLastError();
    line("SetProcessDefaultLayout(0xFFFFFFFE): ret=%d err=%s", r, leif_of(le, r == 0));
    line("  the error is ERROR_INVALID_PARAMETER (87): %s, the error was set: %s",
         yesno(r == 0 && le == ERROR_INVALID_PARAMETER), yesno(r == 0 && le != F2KT_UNTOUCHED));
    after = 0xEEEEEEEEu;
    arm();
    r = get_layout(&after);
    ok_after = r != 0;
    line("GetProcessDefaultLayout, after the refused set: ret=%d err=%s", r, leif(r == 0));
    line("  the refused set left the stored value unchanged: %s",
         yesno(ok_before && ok_after && before == after));

    /* Restore the original. */
    arm();
    r = set_layout(original);
    line("SetProcessDefaultLayout back to the original: ret=%d err=%s", r, leif(r == 0));
}

/* --- both ---------------------------------------------------------- */

static void sec_both(void)
{
    set_layout_fn set_layout;
    get_layout_fn get_layout;
    DWORD original, cur;
    BOOL r;

    set_layout = get_setter();
    get_layout = get_getter();
    line("GetProcessDefaultLayout: exported %s", yesno(get_layout != NULL));
    line("SetProcessDefaultLayout: exported %s", yesno(set_layout != NULL));
    if (set_layout == NULL || get_layout == NULL) {
        return;
    }

    original = 0xFFFFFFFFu;
    get_line("step 1, the default at start", get_layout, &original, 1);

    arm();
    r = set_layout(LAYOUT_RTL);
    line("step 2, SetProcessDefaultLayout(LAYOUT_RTL=1): ret=%d err=%s", r, leif(r == 0));

    cur = 0xFFFFFFFFu;
    get_line("step 3, GetProcessDefaultLayout after the set", get_layout, &cur, 1);

    arm();
    r = set_layout(original);
    line("step 4, SetProcessDefaultLayout back to the original: ret=%d err=%s", r, leif(r == 0));

    cur = 0xFFFFFFFFu;
    get_line("step 5, GetProcessDefaultLayout after the restore", get_layout, &cur, 1);
}

static const section_t sections[] = {
    { "get", sec_get, F2KT_ALWAYS },
    { "set", sec_set, F2KT_ALWAYS },
    { "both", sec_both, F2KT_ALWAYS },
    { NULL, NULL, 0 }
};

int main(int argc, char **argv)
{
    return run_sections("playout", sections, argc, argv);
}
