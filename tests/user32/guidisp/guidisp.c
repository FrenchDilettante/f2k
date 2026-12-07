/*
 * guidisp - the device and display settings half of user32, and the
 * screen DC of gdi32: EnumDisplaySettingsA/W, ChangeDisplaySettingsA/W,
 * EnumDisplayDevicesA/W, GetSystemMetrics, SystemParametersInfoA/W,
 * GetSysColor, GetSysColorBrush, SetSysColors, MonitorFromWindow,
 * MonitorFromPoint, MonitorFromRect, EnumDisplayMonitors,
 * GetMonitorInfoA/W, EnumDisplaySettingsExA/W; and gdi32's CreateDCA,
 * GetDeviceCaps, DeleteDC.
 *
 * Conventions as in common/f2kt.h: every call under observation is
 * armed with the sentinel and its line prints ret= and err=; no handle
 * value, address or thread id is printed, only whether one came back
 * and how two compare (yesno()); wide text prints through ws(); colors
 * print as 0x%06lX; rects as four plain numbers. Pixel dimensions,
 * monitor rects and colors are machine and scheme facts, so they print
 * raw. The monitors section creates one hidden 320x200 window at 0,0
 * (creation never uses CW_USEDEFAULT) and destroys it before it ends;
 * the queue is drained around it.
 *
 * Sections (run all with no argument, or one by name):
 *
 *   enum      EnumDisplaySettingsA of the current settings, of mode 0,
 *             and of mode 9999 (ret and err only), the DEVMODE fields
 *             with each of the first two (the current settings also
 *             carry dmDriverExtra and the frequency); the W twin of
 *             the current settings
 *   change    ChangeDisplaySettingsA of the current mode with flags 0
 *             and CDS_TEST, of a bogus 1x1x1 mode, and of NULL; the W
 *             twin of the current mode
 *   devices   EnumDisplayDevicesA/W resolved by GetProcAddress (the
 *             MSVC 6-era user32.lib predates them): of device 0
 *             (DeviceName as text, whether DeviceString, DeviceID and
 *             DeviceKey are nonempty, the state flags) and of device 1
 *   caps      CreateDCA("DISPLAY"), GetDeviceCaps of HORZRES, VERTRES,
 *             BITSPIXEL, PLANES, LOGPIXELSX, NUMCOLORS, then DeleteDC
 *   metrics   GetSystemMetrics of SM_CXSCREEN, SM_CYSCREEN,
 *             SM_CMOUSEBUTTONS, SM_CYCAPTION, SM_CXFRAME;
 *             SystemParametersInfoA/W SPI_GETWORKAREA and the rect
 *             each returns
 *   colors    GetSysColor of COLOR_WINDOW, COLOR_DESKTOP,
 *             COLOR_BTNTEXT; GetSysColorBrush(COLOR_WINDOW);
 *             SetSysColors to RGB(1,2,3) and back to the old value
 *   monitors  EnumDisplayMonitors with a counting callback; a hidden
 *             window's MonitorFromWindow; GetMonitorInfoA of the
 *             monitor (rcMonitor, rcWork, the primary flag);
 *             MonitorFromPoint far off-screen with
 *             MONITOR_DEFAULTTONULL; MonitorFromRect with
 *             MONITOR_DEFAULTTOPRIMARY
 *   monitorw  GetMonitorInfoW (reached through GetProcAddress, as the
 *             MSVC 6-era user32.lib predates it) of the primary monitor
 *             with a MONITORINFO and a MONITORINFOEXW, against
 *             GetMonitorInfoA's (rects equal or not, the device names),
 *             a cbSize of 0, and a NULL monitor
 *   enumex    EnumDisplaySettingsExA/W (through GetProcAddress too) of
 *             the current settings, mode 0, EDS_RAWMODE, the registry
 *             settings, the display's device name and mode 9999,
 *             each against EnumDisplaySettingsA's answer for the same
 *             mode (the same size, depth and frequency or not), and the
 *             number of modes each lists, equal or not: relations only,
 *             no mode of the capture machine
 *
 * Build (real Windows 2000 machine, MSVC 6; tests\build.bat guidisp):
 *   cl /nologo /I .. /DF2KT_SOURCE_CRC=0x%F2KT_CRC% guidisp.c user32.lib gdi32.lib
 */

/* The multi-monitor API (HMONITOR, EnumDisplayMonitors, MonitorFrom*,
 * GetMonitorInfoA/W) is declared by the SDK headers only when WINVER is
 * 0x0500 or later; Windows 2000 itself is 5.0. */
#ifndef WINVER
#define WINVER 0x0500
#endif
#ifndef _WIN32_WINNT
#define _WIN32_WINNT 0x0500
#endif

#include "../common/f2kt.h"

/* The setup calls' last errors, captured where each call ran. */
static DWORD reg_err;
static DWORD create_err;

static LRESULT CALLBACK wndproc(HWND hwnd, UINT msg, WPARAM wparam, LPARAM lparam)
{
    return DefWindowProc(hwnd, msg, wparam, lparam);
}

/* Empty the queue, so one section's leftovers never reach the next. */
static void drain(void)
{
    MSG m;

    while (PeekMessageA(&m, NULL, 0, 0, PM_REMOVE)) {
    }
}

/* Register the section's class; the result prints through reg_err. */
static ATOM register_class(const char *name)
{
    WNDCLASS wc;
    HMODULE inst;
    ATOM a;

    inst = GetModuleHandle(NULL);
    ZeroMemory(&wc, sizeof wc);
    wc.lpfnWndProc = wndproc;
    wc.hInstance = inst;
    wc.lpszClassName = name;
    arm();
    a = RegisterClass(&wc);
    reg_err = GetLastError();
    return a;
}

/* A hidden window of the class, explicit 320x200 at 0,0. */
static HWND make_window(const char *class_name)
{
    HMODULE inst;
    HWND h;

    inst = GetModuleHandle(NULL);
    arm();
    h = CreateWindowEx(0, class_name, "F2K guidisp", WS_POPUP, 0, 0, 320, 200,
                       NULL, NULL, inst, NULL);
    create_err = GetLastError();
    return h;
}

/* --- enum ---------------------------------------------------------- */

static void sec_enum(void)
{
    DEVMODEA dm;
    DEVMODEW dmw;
    BOOL r;

    memset(&dm, 0, sizeof dm);
    dm.dmSize = sizeof dm;
    arm();
    r = EnumDisplaySettingsA(NULL, ENUM_CURRENT_SETTINGS, &dm);
    line("EnumDisplaySettingsA(NULL, ENUM_CURRENT_SETTINGS, &dm): ret=%d err=%s "
         "dmSize=%lu dmDriverExtra=%lu dmPelsWidth=%lu dmPelsHeight=%lu dmBitsPerPel=%lu "
         "freq=%lu dmFields=0x%lX",
         r, leif(r == 0), (unsigned long)dm.dmSize, (unsigned long)dm.dmDriverExtra,
         (unsigned long)dm.dmPelsWidth, (unsigned long)dm.dmPelsHeight,
         (unsigned long)dm.dmBitsPerPel, (unsigned long)dm.dmDisplayFrequency,
         (unsigned long)dm.dmFields);

    memset(&dm, 0, sizeof dm);
    dm.dmSize = sizeof dm;
    arm();
    r = EnumDisplaySettingsA(NULL, 0, &dm);
    line("EnumDisplaySettingsA(NULL, 0, &dm): ret=%d err=%s "
         "dmSize=%lu dmPelsWidth=%lu dmPelsHeight=%lu dmBitsPerPel=%lu dmFields=0x%lX",
         r, leif(r == 0), (unsigned long)dm.dmSize, (unsigned long)dm.dmPelsWidth,
         (unsigned long)dm.dmPelsHeight, (unsigned long)dm.dmBitsPerPel,
         (unsigned long)dm.dmFields);

    memset(&dm, 0, sizeof dm);
    dm.dmSize = sizeof dm;
    arm();
    r = EnumDisplaySettingsA(NULL, 9999, &dm);
    line("EnumDisplaySettingsA(NULL, 9999, &dm): ret=%d err=%s", r, leif(r == 0));

    memset(&dmw, 0, sizeof dmw);
    dmw.dmSize = sizeof dmw;
    arm();
    r = EnumDisplaySettingsW(NULL, ENUM_CURRENT_SETTINGS, &dmw);
    line("EnumDisplaySettingsW(NULL, ENUM_CURRENT_SETTINGS, &dmw): ret=%d err=%s "
         "dmSize=%lu dmDriverExtra=%lu dmPelsWidth=%lu dmPelsHeight=%lu dmBitsPerPel=%lu "
         "freq=%lu dmFields=0x%lX",
         r, leif(r == 0), (unsigned long)dmw.dmSize, (unsigned long)dmw.dmDriverExtra,
         (unsigned long)dmw.dmPelsWidth, (unsigned long)dmw.dmPelsHeight,
         (unsigned long)dmw.dmBitsPerPel, (unsigned long)dmw.dmDisplayFrequency,
         (unsigned long)dmw.dmFields);
}

/* --- change -------------------------------------------------------- */

static void sec_change(void)
{
    DEVMODEA dm;
    DEVMODEW dmw;
    LONG r;

    memset(&dm, 0, sizeof dm);
    dm.dmSize = sizeof dm;
    EnumDisplaySettingsA(NULL, ENUM_CURRENT_SETTINGS, &dm);
    arm();
    r = ChangeDisplaySettingsA(&dm, 0);
    line("ChangeDisplaySettingsA(&dm current, 0): ret=%ld err=%s", (long)r, leif(r != 0));
    arm();
    r = ChangeDisplaySettingsA(&dm, CDS_TEST);
    line("ChangeDisplaySettingsA(&dm current, CDS_TEST): ret=%ld err=%s", (long)r, leif(r != 0));

    memset(&dm, 0, sizeof dm);
    dm.dmSize = sizeof dm;
    dm.dmFields = DM_PELSWIDTH | DM_PELSHEIGHT | DM_BITSPERPEL;
    dm.dmPelsWidth = 1;
    dm.dmPelsHeight = 1;
    dm.dmBitsPerPel = 1;
    arm();
    r = ChangeDisplaySettingsA(&dm, 0);
    line("ChangeDisplaySettingsA(&dm 1x1x1, 0): ret=%ld err=%s", (long)r, leif(r != 0));

    arm();
    r = ChangeDisplaySettingsA(NULL, 0);
    line("ChangeDisplaySettingsA(NULL, 0): ret=%ld err=%s", (long)r, leif(r != 0));

    memset(&dmw, 0, sizeof dmw);
    dmw.dmSize = sizeof dmw;
    EnumDisplaySettingsW(NULL, ENUM_CURRENT_SETTINGS, &dmw);
    arm();
    r = ChangeDisplaySettingsW(&dmw, 0);
    line("ChangeDisplaySettingsW(&dmw current, 0): ret=%ld err=%s", (long)r, leif(r != 0));
}

/* --- devices ------------------------------------------------------- */

/* EnumDisplayDevicesA/W are Windows 2000 additions: the MSVC 6-era
 * user32.lib predates them, so resolve them by name at run time (the
 * established pattern for exports the import library lacks). */
typedef BOOL (WINAPI *PFN_EnumDisplayDevicesA)(LPCSTR, DWORD, DISPLAY_DEVICEA *, DWORD);
typedef BOOL (WINAPI *PFN_EnumDisplayDevicesW)(LPCWSTR, DWORD, DISPLAY_DEVICEW *, DWORD);

static void sec_devices(void)
{
    DISPLAY_DEVICEA dd;
    DISPLAY_DEVICEW ddw;
    PFN_EnumDisplayDevicesA pfnA;
    PFN_EnumDisplayDevicesW pfnW;
    HMODULE user32;
    BOOL r;

    arm();
    user32 = GetModuleHandleA("user32.dll");
    line("GetModuleHandleA(\"user32.dll\"): non-NULL %s err=%s", yesno(user32 != NULL), leif(user32 == NULL));
    arm();
    pfnA = (PFN_EnumDisplayDevicesA)GetProcAddress(user32, "EnumDisplayDevicesA");
    line("GetProcAddress(user32, EnumDisplayDevicesA): non-NULL %s err=%s",
         yesno(pfnA != NULL), leif(pfnA == NULL));
    arm();
    pfnW = (PFN_EnumDisplayDevicesW)GetProcAddress(user32, "EnumDisplayDevicesW");
    line("GetProcAddress(user32, EnumDisplayDevicesW): non-NULL %s err=%s",
         yesno(pfnW != NULL), leif(pfnW == NULL));

    if (pfnA != NULL) {
        memset(&dd, 0, sizeof dd);
        dd.cb = sizeof dd;
        arm();
        r = pfnA(NULL, 0, &dd, 0);
        line("EnumDisplayDevicesA(NULL, 0, &dd, 0): ret=%d err=%s DeviceName=%s "
             "DeviceString nonempty %s DeviceID nonempty %s DeviceKey nonempty %s "
             "flags=0x%lX",
             r, leif(r == 0), dd.DeviceName, yesno(dd.DeviceString[0] != 0),
             yesno(dd.DeviceID[0] != 0), yesno(dd.DeviceKey[0] != 0),
             (unsigned long)dd.StateFlags);

        memset(&dd, 0, sizeof dd);
        dd.cb = sizeof dd;
        arm();
        r = pfnA(NULL, 1, &dd, 0);
        line("EnumDisplayDevicesA(NULL, 1, &dd, 0): ret=%d err=%s", r, leif(r == 0));
    }

    if (pfnW != NULL) {
        memset(&ddw, 0, sizeof ddw);
        ddw.cb = sizeof ddw;
        arm();
        r = pfnW(NULL, 0, &ddw, 0);
        line("EnumDisplayDevicesW(NULL, 0, &ddw, 0): ret=%d err=%s DeviceName=%s "
             "DeviceString nonempty %s DeviceID nonempty %s DeviceKey nonempty %s "
             "flags=0x%lX",
             r, leif(r == 0), ws(ddw.DeviceName), yesno(ddw.DeviceString[0] != 0),
             yesno(ddw.DeviceID[0] != 0), yesno(ddw.DeviceKey[0] != 0),
             (unsigned long)ddw.StateFlags);
    }
}

/* --- caps ---------------------------------------------------------- */

static void sec_caps(void)
{
    HDC sdc;
    int v;
    BOOL r;

    arm();
    sdc = CreateDCA("DISPLAY", NULL, NULL, NULL);
    line("CreateDCA(\"DISPLAY\", NULL, NULL, NULL): non-NULL %s err=%s", yesno(sdc != NULL), leif(sdc == NULL));
    if (sdc != NULL) {
        arm();
        v = GetDeviceCaps(sdc, HORZRES);
        line("GetDeviceCaps(HORZRES): ret=%d err=%s", v, leif(v == 0));
        arm();
        v = GetDeviceCaps(sdc, VERTRES);
        line("GetDeviceCaps(VERTRES): ret=%d err=%s", v, leif(v == 0));
        arm();
        v = GetDeviceCaps(sdc, BITSPIXEL);
        line("GetDeviceCaps(BITSPIXEL): ret=%d err=%s", v, leif(v == 0));
        arm();
        v = GetDeviceCaps(sdc, PLANES);
        line("GetDeviceCaps(PLANES): ret=%d err=%s", v, leif(v == 0));
        arm();
        v = GetDeviceCaps(sdc, LOGPIXELSX);
        line("GetDeviceCaps(LOGPIXELSX): ret=%d err=%s", v, leif(v == 0));
        arm();
        v = GetDeviceCaps(sdc, NUMCOLORS);
        line("GetDeviceCaps(NUMCOLORS): ret=%d err=%s", v, leif(v == 0));
        arm();
        r = DeleteDC(sdc);
        line("DeleteDC(sdc): ret=%d err=%s", r, leif(r == 0));
    }
}

/* --- metrics ------------------------------------------------------- */

static void sec_metrics(void)
{
    RECT rc;
    int v;
    BOOL r;

    arm();
    v = GetSystemMetrics(SM_CXSCREEN);
    line("GetSystemMetrics(SM_CXSCREEN): ret=%d err=%s", v, leif(v == 0));
    arm();
    v = GetSystemMetrics(SM_CYSCREEN);
    line("GetSystemMetrics(SM_CYSCREEN): ret=%d err=%s", v, leif(v == 0));
    arm();
    v = GetSystemMetrics(SM_CMOUSEBUTTONS);
    line("GetSystemMetrics(SM_CMOUSEBUTTONS): ret=%d err=%s", v, leif(v == 0));
    arm();
    v = GetSystemMetrics(SM_CYCAPTION);
    line("GetSystemMetrics(SM_CYCAPTION): ret=%d err=%s", v, leif(v == 0));
    arm();
    v = GetSystemMetrics(SM_CXFRAME);
    line("GetSystemMetrics(SM_CXFRAME): ret=%d err=%s", v, leif(v == 0));

    memset(&rc, 0, sizeof rc);
    arm();
    r = SystemParametersInfoA(SPI_GETWORKAREA, 0, &rc, 0);
    line("SystemParametersInfoA(SPI_GETWORKAREA, 0, &rc, 0): ret=%d err=%s "
         "workarea=%ld %ld %ld %ld",
         r, leif(r == 0), rc.left, rc.top, rc.right, rc.bottom);

    memset(&rc, 0, sizeof rc);
    arm();
    r = SystemParametersInfoW(SPI_GETWORKAREA, 0, &rc, 0);
    line("SystemParametersInfoW(SPI_GETWORKAREA, 0, &rc, 0): ret=%d err=%s "
         "workarea=%ld %ld %ld %ld",
         r, leif(r == 0), rc.left, rc.top, rc.right, rc.bottom);
}

/* --- colors -------------------------------------------------------- */

static void sec_colors(void)
{
    DWORD c;
    HBRUSH b;
    COLORREF old;
    COLORREF setc;
    int idx;
    BOOL r;

    arm();
    c = GetSysColor(COLOR_WINDOW);
    line("GetSysColor(COLOR_WINDOW): color=0x%06lX err=%s", (unsigned long)c, leif(0));
    arm();
    c = GetSysColor(COLOR_DESKTOP);
    line("GetSysColor(COLOR_DESKTOP): color=0x%06lX err=%s", (unsigned long)c, leif(0));
    arm();
    c = GetSysColor(COLOR_BTNTEXT);
    line("GetSysColor(COLOR_BTNTEXT): color=0x%06lX err=%s", (unsigned long)c, leif(0));

    arm();
    b = GetSysColorBrush(COLOR_WINDOW);
    line("GetSysColorBrush(COLOR_WINDOW): non-NULL %s err=%s", yesno(b != NULL), leif(b == NULL));

    old = GetSysColor(COLOR_WINDOW);
    idx = COLOR_WINDOW;
    setc = RGB(1, 2, 3);
    arm();
    r = SetSysColors(1, &idx, &setc);
    line("SetSysColors(1, {COLOR_WINDOW}, {RGB(1,2,3)}): ret=%d err=%s", r, leif(r == 0));
    arm();
    c = GetSysColor(COLOR_WINDOW);
    line("GetSysColor(COLOR_WINDOW) after the set: color=0x%06lX err=%s", (unsigned long)c, leif(0));
    arm();
    r = SetSysColors(1, &idx, &old);
    line("SetSysColors(1, {COLOR_WINDOW}, old): ret=%d err=%s", r, leif(r == 0));
}

/* --- monitors ------------------------------------------------------ */

/* Counts the monitors EnumDisplayMonitors reports through its lParam. */
static BOOL CALLBACK count_monitor(HMONITOR hmon, HDC dc, LPRECT r, LPARAM p)
{
    (void)hmon;
    (void)dc;
    (void)r;
    *((int *)p) += 1;
    return TRUE;
}

static void sec_monitors(void)
{
    ATOM a;
    HWND h;
    HMONITOR hm;
    HMONITOR hm2;
    /* MONITORINFO, not MONITORINFOA: the Windows 2000-era SDK has only the
     * plain name (the A/W typedefs came in a later SDK). */
    MONITORINFO mi;
    POINT pt;
    RECT rc;
    int count;
    BOOL r;

    drain();
    count = 0;
    arm();
    r = EnumDisplayMonitors(NULL, NULL, count_monitor, (LPARAM)&count);
    line("EnumDisplayMonitors(NULL, NULL, count_monitor, &count): ret=%d err=%s count=%d",
         r, leif(r == 0), count);

    a = register_class("F2KGuidispMon");
    line("RegisterClass(F2KGuidispMon): atom nonzero %s err=%s", yesno(a != 0), leif_of(reg_err, a == 0));
    h = make_window("F2KGuidispMon");
    line("CreateWindowEx(F2KGuidispMon, hidden, 320x200 at 0,0): non-NULL %s err=%s",
         yesno(h != NULL), leif_of(create_err, h == NULL));

    arm();
    hm = MonitorFromWindow(h, MONITOR_DEFAULTTOPRIMARY);
    line("MonitorFromWindow(h, MONITOR_DEFAULTTOPRIMARY): non-NULL %s err=%s",
         yesno(hm != NULL), leif(hm == NULL));

    if (hm != NULL) {
        memset(&mi, 0, sizeof mi);
        mi.cbSize = sizeof mi;
        arm();
        r = GetMonitorInfoA(hm, &mi);
        line("GetMonitorInfoA(hm, &mi): ret=%d err=%s "
             "rcMonitor=%ld %ld %ld %ld rcWork=%ld %ld %ld %ld primary %s",
             r, leif(r == 0), mi.rcMonitor.left, mi.rcMonitor.top, mi.rcMonitor.right,
             mi.rcMonitor.bottom, mi.rcWork.left, mi.rcWork.top, mi.rcWork.right,
             mi.rcWork.bottom, yesno((mi.dwFlags & MONITORINFOF_PRIMARY) != 0));
    }

    pt.x = -10000;
    pt.y = -10000;
    arm();
    hm2 = MonitorFromPoint(pt, MONITOR_DEFAULTTONULL);
    line("MonitorFromPoint({-10000, -10000}, MONITOR_DEFAULTTONULL): NULL %s err=%s",
         yesno(hm2 == NULL), leif(hm2 == NULL));

    rc.left = 0;
    rc.top = 0;
    rc.right = 100;
    rc.bottom = 100;
    arm();
    hm2 = MonitorFromRect(&rc, MONITOR_DEFAULTTOPRIMARY);
    line("MonitorFromRect({0, 0, 100, 100}, MONITOR_DEFAULTTOPRIMARY): non-NULL %s err=%s",
         yesno(hm2 != NULL), leif(hm2 == NULL));

    if (h != NULL) {
        arm();
        r = DestroyWindow(h);
        line("DestroyWindow(h): ret=%d err=%s", r, leif(r == 0));
    }
    drain();
}

/* --- monitorw ----------------------------------------------------- */

/* MONITORINFOEXA/W, declared here: the MSVC 6-era SDK has no A/W pair. */
typedef struct {
    DWORD cbSize;
    RECT rcMonitor;
    RECT rcWork;
    DWORD dwFlags;
    CHAR szDevice[32];
} monitor_info_ex_a_t;

typedef struct {
    DWORD cbSize;
    RECT rcMonitor;
    RECT rcWork;
    DWORD dwFlags;
    WCHAR szDevice[32];
} monitor_info_ex_w_t;

typedef BOOL (WINAPI *get_monitor_info_t)(HMONITOR, void *);

static int same_rect(const RECT *a, const RECT *b)
{
    return a->left == b->left && a->top == b->top && a->right == b->right && a->bottom == b->bottom;
}

static void sec_monitorw(void)
{
    get_monitor_info_t info_w;
    HMONITOR hm;
    POINT pt;
    MONITORINFO mia;
    MONITORINFO miw;
    monitor_info_ex_a_t exa;
    monitor_info_ex_w_t exw;
    BOOL r;

    info_w = (get_monitor_info_t)GetProcAddress(GetModuleHandleA("user32.dll"), "GetMonitorInfoW");
    if (info_w == NULL) {
        line("GetMonitorInfoW: absent");
        return;
    }
    pt.x = 0;
    pt.y = 0;
    arm();
    hm = MonitorFromPoint(pt, MONITOR_DEFAULTTOPRIMARY);
    line("MonitorFromPoint({0, 0}, MONITOR_DEFAULTTOPRIMARY): non-NULL %s err=%s", yesno(hm != NULL),
         leif(hm == NULL));
    if (hm == NULL) {
        return;
    }

    memset(&mia, 0, sizeof mia);
    mia.cbSize = sizeof mia;
    GetMonitorInfoA(hm, &mia);
    memset(&miw, 0xEE, sizeof miw);
    miw.cbSize = sizeof miw;
    arm();
    r = info_w(hm, &miw);
    line("GetMonitorInfoW(hm, MONITORINFO): ret=%d err=%s rcMonitor as A's %s rcWork as A's %s "
         "primary %s", r, leif(r == 0), yesno(same_rect(&miw.rcMonitor, &mia.rcMonitor)),
         yesno(same_rect(&miw.rcWork, &mia.rcWork)), yesno((miw.dwFlags & MONITORINFOF_PRIMARY) != 0));

    memset(&exa, 0, sizeof exa);
    exa.cbSize = sizeof exa;
    arm();
    r = GetMonitorInfoA(hm, (MONITORINFO *)&exa);
    line("GetMonitorInfoA(hm, MONITORINFOEXA): ret=%d err=%s szDevice=%.32s", r, leif(r == 0), exa.szDevice);
    memset(&exw, 0, sizeof exw);
    exw.cbSize = sizeof exw;
    arm();
    r = info_w(hm, &exw);
    line("GetMonitorInfoW(hm, MONITORINFOEXW): ret=%d err=%s szDevice=%s rcMonitor as A's %s", r, leif(r == 0),
         wsn(exw.szDevice, 32), yesno(same_rect(&exw.rcMonitor, &mia.rcMonitor)));

    memset(&miw, 0, sizeof miw);
    arm();
    r = info_w(hm, &miw);
    line("GetMonitorInfoW(hm, cbSize 0): ret=%d err=%s", r, leif(r == 0));

    memset(&miw, 0, sizeof miw);
    miw.cbSize = sizeof miw;
    arm();
    r = info_w(NULL, &miw);
    line("GetMonitorInfoW(NULL, MONITORINFO): ret=%d err=%s", r, leif(r == 0));
}

/* --- enumex -------------------------------------------------------- */

typedef BOOL (WINAPI *enum_settings_ex_a_t)(LPCSTR, DWORD, DEVMODEA *, DWORD);
typedef BOOL (WINAPI *enum_settings_ex_w_t)(LPCWSTR, DWORD, DEVMODEW *, DWORD);

/* EnumDisplaySettingsEx's flag for the driver's raw modes. */
#define EDS_RAWMODE_ 2
#ifndef ENUM_REGISTRY_SETTINGS
#define ENUM_REGISTRY_SETTINGS ((DWORD)-2)
#endif

/* The modes a lister answers, up to a bound. */
#define MODE_BOUND 2000

static int same_mode(const DEVMODEA *a, DWORD w, DWORD h, DWORD bpp, DWORD freq)
{
    return a->dmPelsWidth == w && a->dmPelsHeight == h && a->dmBitsPerPel == bpp &&
           a->dmDisplayFrequency == freq;
}

/* EnumDisplaySettingsA's answer for a mode: ret, into *dm. */
static BOOL plain_mode(DWORD mode, DEVMODEA *dm)
{
    memset(dm, 0, sizeof *dm);
    dm->dmSize = sizeof *dm;
    return EnumDisplaySettingsA(NULL, mode, dm);
}

static void ex_a_line(enum_settings_ex_a_t ex_a, LPCSTR device, DWORD mode, DWORD flags, const char *what)
{
    DEVMODEA dm;
    DEVMODEA plain;
    BOOL r, p;

    p = plain_mode(mode, &plain);
    memset(&dm, 0, sizeof dm);
    dm.dmSize = sizeof dm;
    arm();
    r = ex_a(device, mode, &dm, flags);
    if (r && p) {
        line("EnumDisplaySettingsExA(%s): ret=%d err=%s as EnumDisplaySettingsA's %s", what, r, leif(r == 0),
             yesno(same_mode(&dm, plain.dmPelsWidth, plain.dmPelsHeight, plain.dmBitsPerPel,
                             plain.dmDisplayFrequency)));
    } else {
        line("EnumDisplaySettingsExA(%s): ret=%d err=%s, EnumDisplaySettingsA's ret=%d", what, r, leif(r == 0), p);
    }
}

static void sec_enumex(void)
{
    HMODULE user32;
    enum_settings_ex_a_t ex_a;
    enum_settings_ex_w_t ex_w;
    DEVMODEA plain;
    DEVMODEW dmw;
    BOOL r, p;
    int plain_count, ex_count;
    DEVMODEA dm;

    user32 = GetModuleHandleA("user32.dll");
    ex_a = (enum_settings_ex_a_t)GetProcAddress(user32, "EnumDisplaySettingsExA");
    ex_w = (enum_settings_ex_w_t)GetProcAddress(user32, "EnumDisplaySettingsExW");
    line("EnumDisplaySettingsExA: %s", ex_a != NULL ? "present" : "absent");
    line("EnumDisplaySettingsExW: %s", ex_w != NULL ? "present" : "absent");
    if (ex_a == NULL || ex_w == NULL) {
        return;
    }

    ex_a_line(ex_a, NULL, ENUM_CURRENT_SETTINGS, 0, "NULL, ENUM_CURRENT_SETTINGS, 0");
    ex_a_line(ex_a, NULL, ENUM_REGISTRY_SETTINGS, 0, "NULL, ENUM_REGISTRY_SETTINGS, 0");
    ex_a_line(ex_a, NULL, 0, 0, "NULL, 0, 0");
    ex_a_line(ex_a, NULL, 0, EDS_RAWMODE_, "NULL, 0, EDS_RAWMODE");
    ex_a_line(ex_a, "\\\\.\\DISPLAY1", ENUM_CURRENT_SETTINGS, 0, "\\\\.\\DISPLAY1, ENUM_CURRENT_SETTINGS, 0");
    ex_a_line(ex_a, NULL, 9999, 0, "NULL, 9999, 0");

    p = plain_mode(ENUM_CURRENT_SETTINGS, &plain);
    memset(&dmw, 0, sizeof dmw);
    dmw.dmSize = sizeof dmw;
    arm();
    r = ex_w(NULL, ENUM_CURRENT_SETTINGS, &dmw, 0);
    line("EnumDisplaySettingsExW(NULL, ENUM_CURRENT_SETTINGS, 0): ret=%d err=%s dmSize=%u "
         "as EnumDisplaySettingsA's %s", r, leif(r == 0), (unsigned)dmw.dmSize,
         yesno(r && p && dmw.dmPelsWidth == plain.dmPelsWidth && dmw.dmPelsHeight == plain.dmPelsHeight &&
               dmw.dmBitsPerPel == plain.dmBitsPerPel && dmw.dmDisplayFrequency == plain.dmDisplayFrequency));
    memset(&dmw, 0, sizeof dmw);
    dmw.dmSize = sizeof dmw;
    arm();
    r = ex_w(NULL, 9999, &dmw, 0);
    line("EnumDisplaySettingsExW(NULL, 9999, 0): ret=%d err=%s", r, leif(r == 0));

    for (plain_count = 0; plain_count < MODE_BOUND; plain_count++) {
        if (!plain_mode((DWORD)plain_count, &plain)) {
            break;
        }
    }
    for (ex_count = 0; ex_count < MODE_BOUND; ex_count++) {
        memset(&dm, 0, sizeof dm);
        dm.dmSize = sizeof dm;
        if (!ex_a(NULL, (DWORD)ex_count, &dm, 0)) {
            break;
        }
    }
    line("modes listed: EnumDisplaySettingsExA as many as EnumDisplaySettingsA %s, at least one %s",
         yesno(ex_count == plain_count), yesno(ex_count > 0));
}

static const section_t sections[] = {
    { "enum", sec_enum, F2KT_ALWAYS },
    { "change", sec_change, F2KT_ALWAYS },
    { "devices", sec_devices, F2KT_ALWAYS },
    { "caps", sec_caps, F2KT_ALWAYS },
    { "metrics", sec_metrics, F2KT_ALWAYS },
    { "colors", sec_colors, F2KT_ALWAYS },
    { "monitors", sec_monitors, F2KT_ALWAYS },
    { "monitorw", sec_monitorw, F2KT_ALWAYS },
    { "enumex", sec_enumex, F2KT_ALWAYS },
    { NULL, NULL, 0 }
};

int main(int argc, char **argv)
{
    /* A bogus mode or a bogus handle goes to the calls: should one
     * fault, no dialog stops the capture. */
    SetErrorMode(SEM_NOGPFAULTERRORBOX | SEM_FAILCRITICALERRORS);
    return run_sections("guidisp", sections, argc, argv);
}
