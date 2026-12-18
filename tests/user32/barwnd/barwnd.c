/*
 * barwnd - the bar window a desktop shell docks to a screen edge and
 * the strip of the work area it reserves: a WS_POPUP tool window's
 * class name, style and ex-style read back, its rect against the
 * screen's and the metrics it is derived from (the docking edge, the
 * hang past the screen's other sides, the thickness), whether the
 * enumeration lists it, and the work-area reservation through
 * SystemParametersInfo SPI_SETWORKAREA (the screen less the bar's
 * band) with the read-back through SPI_GETWORKAREA and the restore of
 * the original.
 *
 * Every export observed is reached through GetProcAddress: a missing
 * one prints "<Name>: absent" and ends its section only. GetSystemMetrics
 * and DefWindowProcA (the own window's proc), which F2K has, are imported.
 *
 * No handle value, atom value or absolute coordinate is printed: the
 * rects print as relations against the screen's and the metrics'
 * (docked to the bottom edge? spanning the width? hanging past a side
 * by the edge metric? the thickness the derived value?), so the lines
 * are the same on any machine. Style bits and the registration atom
 * print as yes/no, never the raw value. Every window the fixture makes
 * is destroyed and every work-area set restored before its section
 * ends, and fWinIni is never SPIF_UPDATEINIFILE, so the capture
 * machine's profile is not written.
 *
 * Sections (run all with no argument, or one by name):
 *
 *   window   the bar-shaped window made through CreateWindowExA and W
 *            (WS_EX_TOOLWINDOW, WS_POPUP|WS_VISIBLE|WS_CLIPCHILDREN)
 *            at the derived bottom-docked rect: the creation's return,
 *            the class name read back through GetClassNameA and W, the
 *            style bits read back through GetWindowLongA and W
 *            (WS_POPUP, WS_VISIBLE, WS_CLIPCHILDREN set, WS_CHILD
 *            clear; WS_EX_TOOLWINDOW set), the rect read back through
 *            GetWindowRect (equals the requested?), GetParent (NULL?),
 *            IsWindowVisible, and EnumWindows (the own window listed?)
 *   dock     the derived rect's relations against the screen's and the
 *            metrics' (docked to the bottom edge, spanning the width,
 *            hanging past the left, right and bottom by the edge
 *            metrics, the thickness the start button's height plus
 *            the frame strip), and the window made at it with its
 *            GetWindowRect read back against the same relations
 *   reserve  SPI_GETWORKAREA (the original); SPI_SETWORKAREA A and W
 *            of the reduced rect (the screen less the bar's band at
 *            the bottom, uiParam 1, fWinIni SPIF_SENDWININICHANGE),
 *            each read back (equals the set rect?); the read-back
 *            against the screen's (smaller? its bottom the bar's
 *            top?); the original restored and read back
 *
 * Build (real Windows 2000 machine, MSVC 6; tests\build.bat barwnd):
 *   cl /nologo /I .. /DF2KT_SOURCE_CRC=0x%F2KT_CRC% barwnd.c user32.lib
 */

#include "../common/f2kt.h"

/* GetWindowLong's indices (winuser.h's). */
#define GWL_STYLE_ (-16)
#define GWL_EXSTYLE_ (-20)

/* The style bits observed (winuser.h's). */
#define WS_POPUP_ 0x80000000L
#define WS_CHILD_ 0x40000000L
#define WS_VISIBLE_ 0x10000000L
#define WS_CLIPCHILDREN_ 0x02000000L
#define WS_EX_TOOLWINDOW_ 0x00000080L

/* The system metrics the geometry is derived from (winuser.h's SM_*). */
#define SM_CXSCREEN_ 0
#define SM_CYSCREEN_ 1
#define SM_CYBORDER_ 6
#define SM_CYDLGFRAME_ 8
#define SM_CYSIZE_ 31
#define SM_CXEDGE_ 45
#define SM_CYEDGE_ 46

/* SystemParametersInfo's actions and flags (winuser.h's). */
#define SPI_SETWORKAREA_ 47
#define SPI_GETWORKAREA_ 48
#define SPIF_SENDWININICHANGE_ 0x0002

/* The bar's own class. */
#define CLASS_NAME_ "F2KBarWnd"

typedef ATOM (WINAPI *register_a_t)(const WNDCLASSA *);
typedef ATOM (WINAPI *register_w_t)(const WNDCLASSW *);
typedef HWND (WINAPI *create_a_t)(DWORD, LPCSTR, LPCSTR, DWORD, int, int,
                                  int, int, HWND, HMENU, HINSTANCE, LPVOID);
typedef HWND (WINAPI *create_w_t)(DWORD, LPCWSTR, LPCWSTR, DWORD, int, int,
                                  int, int, HWND, HMENU, HINSTANCE, LPVOID);
typedef int (WINAPI *get_class_a_t)(HWND, LPSTR, int);
typedef int (WINAPI *get_class_w_t)(HWND, LPWSTR, int);
typedef LONG (WINAPI *get_long_t)(HWND, int);
typedef BOOL (WINAPI *get_rect_t)(HWND, LPRECT);
typedef HWND (WINAPI *get_parent_t)(HWND);
typedef BOOL (WINAPI *is_visible_t)(HWND);
typedef BOOL (WINAPI *enum_wnd_t)(WNDENUMPROC, LPARAM);
typedef BOOL (WINAPI *destroy_t)(HWND);
typedef BOOL (WINAPI *spi_t)(UINT, UINT, PVOID, UINT);

/* The export by name, or NULL with "<name>: absent" printed. */
static FARPROC resolve(const char *name)
{
    FARPROC p = GetProcAddress(GetModuleHandleA("user32.dll"), name);

    if (p == NULL) {
        line("%s: absent", name);
    }
    return p;
}

/* The fixture's own window class's proc: nothing but the default. */
static LRESULT CALLBACK wndproc(HWND hwnd, UINT msg, WPARAM wParam, LPARAM lParam)
{
    return DefWindowProcA(hwnd, msg, wParam, lParam);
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
    rc->right = GetSystemMetrics(SM_CXSCREEN_);
    rc->bottom = GetSystemMetrics(SM_CYSCREEN_);
}

/* The start button's height: the caption-button metric plus an edge on
 * each side. */
static int button_height(void)
{
    return GetSystemMetrics(SM_CYSIZE_) + 2 * GetSystemMetrics(SM_CYEDGE_);
}

/* The bar's thickness: the start button's height plus the frame strip,
 * a dialog frame and a border on each side. */
static int bar_thickness(void)
{
    return button_height() +
           2 * (GetSystemMetrics(SM_CYDLGFRAME_) + GetSystemMetrics(SM_CYBORDER_));
}

/* The bar's rect docked to the bottom edge: the screen's widened by the
 * edge metrics on every side, then cut on the bottom edge by the
 * thickness. */
static void bar_rect(RECT *rc)
{
    screen_rect(rc);
    rc->left -= GetSystemMetrics(SM_CXEDGE_);
    rc->top -= GetSystemMetrics(SM_CYEDGE_);
    rc->right += GetSystemMetrics(SM_CXEDGE_);
    rc->bottom += GetSystemMetrics(SM_CYEDGE_);
    rc->top = rc->bottom - bar_thickness();
}

/* The reduced work area: the screen less the bar's band at the bottom
 * (the bottom-edge subtraction: the work area's bottom moves up to the
 * bar's top when the bar reaches past it). */
static void reduced_work(RECT *rc, const RECT *bar)
{
    screen_rect(rc);
    if (bar->top < rc->bottom) {
        rc->bottom = bar->top;
    }
}

/* The bar's class registered through `reg` (A or W): the atom the call
 * answers, never printed raw. */
static ATOM register_class(FARPROC reg, int wide)
{
    if (wide) {
        WNDCLASSW wc;
        static const WCHAR name[] = { 'F', '2', 'K', 'B', 'a', 'r', 'W', 'n', 'd', 0 };

        ZeroMemory(&wc, sizeof wc);
        wc.lpfnWndProc = wndproc;
        wc.hInstance = GetModuleHandleA(NULL);
        wc.lpszClassName = name;
        return ((register_w_t)reg)(&wc);
    } else {
        WNDCLASSA wc;

        ZeroMemory(&wc, sizeof wc);
        wc.lpfnWndProc = wndproc;
        wc.hInstance = GetModuleHandleA(NULL);
        wc.lpszClassName = CLASS_NAME_;
        return ((register_a_t)reg)(&wc);
    }
}

/* The bar window made through `create` (A or W) at `rc`. */
static HWND make_bar(FARPROC create, int wide, const RECT *rc)
{
    if (wide) {
        static const WCHAR name[] = { 'F', '2', 'K', 'B', 'a', 'r', 'W', 'n', 'd', 0 };

        return ((create_w_t)create)(WS_EX_TOOLWINDOW_, name, NULL,
                                    WS_POPUP_ | WS_VISIBLE_ | WS_CLIPCHILDREN_,
                                    rc->left, rc->top,
                                    rc->right - rc->left, rc->bottom - rc->top,
                                    NULL, NULL, GetModuleHandleA(NULL), NULL);
    } else {
        return ((create_a_t)create)(WS_EX_TOOLWINDOW_, CLASS_NAME_, NULL,
                                    WS_POPUP_ | WS_VISIBLE_ | WS_CLIPCHILDREN_,
                                    rc->left, rc->top,
                                    rc->right - rc->left, rc->bottom - rc->top,
                                    NULL, NULL, GetModuleHandleA(NULL), NULL);
    }
}

/* The style bits read back through `get_long`, as yes/no per bit. */
static void report_style(FARPROC get_long, HWND hwnd, const char *which)
{
    LONG style, exstyle;

    style = ((get_long_t)get_long)(hwnd, GWL_STYLE_);
    exstyle = ((get_long_t)get_long)(hwnd, GWL_EXSTYLE_);
    line("GetWindowLong%s(GWL_STYLE): WS_POPUP %s, WS_VISIBLE %s, WS_CLIPCHILDREN %s, WS_CHILD %s",
         which, yesno(style & WS_POPUP_), yesno(style & WS_VISIBLE_),
         yesno(style & WS_CLIPCHILDREN_), yesno(style & WS_CHILD_));
    line("GetWindowLong%s(GWL_EXSTYLE): WS_EX_TOOLWINDOW %s",
         which, yesno(exstyle & WS_EX_TOOLWINDOW_));
}

/* The EnumWindows callback's state: the watched window and whether it
 * appeared. */
struct enum_state {
    HWND own;
    int listed;
};

/* The EnumWindows callback: note whether the watched window appears. */
static BOOL CALLBACK enum_proc(HWND hwnd, LPARAM lParam)
{
    struct enum_state *st = (struct enum_state *)lParam;

    if (hwnd == st->own) {
        st->listed = 1;
    }
    return TRUE;
}

static void sec_window(void)
{
    FARPROC reg_a = resolve("RegisterClassA");
    FARPROC reg_w = resolve("RegisterClassW");
    FARPROC create_a = resolve("CreateWindowExA");
    FARPROC create_w = resolve("CreateWindowExW");
    FARPROC get_class_a = resolve("GetClassNameA");
    FARPROC get_class_w = resolve("GetClassNameW");
    FARPROC get_long_a = resolve("GetWindowLongA");
    FARPROC get_long_w = resolve("GetWindowLongW");
    FARPROC get_rect = resolve("GetWindowRect");
    FARPROC get_parent = resolve("GetParent");
    FARPROC is_visible = resolve("IsWindowVisible");
    FARPROC enum_wnd = resolve("EnumWindows");
    FARPROC destroy = resolve("DestroyWindow");
    RECT rc, readback;
    HWND hwnd;
    struct enum_state st;
    char name[64];
    WCHAR name_w[64];
    ATOM atom;
    int n;

    if (reg_a == NULL || create_a == NULL || get_rect == NULL || destroy == NULL) {
        return;
    }
    bar_rect(&rc);

    /* The A form. */
    arm();
    atom = register_class(reg_a, 0);
    line("RegisterClassA: atom nonzero %s err=%s", yesno(atom != 0), leif(atom == 0));
    if (atom == 0) {
        return;
    }
    arm();
    hwnd = make_bar(create_a, 0, &rc);
    line("CreateWindowExA: ret=%s err=%s", yesno(hwnd != NULL), leif(hwnd == NULL));
    if (hwnd == NULL) {
        return;
    }
    if (get_class_a != NULL) {
        n = ((get_class_a_t)get_class_a)(hwnd, name, sizeof name);
        line("GetClassNameA: ret=%d name=%s", n, n > 0 ? name : "-");
    }
    if (get_long_a != NULL) {
        report_style(get_long_a, hwnd, "A");
    }
    arm();
    n = ((get_rect_t)get_rect)(hwnd, &readback);
    line("GetWindowRect: ret=%d err=%s", n, leif(!n));
    line("  readback equals the requested rect: %s", yesno(rect_eq(&readback, &rc)));
    if (get_parent != NULL) {
        line("GetParent: NULL %s", yesno(((get_parent_t)get_parent)(hwnd) == NULL));
    }
    if (is_visible != NULL) {
        line("IsWindowVisible: %s", yesno(((is_visible_t)is_visible)(hwnd)));
    }
    if (enum_wnd != NULL) {
        st.own = hwnd;
        st.listed = 0;
        ((enum_wnd_t)enum_wnd)(enum_proc, (LPARAM)&st);
        line("EnumWindows: the own window listed: %s", yesno(st.listed));
    }
    ((destroy_t)destroy)(hwnd);

    /* The W form. */
    if (reg_w == NULL || create_w == NULL) {
        return;
    }
    arm();
    atom = register_class(reg_w, 1);
    line("RegisterClassW: atom nonzero %s err=%s", yesno(atom != 0), leif(atom == 0));
    if (atom == 0) {
        return;
    }
    arm();
    hwnd = make_bar(create_w, 1, &rc);
    line("CreateWindowExW: ret=%s err=%s", yesno(hwnd != NULL), leif(hwnd == NULL));
    if (hwnd == NULL) {
        return;
    }
    if (get_class_w != NULL) {
        n = ((get_class_w_t)get_class_w)(hwnd, name_w, 64);
        line("GetClassNameW: ret=%d name=%s", n, n > 0 ? ws(name_w) : "-");
    }
    if (get_long_w != NULL) {
        report_style(get_long_w, hwnd, "W");
    }
    ((destroy_t)destroy)(hwnd);
}

static void sec_dock(void)
{
    FARPROC reg_a = resolve("RegisterClassA");
    FARPROC create_a = resolve("CreateWindowExA");
    FARPROC get_rect = resolve("GetWindowRect");
    FARPROC destroy = resolve("DestroyWindow");
    RECT screen, rc, readback;
    HWND hwnd;
    int edge_x, edge_y, thick;

    if (reg_a == NULL || create_a == NULL || get_rect == NULL || destroy == NULL) {
        return;
    }
    screen_rect(&screen);
    bar_rect(&rc);
    edge_x = GetSystemMetrics(SM_CXEDGE_);
    edge_y = GetSystemMetrics(SM_CYEDGE_);
    thick = bar_thickness();

    line("derived rect against the screen: docked to the bottom edge %s, "
         "spanning the width %s",
         yesno(rc.bottom >= screen.bottom),
         yesno(rc.left <= screen.left && rc.right >= screen.right));
    line("  hanging past the left %s, the right %s, the bottom %s (by the edge metrics)",
         yesno(screen.left - rc.left == edge_x),
         yesno(rc.right - screen.right == edge_x),
         yesno(rc.bottom - screen.bottom == edge_y));
    line("  thickness the start button's height plus the frame strip: %s",
         yesno(rc.bottom - rc.top == thick));

    arm();
    if (!register_class(reg_a, 0)) {
        line("RegisterClassA: ret=0 err=%s", leif(1));
        return;
    }
    arm();
    hwnd = make_bar(create_a, 0, &rc);
    line("CreateWindowExA at the derived rect: ret=%s err=%s",
         yesno(hwnd != NULL), leif(hwnd == NULL));
    if (hwnd == NULL) {
        return;
    }
    arm();
    if (((get_rect_t)get_rect)(hwnd, &readback)) {
        line("GetWindowRect readback: docked to the bottom edge %s, spanning the width %s, "
             "thickness the derived value %s",
             yesno(readback.bottom >= screen.bottom),
             yesno(readback.left <= screen.left && readback.right >= screen.right),
             yesno(readback.bottom - readback.top == thick));
        line("  readback equals the derived rect: %s", yesno(rect_eq(&readback, &rc)));
    } else {
        line("GetWindowRect: ret=0 err=%s", leif(1));
    }
    ((destroy_t)destroy)(hwnd);
}

static void sec_reserve(void)
{
    FARPROC spi_a = resolve("SystemParametersInfoA");
    FARPROC spi_w = resolve("SystemParametersInfoW");
    RECT original, screen, bar, reduced, readback;
    BOOL r;

    if (spi_a == NULL || spi_w == NULL) {
        return;
    }
    screen_rect(&screen);
    bar_rect(&bar);
    reduced_work(&reduced, &bar);

    arm();
    r = ((spi_t)spi_a)(SPI_GETWORKAREA_, 0, &original, 0);
    line("SystemParametersInfoA(SPI_GETWORKAREA): ret=%d err=%s", r, leif(!r));
    if (!r) {
        return;
    }

    arm();
    r = ((spi_t)spi_a)(SPI_SETWORKAREA_, 1, &reduced, SPIF_SENDWININICHANGE_);
    line("SystemParametersInfoA(SPI_SETWORKAREA, uiParam=1, fWinIni=0x2): ret=%d err=%s",
         r, leif(!r));
    arm();
    r = ((spi_t)spi_a)(SPI_GETWORKAREA_, 0, &readback, 0);
    line("  readback: ret=%d err=%s, equals the set rect: %s",
         r, leif(!r), yesno(rect_eq(&readback, &reduced)));
    line("  readback against the screen: smaller %s, its bottom the bar's top %s",
         yesno(!rect_eq(&readback, &screen) && readback.left >= screen.left &&
               readback.top >= screen.top && readback.right <= screen.right &&
               readback.bottom <= screen.bottom),
         yesno(readback.bottom == bar.top));

    arm();
    r = ((spi_t)spi_w)(SPI_SETWORKAREA_, 1, &reduced, SPIF_SENDWININICHANGE_);
    line("SystemParametersInfoW(SPI_SETWORKAREA, uiParam=1, fWinIni=0x2): ret=%d err=%s",
         r, leif(!r));
    arm();
    r = ((spi_t)spi_w)(SPI_GETWORKAREA_, 0, &readback, 0);
    line("  readback: ret=%d err=%s, equals the set rect: %s",
         r, leif(!r), yesno(rect_eq(&readback, &reduced)));

    arm();
    r = ((spi_t)spi_a)(SPI_SETWORKAREA_, 0, &original, 0);
    line("SystemParametersInfoA(SPI_SETWORKAREA) restore: ret=%d err=%s", r, leif(!r));
    arm();
    r = ((spi_t)spi_a)(SPI_GETWORKAREA_, 0, &readback, 0);
    line("  restored: readback equals the original: %s", yesno(rect_eq(&readback, &original)));
}

static const section_t sections[] = {
    { "window", sec_window, F2KT_ALWAYS },
    { "dock", sec_dock, F2KT_ALWAYS },
    { "reserve", sec_reserve, F2KT_ALWAYS },
    { NULL, NULL, 0 }
};

int main(int argc, char **argv)
{
    return run_sections("barwnd", sections, argc, argv);
}
