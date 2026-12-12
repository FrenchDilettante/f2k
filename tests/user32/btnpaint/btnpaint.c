/*
 * btnpaint - the built-in Button controls' WM_PAINT as screen pixels:
 * a check box's and a radio button's box, mark and label, read back
 * with GetPixel after the controls are shown, with a group box
 * overlapping them, in calc.exe's creation order (the buttons first,
 * the group box after them) and in the opposite order (the box
 * first), with WS_CLIPSIBLINGS on the box, and with a hidden sibling
 * - the paint order and occlusion the kernel's WM_PAINT dispatch and
 * the paint DC's visible region decide.
 *
 * Every export is reached through GetProcAddress on user32 (gdi32 for
 * GetPixel), loaded with LoadLibraryA("<dll>.dll") first and found
 * already loaded with GetModuleHandleA as the fallback, so the fixture
 * still runs where F2K lacks an export (the block prints "exported no"
 * and stops: the red path stays testable). No block ever calls through
 * a NULL resolved slot: each section checks every export it needs right
 * after resolution and skips the whole block when one is missing.
 *
 * Conventions as in common/f2kt.h: every call under observation is
 * armed with the last-error sentinel and its line prints ret= and
 * err=; no handle value, address or thread id is printed; rects and
 * coordinates print as plain numbers, client-relative ones only. The
 * pixels print as relations (ink or not over a strip, a color by its
 * system color's name), so the fonts F2K stands in with need not match.
 *
 * Sections (run all with no argument, or one by name):
 *
 *   groupbox  a parent window created hidden, with a BS_AUTOCHECKBOX
 *             "Inv" (id 140), a checked BS_RADIOBUTTON "Degrees" (id
 *             314) and a BS_GROUPBOX with an empty title over both,
 *             created in that order, calc.exe's dialog template order
 *             (boxfirst pins the z-order the real machine gives the
 *             overlapping siblings); the BM_SETCHECK calls armed
 *             and read back with BM_GETCHECK; the parent then shown
 *             and its queue drained, so every control paints; then
 *             each control's window DC is read with GetPixel: the
 *             mark's box and interior, and the label strip right of
 *             the mark, each printed as ink yes/no, with a few pixels
 *             as their system color names.
 *   boxfirst  the opposite creation order: the group box first, so
 *             above the check box and radio button created after it;
 *             the pixels and WindowFromPoint at the check box's centre
 *             pin that the box, now on top, owns the overlap.
 *   clipsib   calc's order with WS_CLIPSIBLINGS on the group box (and,
 *             as a second parent, on the parent itself): the style read
 *             back through GetWindowLongW, and the marks' and labels'
 *             pixels, which survive the box's paint either way.
 *   hidden    a BS_AUTOCHECKBOX created without WS_VISIBLE under an
 *             overlapping group box: IsWindowVisible, the box's pixels
 *             over the hidden box's rect, and the hidden box's own DC;
 *             then ShowWindow(SW_SHOW) on it, drained, and its pixels.
 *   labels    calc's radio labels "Degrees", "Radians" and "Grads",
 *             each radio's label strip read; and a group box with a
 *             title: the title strip over its top border and the
 *             border's pixels.
 *   setcheck  the "Inv" check box under the overlapping group box:
 *             BM_SETCHECK to checked and back, armed, with BM_GETCHECK
 *             after each, an InvalidateRect/UpdateWindow repaint, and
 *             the mark's centre strip re-read after each step; and one
 *             check box created with CreateWindowExA and driven with
 *             SendMessageA, for the A forms' parity.
 *   errors    the red paths: CreateWindowExW and CreateWindowExA with
 *             an unknown class name (err 1407), and a NULL hwnd to
 *             SendMessageW/A(BM_GETCHECK), GetClientRect, GetWindowRect,
 *             IsWindowVisible and GetWindowLongW/A(GWL_STYLE) (err 1400).
 *
 * Build (real Windows 2000 machine, MSVC 6; tests\build.bat btnpaint):
 *   cl /nologo /MD /I .. /DF2KT_SOURCE_CRC=0x%F2KT_CRC% btnpaint.c
 */

#include "../common/f2kt.h"

/* The MSVC 6 headers may predate them. */
#ifndef BS_GROUPBOX
#define BS_GROUPBOX 0x00000007L
#endif
#ifndef BS_RADIOBUTTON
#define BS_RADIOBUTTON 0x00000004L
#endif
#ifndef BS_AUTOCHECKBOX
#define BS_AUTOCHECKBOX 0x00000003L
#endif
#ifndef BST_INDETERMINATE
#define BST_INDETERMINATE 0x0002
#endif

#define PARENT_CLASS L"F2KBtnPaintParent"

/* --- Resolved exports -------------------------------------------------- */

typedef ATOM (WINAPI *t_RegisterClassW)(const WNDCLASSW *);
typedef HWND (WINAPI *t_CreateWindowExW)(DWORD, LPCWSTR, LPCWSTR, DWORD, int, int, int, int, HWND, HMENU,
                                          HINSTANCE, LPVOID);
typedef HWND (WINAPI *t_CreateWindowExA)(DWORD, LPCSTR, LPCSTR, DWORD, int, int, int, int, HWND, HMENU,
                                          HINSTANCE, LPVOID);
typedef LRESULT (WINAPI *t_DefWindowProcW)(HWND, UINT, WPARAM, LPARAM);
typedef void (WINAPI *t_PostQuitMessage)(int);
typedef BOOL (WINAPI *t_PeekMessageW)(LPMSG, HWND, UINT, UINT, UINT);
typedef BOOL (WINAPI *t_TranslateMessage)(const MSG *);
typedef LRESULT (WINAPI *t_DispatchMessageW)(const MSG *);
typedef HCURSOR (WINAPI *t_LoadCursorW)(HINSTANCE, LPCWSTR);
typedef BOOL (WINAPI *t_ShowWindow)(HWND, int);
typedef LRESULT (WINAPI *t_SendMessageW)(HWND, UINT, WPARAM, LPARAM);
typedef LRESULT (WINAPI *t_SendMessageA)(HWND, UINT, WPARAM, LPARAM);
typedef BOOL (WINAPI *t_GetRect)(HWND, RECT *);
typedef HDC (WINAPI *t_GetWindowDC)(HWND);
typedef int (WINAPI *t_ReleaseDC)(HWND, HDC);
typedef DWORD (WINAPI *t_GetSysColor)(int);
typedef LONG (WINAPI *t_GetWindowLong)(HWND, int);
typedef BOOL (WINAPI *t_IsWindowVisible)(HWND);
typedef BOOL (WINAPI *t_DestroyWindow)(HWND);
typedef BOOL (WINAPI *t_InvalidateRect)(HWND, const RECT *, BOOL);
typedef BOOL (WINAPI *t_UpdateWindow)(HWND);
typedef HWND (WINAPI *t_WindowFromPoint)(POINT);
typedef COLORREF (WINAPI *t_GetPixel)(HDC, int, int);

static t_RegisterClassW pRegisterClassW;
static t_CreateWindowExW pCreateWindowExW;
static t_CreateWindowExA pCreateWindowExA;
static t_DefWindowProcW pDefWindowProcW;
static t_PostQuitMessage pPostQuitMessage;
static t_PeekMessageW pPeekMessageW;
static t_TranslateMessage pTranslateMessage;
static t_DispatchMessageW pDispatchMessageW;
static t_LoadCursorW pLoadCursorW;
static t_ShowWindow pShowWindow;
static t_SendMessageW pSendMessageW;
static t_SendMessageA pSendMessageA;
static t_GetRect pGetClientRect;
static t_GetRect pGetWindowRect;
static t_GetWindowDC pGetWindowDC;
static t_ReleaseDC pReleaseDC;
static t_GetSysColor pGetSysColor;
static t_GetWindowLong pGetWindowLongW;
static t_GetWindowLong pGetWindowLongA;
static t_IsWindowVisible pIsWindowVisible;
static t_DestroyWindow pDestroyWindow;
static t_InvalidateRect pInvalidateRect;
static t_UpdateWindow pUpdateWindow;
static t_WindowFromPoint pWindowFromPoint;
static t_GetPixel pGetPixel;

/* A module: LoadLibraryA loads it where it is not pre-loaded,
 * GetModuleHandleA finds it where it is; NULL where neither works. */
static HMODULE module_of(const char *dll)
{
    HMODULE h = LoadLibraryA(dll);
    if (h == NULL) {
        h = GetModuleHandleA(dll);
    }
    return h;
}

/* Resolve one export and print whether its DLL carries it. */
static int resolve_u(const char *name, void **slot)
{
    HMODULE h = module_of("user32.dll");
    *slot = h == NULL ? NULL : GetProcAddress(h, name);
    line("%s: exported %s", name, yesno(*slot != NULL));
    return *slot != NULL;
}

static int resolve_g(const char *name, void **slot)
{
    HMODULE h = module_of("gdi32.dll");
    *slot = h == NULL ? NULL : GetProcAddress(h, name);
    line("%s: exported %s", name, yesno(*slot != NULL));
    return *slot != NULL;
}

/* Every export a paint section needs, resolved and printed; no when one
 * is missing, so no block ever calls through a NULL slot. */
static BOOL resolve_all(void)
{
    BOOL ok;

    ok = resolve_u("RegisterClassW", (void **)&pRegisterClassW);
    ok = resolve_u("CreateWindowExW", (void **)&pCreateWindowExW) && ok;
    ok = resolve_u("CreateWindowExA", (void **)&pCreateWindowExA) && ok;
    ok = resolve_u("DefWindowProcW", (void **)&pDefWindowProcW) && ok;
    ok = resolve_u("PostQuitMessage", (void **)&pPostQuitMessage) && ok;
    ok = resolve_u("PeekMessageW", (void **)&pPeekMessageW) && ok;
    ok = resolve_u("TranslateMessage", (void **)&pTranslateMessage) && ok;
    ok = resolve_u("DispatchMessageW", (void **)&pDispatchMessageW) && ok;
    ok = resolve_u("LoadCursorW", (void **)&pLoadCursorW) && ok;
    ok = resolve_u("ShowWindow", (void **)&pShowWindow) && ok;
    ok = resolve_u("SendMessageW", (void **)&pSendMessageW) && ok;
    ok = resolve_u("SendMessageA", (void **)&pSendMessageA) && ok;
    ok = resolve_u("GetClientRect", (void **)&pGetClientRect) && ok;
    ok = resolve_u("GetWindowRect", (void **)&pGetWindowRect) && ok;
    ok = resolve_u("GetWindowDC", (void **)&pGetWindowDC) && ok;
    ok = resolve_u("ReleaseDC", (void **)&pReleaseDC) && ok;
    ok = resolve_u("GetSysColor", (void **)&pGetSysColor) && ok;
    ok = resolve_u("GetWindowLongW", (void **)&pGetWindowLongW) && ok;
    ok = resolve_u("GetWindowLongA", (void **)&pGetWindowLongA) && ok;
    ok = resolve_u("IsWindowVisible", (void **)&pIsWindowVisible) && ok;
    ok = resolve_u("DestroyWindow", (void **)&pDestroyWindow) && ok;
    ok = resolve_u("InvalidateRect", (void **)&pInvalidateRect) && ok;
    ok = resolve_u("UpdateWindow", (void **)&pUpdateWindow) && ok;
    ok = resolve_u("WindowFromPoint", (void **)&pWindowFromPoint) && ok;
    ok = resolve_g("GetPixel", (void **)&pGetPixel) && ok;
    return ok;
}

/* --- Window plumbing ---------------------------------------------------- */

static HINSTANCE instance(void)
{
    return (HINSTANCE)GetModuleHandle(NULL);
}

static LRESULT CALLBACK parent_proc(HWND hwnd, UINT msg, WPARAM wparam, LPARAM lparam)
{
    if (msg == WM_DESTROY) {
        pPostQuitMessage(0);
        return 0;
    }
    return pDefWindowProcW(hwnd, msg, wparam, lparam);
}

/* Read the thread's queue until it is empty, dispatching what comes:
 * a retrieved WM_PAINT is handled (and validates the window), so the
 * loop ends; the messages themselves are not printed. */
static void drain(void)
{
    MSG m;

    if (pPeekMessageW == NULL) {
        return;
    }
    while (pPeekMessageW(&m, NULL, 0, 0, PM_REMOVE)) {
        if (m.message == WM_QUIT) {
            continue;
        }
        pTranslateMessage(&m);
        pDispatchMessageW(&m);
    }
}

/* The parent: its class registered once per process, the parent created
 * hidden, its client area 320x120 at a fixed spot; `extra_style` joins
 * WS_POPUP. */
static HWND open_parent(DWORD extra_style)
{
    static int class_registered;
    WNDCLASSW wc;
    HWND h;
    ATOM a;
    DWORD err;

    if (!class_registered) {
        ZeroMemory(&wc, sizeof wc);
        wc.lpfnWndProc = parent_proc;
        wc.hInstance = instance();
        wc.hCursor = pLoadCursorW(NULL, MAKEINTRESOURCEW(32512));
        wc.hbrBackground = (HBRUSH)(COLOR_BTNFACE + 1);
        wc.lpszClassName = PARENT_CLASS;
        arm();
        a = pRegisterClassW(&wc);
        err = GetLastError();
        line("RegisterClassW(F2KBtnPaintParent): atom nonzero %s err=%s", yesno(a != 0), leif_of(err, a == 0));
        class_registered = 1;
    }
    arm();
    h = pCreateWindowExW(0, PARENT_CLASS, L"F2K btnpaint", WS_POPUP | WS_BORDER | extra_style, 40, 40, 322,
                         122, NULL, NULL, instance(), NULL);
    err = GetLastError();
    line("CreateWindowExW(F2KBtnPaintParent, hidden): non-NULL %s err=%s", yesno(h != NULL), leif_of(err, h == NULL));
    drain();
    return h;
}

static void close_parent(HWND h)
{
    if (h != NULL) {
        pDestroyWindow(h);
    }
    drain();
}

/* A child control of the button class, visible (unless `visible` is
 * 0), at (x, y) in the parent's client area. */
static HWND make_button(HWND parent, DWORD style, int id, int x, int y, int cx, int cy, int visible,
                        const WCHAR *text)
{
    HWND h;
    DWORD err;

    arm();
    h = pCreateWindowExW(0, L"Button", text,
                         (visible ? WS_VISIBLE : 0) | WS_CHILD | WS_TABSTOP | style, x, y, cx, cy, parent,
                         (HMENU)id, instance(), NULL);
    err = GetLastError();
    line("CreateWindowExW(\"Button\", \"%s\", id %d, %dx%d at (%d,%d)): non-NULL %s err=%s", ws(text), id, cx, cy,
         x, y, yesno(h != NULL), leif_of(err, h == NULL));
    return h;
}

/* BM_SETCHECK through SendMessageW, armed, and BM_GETCHECK after. */
static void set_check(HWND h, const char *what, WPARAM state)
{
    LRESULT r;
    LRESULT c;
    DWORD err;

    arm();
    r = pSendMessageW(h, BM_SETCHECK, state, 0);
    err = GetLastError();
    line("SendMessageW(%s, BM_SETCHECK, %lu): ret=%ld err=%s", what, (unsigned long)state, (long)r,
         leif_of(err, 0));
    arm();
    c = pSendMessageW(h, BM_GETCHECK, 0, 0);
    err = GetLastError();
    line("  SendMessageW(%s, BM_GETCHECK): ret=%ld err=%s", what, (long)c, leif_of(err, c == 0));
}

/* --- Pixel reads -------------------------------------------------------- */

/* Whether a color is ink: BTNTEXT or WINDOWTEXT, by GetSysColor with a
 * channel's slack of 16 for a screen of fewer colors. */
static int is_ink(COLORREF c)
{
    COLORREF t;

    if (c == CLR_INVALID) {
        return 0;
    }
    t = pGetSysColor(COLOR_BTNTEXT);
    if (GetRValue(c) - GetRValue(t) <= 16 && GetRValue(t) - GetRValue(c) <= 16 &&
        GetGValue(c) - GetGValue(t) <= 16 && GetGValue(t) - GetGValue(c) <= 16 &&
        GetBValue(c) - GetBValue(t) <= 16 && GetBValue(t) - GetBValue(c) <= 16) {
        return 1;
    }
    t = pGetSysColor(COLOR_WINDOWTEXT);
    return GetRValue(c) - GetRValue(t) <= 16 && GetRValue(t) - GetRValue(c) <= 16 &&
           GetGValue(c) - GetGValue(t) <= 16 && GetGValue(t) - GetGValue(c) <= 16 &&
           GetBValue(c) - GetBValue(t) <= 16 && GetBValue(t) - GetBValue(c) <= 16;
}

/* The system colors a color is, by name, as in controls' colors_of:
 * those whose GetSysColor is within `slack` of it on each channel. */
static const char *colors_of(COLORREF c, int slack)
{
    static const struct {
        int index;
        const char *name;
    } named[] = {
        { COLOR_BTNFACE, "BTNFACE" },
        { COLOR_BTNSHADOW, "BTNSHADOW" },
        { COLOR_BTNHIGHLIGHT, "BTNHIGHLIGHT" },
        { COLOR_3DDKSHADOW, "3DDKSHADOW" },
        { COLOR_3DLIGHT, "3DLIGHT" },
        { COLOR_BTNTEXT, "BTNTEXT" },
        { COLOR_WINDOW, "WINDOW" },
        { COLOR_WINDOWTEXT, "WINDOWTEXT" },
        { COLOR_WINDOWFRAME, "WINDOWFRAME" },
        { -1, NULL }
    };
    static char buf[8][160];
    static int next;
    char *b = buf[next++ & 7];
    COLORREF s;
    int i;

    if (c == CLR_INVALID) {
        return "CLR_INVALID";
    }
    for (i = 0; named[i].name != NULL; i++) {
        s = pGetSysColor(named[i].index);
        if (GetRValue(c) - GetRValue(s) <= slack && GetRValue(s) - GetRValue(c) <= slack &&
            GetGValue(c) - GetGValue(s) <= slack && GetGValue(s) - GetGValue(c) <= slack &&
            GetBValue(c) - GetBValue(s) <= slack && GetBValue(s) - GetBValue(c) <= slack) {
            sprintf(b, "%s", named[i].name);
            return b;
        }
    }
    sprintf(b, "none");
    return b;
}

/* The ink over the strip (x0,y0)-(x1,y1) of the window DC `dc`: whether
 * any pixel is ink, and a few pixels as their system color names. */
static void read_strip(HDC dc, const char *what, int x0, int y0, int x1, int y1)
{
    int ink;
    int x;
    int y;

    ink = 0;
    for (y = y0; y < y1; y++) {
        for (x = x0; x < x1; x++) {
            if (is_ink(pGetPixel(dc, x, y))) {
                ink = 1;
            }
        }
    }
    line("  %s (%d,%d)-(%d,%d): ink %s; (%d,%d) %s; (%d,%d) %s; (%d,%d) %s", what, x0, y0, x1, y1,
         yesno(ink), x0, (y0 + y1) / 2, colors_of(pGetPixel(dc, x0, (y0 + y1) / 2), 16),
         (x0 + x1) / 2, (y0 + y1) / 2, colors_of(pGetPixel(dc, (x0 + x1) / 2, (y0 + y1) / 2), 16),
         x1 - 1, (y0 + y1) / 2, colors_of(pGetPixel(dc, x1 - 1, (y0 + y1) / 2), 16));
}

/* Read a shown button control's pixels: its mark's box (13x13, top left
 * of the client) and its label strip right of the mark. */
static void read_button(HWND b, const char *what)
{
    HDC dc;
    RECT cr;
    DWORD err;

    pGetClientRect(b, &cr);
    arm();
    dc = pGetWindowDC(b);
    err = GetLastError();
    line("GetWindowDC(%s): non-NULL %s err=%s", what, yesno(dc != NULL), leif_of(err, dc == NULL));
    if (dc == NULL) {
        return;
    }
    /* The mark: 13x13, vertically centred in the client. */
    read_strip(dc, "the mark's box", 0, (cr.bottom - 13) / 2, 13, (cr.bottom - 13) / 2 + 13);
    /* The mark's interior centre: the check mark or the radio's dot. */
    read_strip(dc, "the mark's centre", 4, (cr.bottom - 13) / 2 + 4, 9, (cr.bottom - 13) / 2 + 9);
    /* The label strip: from 17 pixels in, to the right edge. */
    read_strip(dc, "the label strip", 17, 0, cr.right, cr.bottom);
    pReleaseDC(b, dc);
}

/* Show the parent and drain the queue, so every control paints. */
static void show_and_drain(HWND parent)
{
    BOOL r;
    DWORD err;

    arm();
    r = pShowWindow(parent, SW_SHOW);
    err = GetLastError();
    line("ShowWindow(the parent, SW_SHOW): ret=%d err=%s", r, leif_of(err, r == 0));
    drain();
}

/* --- groupbox ---------------------------------------------------------- */

static void sec_groupbox(void)
{
    HWND parent;
    HWND inv;
    HWND degrees;
    HWND box;

    if (!resolve_all()) {
        return;
    }
    drain();
    parent = open_parent(0);
    if (parent == NULL) {
        return;
    }
    /* calc.exe's template order: the buttons first, the group box
     * after them, overlapping them. */
    inv = make_button(parent, BS_AUTOCHECKBOX, 140, 8, 41, 68, 20, 1, L"Inv");
    degrees = make_button(parent, BS_RADIOBUTTON, 314, 150, 41, 82, 20, 1, L"Degrees");
    box = make_button(parent, BS_GROUPBOX, -1, 4, 34, 240, 34, 1, L"");
    if (inv != NULL) {
        set_check(inv, "the Inv check box", BST_UNCHECKED);
    }
    if (degrees != NULL) {
        set_check(degrees, "the Degrees radio", BST_CHECKED);
    }
    show_and_drain(parent);
    if (inv != NULL) {
        read_button(inv, "the Inv check box");
    }
    if (degrees != NULL) {
        read_button(degrees, "the Degrees radio");
    }
    if (box != NULL) {
        read_button(box, "the group box");
    }
    close_parent(parent);
}

/* --- boxfirst ---------------------------------------------------------- */

/* The opposite creation order: the group box first, the two buttons
 * after it. Where the box overlaps the Inv check box, WindowFromPoint
 * at the check box's centre pins which sibling is on top there, and
 * each control's window DC shows whose pixels own the overlap. */
static void sec_boxfirst(void)
{
    HWND parent;
    HWND inv;
    HWND degrees;
    HWND box;
    RECT wr;
    POINT p;
    HWND found;

    if (!resolve_all()) {
        return;
    }
    drain();
    parent = open_parent(0);
    if (parent == NULL) {
        return;
    }
    box = make_button(parent, BS_GROUPBOX, -1, 4, 34, 240, 34, 1, L"");
    inv = make_button(parent, BS_AUTOCHECKBOX, 140, 8, 41, 68, 20, 1, L"Inv");
    degrees = make_button(parent, BS_RADIOBUTTON, 314, 150, 41, 82, 20, 1, L"Degrees");
    if (inv != NULL) {
        set_check(inv, "the Inv check box", BST_CHECKED);
    }
    if (degrees != NULL) {
        set_check(degrees, "the Degrees radio", BST_CHECKED);
    }
    show_and_drain(parent);
    if (inv != NULL) {
        read_button(inv, "the Inv check box");
        pGetWindowRect(inv, &wr);
        p.x = (wr.left + wr.right) / 2;
        p.y = (wr.top + wr.bottom) / 2;
        found = pWindowFromPoint(p);
        line("  WindowFromPoint(the Inv check box's centre): the group box %s, the check box %s, the parent %s",
             yesno(found == box), yesno(found == inv), yesno(found == parent));
    }
    if (degrees != NULL) {
        read_button(degrees, "the Degrees radio");
    }
    if (box != NULL) {
        read_button(box, "the group box");
    }
    close_parent(parent);
}

/* --- clipsib ----------------------------------------------------------- */

/* calc.exe's creation order, with WS_CLIPSIBLINGS: once on the group
 * box (so its own paint skips the overlapping check box's area) and
 * once on the parent (a second parent): the style read back through
 * GetWindowLongW, and the marks' and labels' pixels after the paint. */
static void clipsib_case(DWORD parent_style, DWORD box_style, const char *what)
{
    HWND parent;
    HWND inv;
    HWND box;
    LONG st;

    parent = open_parent(parent_style);
    if (parent == NULL) {
        return;
    }
    inv = make_button(parent, BS_AUTOCHECKBOX, 140, 8, 41, 68, 20, 1, L"Inv");
    box = make_button(parent, BS_GROUPBOX | box_style, -1, 4, 34, 240, 34, 1, L"");
    if (inv != NULL) {
        set_check(inv, "the Inv check box", BST_CHECKED);
    }
    if (box != NULL) {
        st = pGetWindowLongW(box, GWL_STYLE);
        line("%s: the group box style=0x%08lX WS_CLIPSIBLINGS %s", what, (unsigned long)st,
             yesno((st & WS_CLIPSIBLINGS) != 0));
    }
    st = pGetWindowLongW(parent, GWL_STYLE);
    line("%s: the parent style=0x%08lX WS_CLIPSIBLINGS %s", what, (unsigned long)st,
         yesno((st & WS_CLIPSIBLINGS) != 0));
    show_and_drain(parent);
    if (inv != NULL) {
        read_button(inv, "the Inv check box");
    }
    if (box != NULL) {
        read_button(box, "the group box");
    }
    close_parent(parent);
}

static void sec_clipsib(void)
{
    if (!resolve_all()) {
        return;
    }
    drain();
    clipsib_case(0, WS_CLIPSIBLINGS, "WS_CLIPSIBLINGS on the group box");
    clipsib_case(WS_CLIPSIBLINGS, 0, "WS_CLIPSIBLINGS on the parent");
}

/* --- hidden ------------------------------------------------------------ */

/* A check box created without WS_VISIBLE under an overlapping group
 * box: the hidden sibling does not clip the box's paint, so the box's
 * pixels own its rect; then the check box is shown and drained, and
 * its mark paints. */
static void sec_hidden(void)
{
    HWND parent;
    HWND inv;
    HWND box;
    HDC dc;
    RECT cr;
    BOOL r;
    DWORD err;
    int x;
    int y;
    int ink;

    if (!resolve_all()) {
        return;
    }
    drain();
    parent = open_parent(0);
    if (parent == NULL) {
        return;
    }
    inv = make_button(parent, BS_AUTOCHECKBOX, 140, 8, 41, 68, 20, 0, L"Inv");
    box = make_button(parent, BS_GROUPBOX, -1, 4, 34, 240, 34, 1, L"");
    arm();
    r = pIsWindowVisible(inv);
    err = GetLastError();
    line("IsWindowVisible(the hidden check box): ret=%d err=%s", r, leif_of(err, r == 0));
    show_and_drain(parent);
    arm();
    r = pIsWindowVisible(inv);
    err = GetLastError();
    line("IsWindowVisible(the check box, parent shown): ret=%d err=%s", r, leif_of(err, r == 0));
    if (box != NULL) {
        /* The box's pixels over the hidden check box's rect: in the
         * box's own client coordinates that is (4,7)-(72,27). */
        arm();
        dc = pGetWindowDC(box);
        err = GetLastError();
        line("GetWindowDC(the group box): non-NULL %s err=%s", yesno(dc != NULL), leif_of(err, dc == NULL));
        if (dc != NULL) {
            read_strip(dc, "the box over the hidden check box", 4, 7, 72, 27);
            pReleaseDC(box, dc);
        }
    }
    if (inv != NULL) {
        arm();
        dc = pGetWindowDC(inv);
        err = GetLastError();
        line("GetWindowDC(the hidden check box): non-NULL %s err=%s", yesno(dc != NULL), leif_of(err, dc == NULL));
        if (dc != NULL) {
            pGetClientRect(inv, &cr);
            ink = 0;
            for (y = 0; y < cr.bottom; y++) {
                for (x = 0; x < cr.right; x++) {
                    if (is_ink(pGetPixel(dc, x, y))) {
                        ink = 1;
                    }
                }
            }
            line("  the hidden check box's client: ink %s; (6,%d) %s", yesno(ink), cr.bottom / 2,
                 colors_of(pGetPixel(dc, 6, cr.bottom / 2), 16));
            pReleaseDC(inv, dc);
        }
    }
    if (inv != NULL) {
        arm();
        r = pShowWindow(inv, SW_SHOW);
        err = GetLastError();
        line("ShowWindow(the check box, SW_SHOW): ret=%d err=%s", r, leif_of(err, r == 0));
        drain();
        arm();
        r = pIsWindowVisible(inv);
        err = GetLastError();
        line("IsWindowVisible(the shown check box): ret=%d err=%s", r, leif_of(err, r == 0));
        read_button(inv, "the shown check box");
    }
    close_parent(parent);
}

/* --- labels ------------------------------------------------------------ */

/* calc.exe's radio labels, each radio's label strip read; and a group
 * box with a title: the title strip over its top border, and the
 * border's pixels. */
static void sec_labels(void)
{
    static const WCHAR *texts[3] = { L"Degrees", L"Radians", L"Grads" };
    static const char *names[3] = { "the Degrees radio", "the Radians radio", "the Grads radio" };
    HWND parent;
    HWND r[3];
    HWND box;
    HDC dc;
    RECT cr;
    int i;

    if (!resolve_all()) {
        return;
    }
    drain();
    parent = open_parent(0);
    if (parent == NULL) {
        return;
    }
    for (i = 0; i < 3; i++) {
        r[i] = make_button(parent, BS_RADIOBUTTON, 314 + i, 8, 8 + 22 * i, 82, 20, 1, texts[i]);
    }
    box = make_button(parent, BS_GROUPBOX, -1, 110, 8, 200, 70, 1, L"Angle");
    show_and_drain(parent);
    for (i = 0; i < 3; i++) {
        if (r[i] != NULL) {
            read_button(r[i], names[i]);
        }
    }
    if (box != NULL) {
        read_button(box, "the titled group box");
        arm();
        dc = pGetWindowDC(box);
        if (dc != NULL) {
            pGetClientRect(box, &cr);
            read_strip(dc, "the title strip", 2, 0, cr.right / 2, 10);
            read_strip(dc, "the top border", 0, 0, cr.right, 2);
            pReleaseDC(box, dc);
        } else {
            line("GetWindowDC(the titled group box): non-NULL no err=%s", leif(1));
        }
    }
    close_parent(parent);
}

/* --- setcheck ---------------------------------------------------------- */

/* The "Inv" check box under the overlapping group box: BM_SETCHECK to
 * checked and back, armed, with BM_GETCHECK after each and the mark's
 * centre strip re-read after each repaint; then the same by
 * InvalidateRect/UpdateWindow; and one check box created with
 * CreateWindowExA and driven with SendMessageA. */
static void sec_setcheck(void)
{
    HWND parent;
    HWND inv;
    HWND abox;
    HWND box;
    HDC dc;
    RECT cr;
    BOOL r;
    DWORD err;
    LRESULT c;
    char abuf[64];

    if (!resolve_all()) {
        return;
    }
    drain();
    parent = open_parent(0);
    if (parent == NULL) {
        return;
    }
    inv = make_button(parent, BS_AUTOCHECKBOX, 140, 8, 41, 68, 20, 1, L"Inv");
    box = make_button(parent, BS_GROUPBOX, -1, 4, 34, 240, 34, 1, L"");
    arm();
    abox = pCreateWindowExA(0, "BUTTON", "A box", WS_CHILD | WS_VISIBLE | WS_TABSTOP | BS_AUTOCHECKBOX, 8, 70,
                            68, 20, parent, (HMENU)141, instance(), NULL);
    err = GetLastError();
    line("CreateWindowExA(\"BUTTON\", \"A box\", id 141, at (8,70)): non-NULL %s err=%s", yesno(abox != NULL),
         leif_of(err, abox == NULL));
    show_and_drain(parent);
    if (inv != NULL) {
        read_button(inv, "the Inv check box, unchecked");
        set_check(inv, "the Inv check box", BST_CHECKED);
        drain();
        arm();
        dc = pGetWindowDC(inv);
        if (dc != NULL) {
            pGetClientRect(inv, &cr);
            read_strip(dc, "the mark's centre after BM_SETCHECK(BST_CHECKED)", 4, (cr.bottom - 13) / 2 + 4, 9,
                       (cr.bottom - 13) / 2 + 9);
            pReleaseDC(inv, dc);
        }
        arm();
        r = pInvalidateRect(inv, NULL, TRUE);
        err = GetLastError();
        line("InvalidateRect(the Inv check box, NULL, TRUE): ret=%d err=%s", r, leif_of(err, r == 0));
        arm();
        r = pUpdateWindow(inv);
        err = GetLastError();
        line("UpdateWindow(the Inv check box): ret=%d err=%s", r, leif_of(err, r == 0));
        drain();
        arm();
        dc = pGetWindowDC(inv);
        if (dc != NULL) {
            pGetClientRect(inv, &cr);
            read_strip(dc, "the mark's centre after InvalidateRect/UpdateWindow", 4, (cr.bottom - 13) / 2 + 4, 9,
                       (cr.bottom - 13) / 2 + 9);
            pReleaseDC(inv, dc);
        }
        set_check(inv, "the Inv check box", BST_UNCHECKED);
        drain();
        arm();
        dc = pGetWindowDC(inv);
        if (dc != NULL) {
            pGetClientRect(inv, &cr);
            read_strip(dc, "the mark's centre after BM_SETCHECK(BST_UNCHECKED)", 4, (cr.bottom - 13) / 2 + 4, 9,
                       (cr.bottom - 13) / 2 + 9);
            pReleaseDC(inv, dc);
        }
    }
    if (abox != NULL) {
        abuf[0] = 0;
        arm();
        c = pSendMessageA(abox, WM_GETTEXT, 64, (LPARAM)abuf);
        abuf[63] = 0;
        line("SendMessageA(the A check box, WM_GETTEXT): ret=%ld text=\"%s\"", (long)c, c > 0 ? abuf : "-");
        arm();
        c = pSendMessageA(abox, BM_SETCHECK, BST_CHECKED, 0);
        err = GetLastError();
        line("SendMessageA(the A check box, BM_SETCHECK, BST_CHECKED): ret=%ld err=%s", (long)c, leif_of(err, 0));
        arm();
        c = pSendMessageA(abox, BM_GETCHECK, 0, 0);
        line("  SendMessageA(the A check box, BM_GETCHECK): ret=%ld", (long)c);
        drain();
        read_button(abox, "the A check box, checked");
    }
    if (box != NULL) {
        read_button(box, "the group box");
    }
    close_parent(parent);
}

/* --- errors ------------------------------------------------------------ */

/* The red paths: an unknown class name, and a NULL hwnd. */
static void sec_errors(void)
{
    HWND h;
    RECT r;
    LRESULT c;
    LONG st;
    BOOL b;
    DWORD err;
    BOOL ok;

    ok = resolve_u("CreateWindowExW", (void **)&pCreateWindowExW);
    ok = resolve_u("CreateWindowExA", (void **)&pCreateWindowExA) && ok;
    ok = resolve_u("SendMessageW", (void **)&pSendMessageW) && ok;
    ok = resolve_u("SendMessageA", (void **)&pSendMessageA) && ok;
    ok = resolve_u("GetClientRect", (void **)&pGetClientRect) && ok;
    ok = resolve_u("GetWindowRect", (void **)&pGetWindowRect) && ok;
    ok = resolve_u("IsWindowVisible", (void **)&pIsWindowVisible) && ok;
    ok = resolve_u("GetWindowLongW", (void **)&pGetWindowLongW) && ok;
    ok = resolve_u("GetWindowLongA", (void **)&pGetWindowLongA) && ok;
    if (!ok) {
        return;
    }
    drain();

    arm();
    h = pCreateWindowExW(0, L"NoSuchClassHere", L"x", WS_POPUP, 0, 0, 10, 10, NULL, NULL, instance(), NULL);
    err = GetLastError();
    line("CreateWindowExW(\"NoSuchClassHere\"): non-NULL %s err=%s", yesno(h != NULL), leif_of(err, h == NULL));
    arm();
    h = pCreateWindowExA(0, "NoSuchClassHere", "x", WS_POPUP, 0, 0, 10, 10, NULL, NULL, instance(), NULL);
    err = GetLastError();
    line("CreateWindowExA(\"NoSuchClassHere\"): non-NULL %s err=%s", yesno(h != NULL), leif_of(err, h == NULL));

    arm();
    c = pSendMessageW(NULL, BM_GETCHECK, 0, 0);
    err = GetLastError();
    line("SendMessageW(NULL, BM_GETCHECK): ret=%ld err=%s", (long)c, leif_of(err, c == 0));
    arm();
    c = pSendMessageA(NULL, BM_GETCHECK, 0, 0);
    err = GetLastError();
    line("SendMessageA(NULL, BM_GETCHECK): ret=%ld err=%s", (long)c, leif_of(err, c == 0));

    arm();
    b = pGetClientRect(NULL, &r);
    err = GetLastError();
    line("GetClientRect(NULL): ret=%d err=%s", b, leif_of(err, b == 0));
    arm();
    b = pGetWindowRect(NULL, &r);
    err = GetLastError();
    line("GetWindowRect(NULL): ret=%d err=%s", b, leif_of(err, b == 0));
    arm();
    b = pIsWindowVisible(NULL);
    err = GetLastError();
    line("IsWindowVisible(NULL): ret=%d err=%s", b, leif_of(err, b == 0));
    arm();
    st = pGetWindowLongW(NULL, GWL_STYLE);
    err = GetLastError();
    line("GetWindowLongW(NULL, GWL_STYLE): ret=%ld err=%s", (long)st, leif_of(err, st == 0));
    arm();
    st = pGetWindowLongA(NULL, GWL_STYLE);
    err = GetLastError();
    line("GetWindowLongA(NULL, GWL_STYLE): ret=%ld err=%s", (long)st, leif_of(err, st == 0));
}

static const section_t sections[] = {
    { "groupbox", sec_groupbox, F2KT_ALWAYS },
    { "boxfirst", sec_boxfirst, F2KT_ALWAYS },
    { "clipsib", sec_clipsib, F2KT_ALWAYS },
    { "hidden", sec_hidden, F2KT_ALWAYS },
    { "labels", sec_labels, F2KT_ALWAYS },
    { "setcheck", sec_setcheck, F2KT_ALWAYS },
    { "errors", sec_errors, F2KT_ALWAYS },
    { NULL, NULL, 0 }
};

int main(int argc, char **argv)
{
    SetErrorMode(SEM_NOGPFAULTERRORBOX | SEM_FAILCRITICALERRORS);
    return run_sections("btnpaint", sections, argc, argv);
}
