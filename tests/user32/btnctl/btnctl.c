/*
 * btnctl - user32's built-in BUTTON control's label and layout path, as a
 * program drives it by messages: a child window of the "BUTTON" class of
 * each check/radio/group style, created with a text label, its label read
 * back through WM_GETTEXT/WM_GETTEXTLENGTH and GetWindowTextW, its style
 * read back through GetWindowLongW/A(GWL_STYLE), its position and size
 * through GetWindowRect/GetClientRect relative to its parent, its visibility,
 * its check state through BM_SETCHECK/BM_GETCHECK, and a radio group's
 * exclusivity under WS_GROUP.
 *
 * Every export is reached through GetProcAddress on user32, loaded with
 * LoadLibraryA("user32.dll") first and found already loaded with
 * GetModuleHandleA as the fallback (this is a console-subsystem program
 * that imports nothing from user32, so user32 is not pre-loaded there),
 * so the fixture still runs where F2K lacks an export (the block prints
 * "exported no" and stops: the red path stays testable). No block ever
 * calls through a NULL resolved slot: each section checks every export it
 * needs right after resolution and skips the whole block when one is
 * missing, a NULL parent or button skips its dependent probes, and cleanup
 * goes through destroy(), which needs both the export and the handle.
 * No handle value prints, only whether one
 * came back (yesno()); a control prints by its id. Styles and texts print as
 * the names and words they are, positions as the fixed coordinates the
 * section created the button at. Each section creates its own parent (a
 * STATIC top-level) and buttons and destroys them at its end. Every call
 * under observation is armed with the sentinel and its line prints ret= and
 * err= through leif().
 *
 * Sections (run all with no argument, or one by name):
 *
 *   create    CreateWindowExW of a "BUTTON" child with each of BS_CHECKBOX,
 *             BS_AUTOCHECKBOX, BS_RADIOBUTTON, BS_AUTO3STATE and BS_GROUPBOX
 *             with a text label, plus one CreateWindowExA with "BUTTON":
 *             created yes/no, then the label through WM_GETTEXT and
 *             WM_GETTEXTLENGTH; the red path, an unknown class name
 *   text      one BS_AUTOCHECKBOX: WM_GETTEXT, WM_GETTEXTLENGTH and
 *             GetWindowTextW on the created text, WM_SETTEXT by W and by A
 *             and the read-back after each - one line per step; the red
 *             path, WM_GETTEXT and GetWindowTextW on a NULL hwnd
 *   style     a button of each style: GetWindowLongW and GetWindowLongA
 *             (GWL_STYLE) read back as the style and the named type bits;
 *             the red path, GetWindowLongW on a NULL hwnd
 *   layout    one button at fixed coordinates: GetWindowRect and GetClientRect
 *             of it and its parent, the button's position relative to the
 *             parent as x,y,w,h, IsWindowVisible of a visible and of a
 *             hidden button; the red path, GetWindowRect/GetClientRect on a
 *             NULL hwnd
 *   check     BM_SETCHECK/BM_GETCHECK round-trip by SendMessageW on a
 *             BS_CHECKBOX and a BS_AUTOCHECKBOX (unchecked, checked,
 *             indeterminate); the red paths, an out-of-range check state
 *             and BM_GETCHECK on a NULL hwnd
 *   radiogrp   two BS_RADIOBUTTONs in one group (WS_GROUP on the first):
 *             BM_SETCHECK the first checked, both read back - the second
 *             must report unchecked; then the second checked, both read
 *             back; the red path, BM_SETCHECK on a NULL hwnd
 *
 * Build (real Windows 2000 machine, MSVC 6; tests\build.bat btnctl):
 *   cl /nologo /MD /I .. /DF2KT_SOURCE_CRC=0x%F2KT_CRC% btnctl.c
 */

#include "../common/f2kt.h"

typedef HWND (WINAPI *create_w_fn)(DWORD, LPCWSTR, LPCWSTR, DWORD, int, int, int, int, HWND, HMENU, HINSTANCE,
                                   LPVOID);
typedef HWND (WINAPI *create_a_fn)(DWORD, LPCSTR, LPCSTR, DWORD, int, int, int, int, HWND, HMENU, HINSTANCE,
                                   LPVOID);
typedef LRESULT (WINAPI *send_w_fn)(HWND, UINT, WPARAM, LPARAM);
typedef LRESULT (WINAPI *send_a_fn)(HWND, UINT, WPARAM, LPARAM);
typedef LONG (WINAPI *getlong_w_fn)(HWND, int);
typedef LONG (WINAPI *getlong_a_fn)(HWND, int);
typedef int (WINAPI *gettext_w_fn)(HWND, LPWSTR, int);
typedef BOOL (WINAPI *getrect_fn)(HWND, RECT *);
typedef BOOL (WINAPI *visible_fn)(HWND);
typedef BOOL (WINAPI *destroy_fn)(HWND);

/* The exports resolved through GetProcAddress; NULL where F2K lacks one. */
static create_w_fn pCreateWindowExW;
static create_a_fn pCreateWindowExA;
static send_w_fn pSendMessageW;
static send_a_fn pSendMessageA;
static getlong_w_fn pGetWindowLongW;
static getlong_a_fn pGetWindowLongA;
static gettext_w_fn pGetWindowTextW;
static getrect_fn pGetWindowRect;
static getrect_fn pGetClientRect;
static visible_fn pIsWindowVisible;
static destroy_fn pDestroyWindow;

/* user32's module: LoadLibraryA loads it where it is not pre-loaded (this
 * console-subsystem program imports nothing from it), GetModuleHandleA
 * finds it where it is; NULL where neither works. */
static HMODULE user32_module(void)
{
    HMODULE h = LoadLibraryA("user32.dll");
    if (h == NULL) {
        h = GetModuleHandleA("user32.dll");
    }
    return h;
}

static void *resolve(const char *name)
{
    HMODULE h = user32_module();
    if (h == NULL) {
        return NULL;
    }
    return GetProcAddress(h, name);
}

/* Destroy a window through the resolved export, only when both the export
 * and the handle are there: a cleanup path must never call a NULL slot or
 * pass on a NULL handle. */
static void destroy(HWND h)
{
    if (pDestroyWindow != NULL && h != NULL) {
        pDestroyWindow(h);
    }
}

/* Resolve one export and print whether user32 carries it. */
static int resolve_one(const char *name, void **slot)
{
    *slot = resolve(name);
    line("%s: exported %s", name, yesno(*slot != NULL));
    return *slot != NULL;
}

/* A top-level STATIC as the buttons' parent, at a fixed spot. */
static HWND make_parent(void)
{
    return pCreateWindowExW(0, L"STATIC", L"btnctl parent", WS_POPUP | WS_BORDER | WS_VISIBLE, 40, 40, 420, 320,
                            NULL, NULL, NULL, NULL);
}

/* A "BUTTON" child of `parent` with `style` added to WS_CHILD (and
 * WS_VISIBLE unless hidden), a text label and an id, at fixed coordinates. */
static HWND make_button(HWND parent, DWORD style, const WCHAR *text, int id, int x, int y, int w, int h, int visible)
{
    return pCreateWindowExW(0, L"BUTTON", text, (visible ? WS_VISIBLE : 0) | WS_CHILD | style, x, y, w, h, parent,
                            (HMENU)id, NULL, NULL);
}

/* WM_GETTEXT by SendMessageW: the length returned and the text. */
static void gettext_w_line(const char *label, HWND h)
{
    WCHAR buf[64];
    LRESULT r;

    buf[0] = 0;
    arm();
    r = pSendMessageW(h, WM_GETTEXT, 64, (LPARAM)buf);
    buf[63] = 0;
    line("%s: WM_GETTEXT ret=%ld err=%s text=%s", label, (long)r, leif(r == 0), r > 0 ? ws(buf) : "-");
}

/* A check state by name. */
static const char *check_name(LRESULT r)
{
    static char buf[16];

    switch (r) {
    case BST_UNCHECKED: return "BST_UNCHECKED";
    case BST_CHECKED: return "BST_CHECKED";
    case BST_INDETERMINATE: return "BST_INDETERMINATE";
    }
    sprintf(buf, "%ld", (long)r);
    return buf;
}

/* A style read back: the value in hex (the section's own input makes it
 * deterministic) and its named parts. */
static void style_line(const char *label, LONG st)
{
    DWORD t = ((DWORD)st) & 0xF;
    const char *tn;

    switch (t) {
    case BS_PUSHBUTTON: tn = "BS_PUSHBUTTON"; break;
    case BS_CHECKBOX: tn = "BS_CHECKBOX"; break;
    case BS_AUTOCHECKBOX: tn = "BS_AUTOCHECKBOX"; break;
    case BS_RADIOBUTTON: tn = "BS_RADIOBUTTON"; break;
    case BS_3STATE: tn = "BS_3STATE"; break;
    case BS_AUTO3STATE: tn = "BS_AUTO3STATE"; break;
    case BS_GROUPBOX: tn = "BS_GROUPBOX"; break;
    case BS_AUTORADIOBUTTON: tn = "BS_AUTORADIOBUTTON"; break;
    default: tn = "other"; break;
    }
    line("%s: style=0x%08lX type=%s WS_CHILD %s WS_VISIBLE %s", label, (unsigned long)st, tn,
         yesno((st & WS_CHILD) != 0), yesno((st & WS_VISIBLE) != 0));
}

/* --- create -------------------------------------------------------- */

static const struct {
    DWORD style;
    const WCHAR *text;
    const char *name;
} create_cases[] = {
    { BS_CHECKBOX, L"Check me", "BS_CHECKBOX" },
    { BS_AUTOCHECKBOX, L"Auto check", "BS_AUTOCHECKBOX" },
    { BS_RADIOBUTTON, L"Radio label", "BS_RADIOBUTTON" },
    { BS_AUTO3STATE, L"Three state", "BS_AUTO3STATE" },
    { BS_GROUPBOX, L"Group label", "BS_GROUPBOX" },
    { 0, NULL, NULL }
};

static void sec_create(void)
{
    HWND parent, h;
    int i;
    BOOL ok;

    ok = resolve_one("CreateWindowExW", (void **)&pCreateWindowExW);
    ok = resolve_one("CreateWindowExA", (void **)&pCreateWindowExA) && ok;
    ok = resolve_one("SendMessageW", (void **)&pSendMessageW) && ok;
    ok = resolve_one("SendMessageA", (void **)&pSendMessageA) && ok;
    ok = resolve_one("DestroyWindow", (void **)&pDestroyWindow) && ok;
    if (!ok) {
        return;
    }

    arm();
    parent = make_parent();
    line("CreateWindowExW(STATIC parent): non-NULL %s err=%s", yesno(parent != NULL), leif(parent == NULL));
    if (parent == NULL) {
        return;
    }

    for (i = 0; create_cases[i].name != NULL; i++) {
        arm();
        h = make_button(parent, create_cases[i].style, create_cases[i].text, 100 + i, 10, 10 + 30 * i, 160, 24, 1);
        line("CreateWindowExW(\"BUTTON\", %s, id %d): non-NULL %s err=%s", create_cases[i].name, 100 + i,
             yesno(h != NULL), leif(h == NULL));
        if (h != NULL) {
            WCHAR buf[64];
            LRESULT r;

            buf[0] = 0;
            arm();
            r = pSendMessageW(h, WM_GETTEXT, 64, (LPARAM)buf);
            buf[63] = 0;
            line("  WM_GETTEXT ret=%ld text=%s WM_GETTEXTLENGTH=%ld", (long)r, r > 0 ? ws(buf) : "-",
                 (long)pSendMessageW(h, WM_GETTEXTLENGTH, 0, 0));
            destroy(h);
        }
    }

    /* The A form, on the same inputs. */
    arm();
    h = pCreateWindowExA(0, "BUTTON", "A label", WS_CHILD | WS_VISIBLE | BS_AUTOCHECKBOX, 10, 170, 160, 24, parent,
                         (HMENU)120, NULL, NULL);
    line("CreateWindowExA(\"BUTTON\", BS_AUTOCHECKBOX, id 120): non-NULL %s err=%s", yesno(h != NULL),
         leif(h == NULL));
    if (h != NULL) {
        char abuf[64];
        LRESULT r;

        abuf[0] = 0;
        arm();
        r = pSendMessageA(h, WM_GETTEXT, 64, (LPARAM)abuf);
        abuf[63] = 0;
        line("  WM_GETTEXT(A) ret=%ld text is \"A label\": %s", (long)r, yesno(r > 0 && strcmp(abuf, "A label") == 0));
        destroy(h);
    }

    /* The red path: a class no module carries. */
    arm();
    h = pCreateWindowExW(0, L"NoSuchClassHere", L"x", WS_CHILD | WS_VISIBLE, 0, 0, 10, 10, parent, NULL, NULL, NULL);
    line("CreateWindowExW(\"NoSuchClassHere\"): non-NULL %s err=%s", yesno(h != NULL), leif(h == NULL));

    destroy(parent);
}

/* --- text ---------------------------------------------------------- */

static void sec_text(void)
{
    HWND parent, h;
    WCHAR buf[64];
    char abuf[64];
    LRESULT r;
    int rr;
    BOOL ok;

    ok = resolve_one("CreateWindowExW", (void **)&pCreateWindowExW);
    ok = resolve_one("SendMessageW", (void **)&pSendMessageW) && ok;
    ok = resolve_one("SendMessageA", (void **)&pSendMessageA) && ok;
    ok = resolve_one("GetWindowTextW", (void **)&pGetWindowTextW) && ok;
    ok = resolve_one("DestroyWindow", (void **)&pDestroyWindow) && ok;
    if (!ok) {
        return;
    }

    parent = make_parent();
    h = parent != NULL ? make_button(parent, BS_AUTOCHECKBOX, L"First", 100, 10, 10, 160, 24, 1) : NULL;
    line("the BS_AUTOCHECKBOX created with \"First\": non-NULL %s", yesno(h != NULL));
    if (h == NULL) {
        if (parent != NULL) {
            destroy(parent);
        }
        return;
    }

    buf[0] = 0;
    arm();
    r = pSendMessageW(h, WM_GETTEXT, 64, (LPARAM)buf);
    buf[63] = 0;
    line("step 1, WM_GETTEXT of the created text: ret=%ld text=%s", (long)r, r > 0 ? ws(buf) : "-");

    arm();
    r = pSendMessageW(h, WM_GETTEXTLENGTH, 0, 0);
    line("step 2, WM_GETTEXTLENGTH: ret=%ld", (long)r);

    buf[0] = 0;
    arm();
    rr = pGetWindowTextW(h, buf, 64);
    line("step 3, GetWindowTextW: ret=%d text=%s", rr, rr > 0 ? ws(buf) : "-");

    arm();
    r = pSendMessageW(h, WM_SETTEXT, 0, (LPARAM)L"Second");
    line("step 4, WM_SETTEXT \"Second\" (W): ret=%ld err=%s", (long)r, leif(0));

    buf[0] = 0;
    arm();
    r = pSendMessageW(h, WM_GETTEXT, 64, (LPARAM)buf);
    buf[63] = 0;
    line("step 5, WM_GETTEXT after the set: ret=%ld text=%s", (long)r, r > 0 ? ws(buf) : "-");

    buf[0] = 0;
    arm();
    rr = pGetWindowTextW(h, buf, 64);
    line("step 6, GetWindowTextW after the set: ret=%d text=%s", rr, rr > 0 ? ws(buf) : "-");

    arm();
    r = pSendMessageA(h, WM_SETTEXT, 0, (LPARAM)"Third");
    line("step 7, WM_SETTEXT \"Third\" (A): ret=%ld", (long)r);

    buf[0] = 0;
    arm();
    r = pSendMessageW(h, WM_GETTEXT, 64, (LPARAM)buf);
    buf[63] = 0;
    line("step 8, WM_GETTEXT after the A set: ret=%ld text=%s", (long)r, r > 0 ? ws(buf) : "-");

    /* The red paths: a NULL hwnd. */
    buf[0] = 0;
    arm();
    r = pSendMessageW(NULL, WM_GETTEXT, 64, (LPARAM)buf);
    line("WM_GETTEXT on a NULL hwnd: ret=%ld err=%s", (long)r, leif(r == 0));
    arm();
    rr = pGetWindowTextW(NULL, buf, 64);
    line("GetWindowTextW on a NULL hwnd: ret=%d err=%s", rr, leif(rr == 0));

    destroy(h);
    destroy(parent);
}

/* --- style --------------------------------------------------------- */

static void sec_style(void)
{
    static const struct {
        DWORD style;
        const char *name;
    } cases[] = {
        { BS_CHECKBOX, "BS_CHECKBOX" },
        { BS_AUTOCHECKBOX, "BS_AUTOCHECKBOX" },
        { BS_RADIOBUTTON, "BS_RADIOBUTTON" },
        { BS_AUTO3STATE, "BS_AUTO3STATE" },
        { BS_GROUPBOX, "BS_GROUPBOX" },
        { 0, NULL }
    };
    HWND parent, h;
    int i;
    BOOL ok;

    ok = resolve_one("CreateWindowExW", (void **)&pCreateWindowExW);
    ok = resolve_one("GetWindowLongW", (void **)&pGetWindowLongW) && ok;
    ok = resolve_one("GetWindowLongA", (void **)&pGetWindowLongA) && ok;
    ok = resolve_one("DestroyWindow", (void **)&pDestroyWindow) && ok;
    if (!ok) {
        return;
    }

    parent = make_parent();
    if (parent == NULL) {
        line("CreateWindowExW(STATIC parent): non-NULL no");
        return;
    }
    line("CreateWindowExW(STATIC parent): non-NULL yes");

    for (i = 0; cases[i].name != NULL; i++) {
        arm();
        h = make_button(parent, cases[i].style, L"Label", 100 + i, 10, 10 + 30 * i, 160, 24, 1);
        if (h == NULL) {
            line("CreateWindowExW(%s): non-NULL no err=%s", cases[i].name, leif(1));
            continue;
        }
        style_line("GetWindowLongW(GWL_STYLE)", pGetWindowLongW(h, GWL_STYLE));
        line("  GetWindowLongA(GWL_STYLE): style=0x%08lX same as W: %s", (unsigned long)pGetWindowLongA(h, GWL_STYLE),
             yesno(pGetWindowLongA(h, GWL_STYLE) == pGetWindowLongW(h, GWL_STYLE)));
        destroy(h);
    }

    /* The red path: a NULL hwnd reads as 0. */
    arm();
    {
        LONG st = pGetWindowLongW(NULL, GWL_STYLE);
        line("GetWindowLongW(NULL, GWL_STYLE): ret=%ld err=%s", (long)st, leif(st == 0));
    }

    destroy(parent);
}

/* --- layout -------------------------------------------------------- */

static void sec_layout(void)
{
    HWND parent, shown, hidden;
    RECT r, pr, cr, pcr;
    BOOL ok;

    ok = resolve_one("CreateWindowExW", (void **)&pCreateWindowExW);
    ok = resolve_one("GetWindowRect", (void **)&pGetWindowRect) && ok;
    ok = resolve_one("GetClientRect", (void **)&pGetClientRect) && ok;
    ok = resolve_one("IsWindowVisible", (void **)&pIsWindowVisible) && ok;
    ok = resolve_one("DestroyWindow", (void **)&pDestroyWindow) && ok;
    if (!ok) {
        return;
    }

    parent = make_parent();
    if (parent == NULL) {
        line("CreateWindowExW(STATIC parent): non-NULL no");
        return;
    }
    shown = make_button(parent, BS_AUTOCHECKBOX, L"Shown", 100, 30, 40, 120, 24, 1);
    hidden = make_button(parent, BS_CHECKBOX, L"Hidden", 100, 160, 30, 120, 24, 0);
    line("the buttons at (30,40,120,24) and (160,30,120,24): shown non-NULL %s, hidden non-NULL %s",
         yesno(shown != NULL), yesno(hidden != NULL));

    arm();
    ok = pGetWindowRect(shown, &r) && pGetWindowRect(parent, &pr);
    line("GetWindowRect of the button and its parent: ret=%s", yesno(ok));
    if (ok) {
        line("  the button relative to its parent: x=%d y=%d w=%d h=%d", (int)(r.left - pr.left),
             (int)(r.top - pr.top), (int)(r.right - r.left), (int)(r.bottom - r.top));
    }
    arm();
    ok = pGetClientRect(shown, &cr) && pGetClientRect(parent, &pcr);
    line("GetClientRect of the button and its parent: ret=%s", yesno(ok));
    if (ok) {
        line("  client sizes: button w=%d h=%d, parent w=%d h=%d", (int)(cr.right - cr.left),
             (int)(cr.bottom - cr.top), (int)(pcr.right - pcr.left), (int)(pcr.bottom - pcr.top));
    }

    arm();
    {
        BOOL v = pIsWindowVisible(shown);
        line("IsWindowVisible of the WS_VISIBLE button: ret=%d err=%s", v, leif(v == 0));
    }
    arm();
    {
        BOOL v = pIsWindowVisible(hidden);
        line("IsWindowVisible of the hidden button: ret=%d err=%s", v, leif(v == 0));
    }

    /* The red paths: a NULL hwnd. */
    arm();
    ok = pGetWindowRect(NULL, &r);
    line("GetWindowRect(NULL): ret=%d err=%s", ok, leif(ok == 0));
    arm();
    ok = pGetClientRect(NULL, &cr);
    line("GetClientRect(NULL): ret=%d err=%s", ok, leif(ok == 0));

    if (shown != NULL) {
        destroy(shown);
    }
    if (hidden != NULL) {
        destroy(hidden);
    }
    destroy(parent);
}

/* --- check --------------------------------------------------------- */

static void sec_check(void)
{
    HWND parent, box, abox;
    LRESULT r, c;
    BOOL ok;

    ok = resolve_one("CreateWindowExW", (void **)&pCreateWindowExW);
    ok = resolve_one("SendMessageW", (void **)&pSendMessageW) && ok;
    ok = resolve_one("DestroyWindow", (void **)&pDestroyWindow) && ok;
    if (!ok) {
        return;
    }

    parent = make_parent();
    box = parent != NULL ? make_button(parent, BS_CHECKBOX, L"Box", 100, 10, 10, 120, 24, 1) : NULL;
    abox = parent != NULL ? make_button(parent, BS_AUTOCHECKBOX, L"Auto", 101, 10, 40, 120, 24, 1) : NULL;
    line("the BS_CHECKBOX and BS_AUTOCHECKBOX: non-NULL %s %s", yesno(box != NULL), yesno(abox != NULL));
    if (box == NULL || abox == NULL) {
        destroy(parent);
        return;
    }

    arm();
    c = pSendMessageW(box, BM_GETCHECK, 0, 0);
    line("BM_GETCHECK at start: %s", check_name(c));
    arm();
    r = pSendMessageW(box, BM_SETCHECK, BST_CHECKED, 0);
    c = pSendMessageW(box, BM_GETCHECK, 0, 0);
    line("BM_SETCHECK(BST_CHECKED): ret=%ld, BM_GETCHECK after: %s", (long)r, check_name(c));
    arm();
    r = pSendMessageW(box, BM_SETCHECK, BST_UNCHECKED, 0);
    c = pSendMessageW(box, BM_GETCHECK, 0, 0);
    line("BM_SETCHECK(BST_UNCHECKED): ret=%ld, BM_GETCHECK after: %s", (long)r, check_name(c));
    arm();
    r = pSendMessageW(box, BM_SETCHECK, BST_INDETERMINATE, 0);
    c = pSendMessageW(box, BM_GETCHECK, 0, 0);
    line("BM_SETCHECK(BST_INDETERMINATE) on a two-state box: ret=%ld, BM_GETCHECK after: %s", (long)r,
         check_name(c));

    arm();
    c = pSendMessageW(abox, BM_GETCHECK, 0, 0);
    line("the auto check box, BM_GETCHECK at start: %s", check_name(c));
    arm();
    r = pSendMessageW(abox, BM_SETCHECK, BST_CHECKED, 0);
    c = pSendMessageW(abox, BM_GETCHECK, 0, 0);
    line("the auto check box, BM_SETCHECK(BST_CHECKED): ret=%ld, BM_GETCHECK after: %s", (long)r, check_name(c));

    /* The red paths: an out-of-range state, and a NULL hwnd. */
    arm();
    r = pSendMessageW(box, BM_SETCHECK, 0xFFFFFFFF, 0);
    c = pSendMessageW(box, BM_GETCHECK, 0, 0);
    line("BM_SETCHECK(0xFFFFFFFF): ret=%ld, BM_GETCHECK after: %s", (long)r, check_name(c));
    arm();
    r = pSendMessageW(NULL, BM_GETCHECK, 0, 0);
    line("BM_GETCHECK on a NULL hwnd: ret=%ld err=%s", (long)r, leif(r == 0));

    destroy(box);
    destroy(abox);
    destroy(parent);
}

/* --- radiogrp ------------------------------------------------------- */

static void sec_radiogrp(void)
{
    HWND parent, first, second;
    LRESULT r, c1, c2;
    BOOL ok;

    ok = resolve_one("CreateWindowExW", (void **)&pCreateWindowExW);
    ok = resolve_one("SendMessageW", (void **)&pSendMessageW) && ok;
    ok = resolve_one("DestroyWindow", (void **)&pDestroyWindow) && ok;
    if (!ok) {
        return;
    }

    parent = make_parent();
    /* WS_GROUP on the first starts the group; the second is in it. */
    first = parent != NULL
                ? make_button(parent, BS_RADIOBUTTON | WS_GROUP, L"Degrees", 100, 10, 10, 120, 24, 1)
                : NULL;
    second = parent != NULL ? make_button(parent, BS_RADIOBUTTON, L"Radians", 101, 10, 40, 120, 24, 1) : NULL;
    line("two BS_RADIOBUTTONs, WS_GROUP on the first: non-NULL %s %s", yesno(first != NULL),
         yesno(second != NULL));
    if (first == NULL || second == NULL) {
        destroy(parent);
        return;
    }

    arm();
    c1 = pSendMessageW(first, BM_GETCHECK, 0, 0);
    c2 = pSendMessageW(second, BM_GETCHECK, 0, 0);
    line("at start: first %s, second %s", check_name(c1), check_name(c2));

    arm();
    r = pSendMessageW(first, BM_SETCHECK, BST_CHECKED, 0);
    c1 = pSendMessageW(first, BM_GETCHECK, 0, 0);
    c2 = pSendMessageW(second, BM_GETCHECK, 0, 0);
    line("BM_SETCHECK(first, BST_CHECKED): ret=%ld; first %s, second %s", (long)r, check_name(c1), check_name(c2));
    line("  checking the first left the second unchecked: %s", yesno(c1 == BST_CHECKED && c2 == BST_UNCHECKED));

    arm();
    r = pSendMessageW(second, BM_SETCHECK, BST_CHECKED, 0);
    c1 = pSendMessageW(first, BM_GETCHECK, 0, 0);
    c2 = pSendMessageW(second, BM_GETCHECK, 0, 0);
    line("BM_SETCHECK(second, BST_CHECKED): ret=%ld; first %s, second %s", (long)r, check_name(c1), check_name(c2));
    line("  checking the second left the first unchecked: %s", yesno(c2 == BST_CHECKED && c1 == BST_UNCHECKED));

    /* The red path: a NULL hwnd. */
    arm();
    r = pSendMessageW(NULL, BM_SETCHECK, BST_CHECKED, 0);
    line("BM_SETCHECK on a NULL hwnd: ret=%ld err=%s", (long)r, leif(r == 0));

    destroy(first);
    destroy(second);
    destroy(parent);
}

static const section_t sections[] = {
    { "create", sec_create, F2KT_ALWAYS },
    { "text", sec_text, F2KT_ALWAYS },
    { "style", sec_style, F2KT_ALWAYS },
    { "layout", sec_layout, F2KT_ALWAYS },
    { "check", sec_check, F2KT_ALWAYS },
    { "radiogrp", sec_radiogrp, F2KT_ALWAYS },
    { NULL, NULL, 0 }
};

int main(int argc, char **argv)
{
    return run_sections("btnctl", sections, argc, argv);
}
