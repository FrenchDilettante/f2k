/*
 * wrkarea - the work area a taskbar reserves and publishes:
 * SystemParametersInfoA/W SPI_GETWORKAREA and SPI_SETWORKAREA - the
 * set and its read-back, the refusals (a reversed rectangle, one
 * partly or wholly outside the screen, a NULL rectangle), the
 * uiParam and fWinIni variants, and the restore of the original.
 *
 * Every export observed is reached through GetProcAddress: a missing
 * one prints "<Name>: absent" and ends its section only. GetSystemMetrics,
 * which F2K has, is imported.
 *
 * No coordinate of the machine's own work area is printed: the
 * original is only compared against (equals the screen, smaller than
 * it, unchanged after a refused set). The rectangles the fixture sets
 * are its own, derived from GetSystemMetrics, so the lines are the
 * same on any machine. Every set the fixture makes is restored before
 * its section ends, and fWinIni is never SPIF_UPDATEINIFILE, so the
 * capture machine's profile is not written.
 *
 * Sections (run all with no argument, or one by name):
 *
 *   getset   SPI_GETWORKAREA A and W (the return, the error, whether
 *            the rect equals the screen's and whether it is smaller);
 *            SPI_SETWORKAREA A and W of the fixture's inset rect (the
 *            screen minus 40 pixels at the bottom), each read back
 *            through SPI_GETWORKAREA (equals the set rect?); the
 *            original restored through A and read back
 *   invalid  SPI_SETWORKAREA of a reversed rect (right<left, then
 *            bottom<top), of a rect partly outside the screen
 *            (left=-10), of a rect wholly outside, and of a NULL
 *            rect; after each, SPI_GETWORKAREA against the original
 *            (unchanged?); the original restored at the end
 *   flags    SPI_SETWORKAREA of the inset rect with uiParam 1 (the
 *            reposition-windows variant) and with fWinIni
 *            SPIF_SENDWININICHANGE, each read back; the original
 *            restored
 *
 * Build (real Windows 2000 machine, MSVC 6; tests\build.bat wrkarea):
 *   cl /nologo /I .. /DF2KT_SOURCE_CRC=0x%F2KT_CRC% wrkarea.c user32.lib
 */

#include "../common/f2kt.h"

/* SystemParametersInfo's actions and flags (winuser.h's). */
#define SPI_SETWORKAREA_ 47
#define SPI_GETWORKAREA_ 48
#define SPIF_SENDWININICHANGE_ 0x0002

typedef BOOL (WINAPI *spi_a_t)(UINT, UINT, PVOID, UINT);
typedef BOOL (WINAPI *spi_w_t)(UINT, UINT, PVOID, UINT);

/* The export by name, or NULL with "<name>: absent" printed. */
static FARPROC resolve(const char *name)
{
    FARPROC p = GetProcAddress(GetModuleHandleA("user32.dll"), name);

    if (p == NULL) {
        line("%s: absent", name);
    }
    return p;
}

/* Whether two rects are equal. */
static int rect_eq(const RECT *a, const RECT *b)
{
    return a->left == b->left && a->top == b->top &&
           a->right == b->right && a->bottom == b->bottom;
}

/* The screen's rect, from the metrics. */
static void screen_rect(RECT *rc)
{
    rc->left = 0;
    rc->top = 0;
    rc->right = GetSystemMetrics(SM_CXSCREEN);
    rc->bottom = GetSystemMetrics(SM_CYSCREEN);
}

/* The fixture's inset rect: the screen minus 40 pixels at the bottom. */
static void inset_rect(RECT *rc)
{
    screen_rect(rc);
    rc->bottom -= 40;
}

/* SPI_GETWORKAREA through `spi`, into `rc`: the return and the error. */
static BOOL get_workarea(FARPROC spi, RECT *rc, const char *which)
{
    BOOL r;

    arm();
    r = ((spi_a_t)spi)(SPI_GETWORKAREA_, 0, rc, 0);
    line("SystemParametersInfo%s(SPI_GETWORKAREA): ret=%d err=%s",
         which, r, leif(!r));
    return r;
}

/* SPI_SETWORKAREA through `spi` of `rc` (NULL for a NULL rect). */
static BOOL set_workarea(FARPROC spi, const RECT *rc, UINT uiParam, UINT fWinIni,
                         const char *which)
{
    BOOL r;

    arm();
    r = ((spi_a_t)spi)(SPI_SETWORKAREA_, uiParam, (PVOID)rc, fWinIni);
    line("SystemParametersInfo%s(SPI_SETWORKAREA, uiParam=%lu, fWinIni=0x%lx): ret=%d err=%s",
         which, (unsigned long)uiParam, (unsigned long)fWinIni, r, leif(!r));
    return r;
}

/* The original work area against the screen's: equal, or smaller. */
static void report_against_screen(const RECT *rc)
{
    RECT screen;

    screen_rect(&screen);
    line("  against the screen: equals %s, smaller %s",
         yesno(rect_eq(rc, &screen)),
         yesno(rc->left >= screen.left && rc->top >= screen.top &&
               rc->right <= screen.right && rc->bottom <= screen.bottom &&
               !rect_eq(rc, &screen)));
}

static void sec_getset(void)
{
    spi_a_t spiA = (spi_a_t)resolve("SystemParametersInfoA");
    spi_w_t spiW = (spi_w_t)resolve("SystemParametersInfoW");
    RECT original, inset, readback;

    if (spiA == NULL || spiW == NULL) {
        return;
    }
    if (!get_workarea((FARPROC)spiA, &original, "A")) {
        return;
    }
    report_against_screen(&original);
    get_workarea((FARPROC)spiW, &readback, "W");
    line("  the W read equals the A read: %s", yesno(rect_eq(&readback, &original)));

    inset_rect(&inset);
    set_workarea((FARPROC)spiA, &inset, 0, 0, "A");
    get_workarea((FARPROC)spiA, &readback, "A");
    line("  readback equals the set rect: %s", yesno(rect_eq(&readback, &inset)));

    set_workarea((FARPROC)spiW, &inset, 0, 0, "W");
    get_workarea((FARPROC)spiW, &readback, "W");
    line("  readback equals the set rect: %s", yesno(rect_eq(&readback, &inset)));

    set_workarea((FARPROC)spiA, &original, 0, 0, "A");
    get_workarea((FARPROC)spiA, &readback, "A");
    line("  restored: readback equals the original: %s", yesno(rect_eq(&readback, &original)));
}

static void sec_invalid(void)
{
    spi_a_t spiA = (spi_a_t)resolve("SystemParametersInfoA");
    RECT original, bad, readback;

    if (spiA == NULL) {
        return;
    }
    if (!get_workarea((FARPROC)spiA, &original, "A")) {
        return;
    }

    screen_rect(&bad);
    bad.left = 100;
    bad.right = 50;
    set_workarea((FARPROC)spiA, &bad, 0, 0, "A");
    get_workarea((FARPROC)spiA, &readback, "A");
    line("  right<left: work area unchanged: %s", yesno(rect_eq(&readback, &original)));

    screen_rect(&bad);
    bad.top = 100;
    bad.bottom = 50;
    set_workarea((FARPROC)spiA, &bad, 0, 0, "A");
    get_workarea((FARPROC)spiA, &readback, "A");
    line("  bottom<top: work area unchanged: %s", yesno(rect_eq(&readback, &original)));

    screen_rect(&bad);
    bad.left = -10;
    set_workarea((FARPROC)spiA, &bad, 0, 0, "A");
    get_workarea((FARPROC)spiA, &readback, "A");
    line("  partly outside (left=-10): work area unchanged: %s",
         yesno(rect_eq(&readback, &original)));

    screen_rect(&bad);
    bad.left = bad.right + 100;
    bad.right = bad.left + 100;
    set_workarea((FARPROC)spiA, &bad, 0, 0, "A");
    get_workarea((FARPROC)spiA, &readback, "A");
    line("  wholly outside: work area unchanged: %s", yesno(rect_eq(&readback, &original)));

    set_workarea((FARPROC)spiA, NULL, 0, 0, "A");
    get_workarea((FARPROC)spiA, &readback, "A");
    screen_rect(&bad);
    line("  NULL rect: readback equals the screen: %s", yesno(rect_eq(&readback, &bad)));

    set_workarea((FARPROC)spiA, &original, 0, 0, "A");
    get_workarea((FARPROC)spiA, &readback, "A");
    line("  restored: readback equals the original: %s", yesno(rect_eq(&readback, &original)));
}

static void sec_flags(void)
{
    spi_a_t spiA = (spi_a_t)resolve("SystemParametersInfoA");
    RECT original, inset, readback;

    if (spiA == NULL) {
        return;
    }
    if (!get_workarea((FARPROC)spiA, &original, "A")) {
        return;
    }
    inset_rect(&inset);

    set_workarea((FARPROC)spiA, &inset, 1, 0, "A");
    get_workarea((FARPROC)spiA, &readback, "A");
    line("  uiParam=1: readback equals the set rect: %s", yesno(rect_eq(&readback, &inset)));

    set_workarea((FARPROC)spiA, &original, 0, 0, "A");

    set_workarea((FARPROC)spiA, &inset, 0, SPIF_SENDWININICHANGE_, "A");
    get_workarea((FARPROC)spiA, &readback, "A");
    line("  fWinIni=SENDWININICHANGE: readback equals the set rect: %s",
         yesno(rect_eq(&readback, &inset)));

    set_workarea((FARPROC)spiA, &original, 0, 0, "A");
    get_workarea((FARPROC)spiA, &readback, "A");
    line("  restored: readback equals the original: %s", yesno(rect_eq(&readback, &original)));
}

static const section_t sections[] = {
    { "getset", sec_getset, F2KT_ALWAYS },
    { "invalid", sec_invalid, F2KT_ALWAYS },
    { "flags", sec_flags, F2KT_ALWAYS },
    { NULL, NULL, 0 }
};

int main(int argc, char **argv)
{
    return run_sections("wrkarea", sections, argc, argv);
}
