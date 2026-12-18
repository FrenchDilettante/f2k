/*
 * deskwnd - the desktop window itself, the root every top-level window
 * hangs below: its geometry against the screen's, its class name, its
 * style bits, its place in the z-order, and whether the enumeration
 * APIs list it.
 *
 * Every export observed is reached through GetProcAddress: a missing
 * one prints "<Name>: absent" and ends its section only. GetSystemMetrics
 * and DefWindowProcA (the own window's proc), which F2K has, are imported.
 *
 * No handle value is printed: only whether one came back and how two
 * compare. The class name prints as the API answers it (a fixed
 * Windows value, the same on any machine). Style bits print as
 * yes/no per bit, never the raw value. The one window the fixture
 * makes is hidden and destroyed before its section ends.
 *
 * Sections (run all with no argument, or one by name):
 *
 *   geometry  GetDesktopWindow (non-NULL?); GetWindowRect of it
 *             against GetSystemMetrics SM_CXSCREEN/SM_CYSCREEN (left
 *             and top zero? right and bottom the screen's?);
 *             GetParent of it (NULL?); IsWindowVisible; GetWindow of
 *             it GW_CHILD (a first child?) and GW_HWNDNEXT (NULL?
 *             the bottom of the z-order?)
 *   class     GetClassNameA and W of the desktop window (the name as
 *             answered); GetWindowLongA and W of GWL_STYLE (WS_POPUP,
 *             WS_CLIPCHILDREN, WS_VISIBLE, WS_CHILD set?) and of
 *             GWL_EXSTYLE (zero?)
 *   enum      EnumWindows over the desktop: how many top-level windows
 *             it lists, whether the desktop window itself is among
 *             them, whether the fixture's own hidden top-level window
 *             is (its own class, F2KDeskWnd, registered first so the
 *             creation succeeds), and whether the desktop window's
 *             first child (its GW_CHILD) is; the callback also stops
 *             the enumeration early on the second call (the return then)
 *
 * Build (real Windows 2000 machine, MSVC 6; tests\build.bat deskwnd):
 *   cl /nologo /I .. /DF2KT_SOURCE_CRC=0x%F2KT_CRC% deskwnd.c user32.lib
 */

#include "../common/f2kt.h"

/* GetWindow's commands (winuser.h's). */
#define GW_CHILD_ 5
#define GW_HWNDNEXT_ 2

/* GetWindowLong's indices (winuser.h's). */
#define GWL_STYLE_ (-16)
#define GWL_EXSTYLE_ (-20)

/* The style bits observed (winuser.h's). */
#define WS_POPUP_ 0x80000000L
#define WS_CHILD_ 0x40000000L
#define WS_VISIBLE_ 0x10000000L
#define WS_CLIPCHILDREN_ 0x02000000L

typedef BOOL (WINAPI *enum_wnd_t)(WNDENUMPROC, LPARAM);
typedef int (WINAPI *get_class_a_t)(HWND, LPSTR, int);
typedef int (WINAPI *get_class_w_t)(HWND, LPWSTR, int);
typedef LONG (WINAPI *get_long_a_t)(HWND, int);
typedef LONG (WINAPI *get_long_w_t)(HWND, int);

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

struct enum_state {
    HWND desktop;
    HWND own;
    HWND first_child;
    long count;
    int desktop_listed;
    int own_listed;
    int child_listed;
    int stop_after;
};

/* The EnumWindows callback: count, and whether each watched window appears. */
static BOOL CALLBACK enum_proc(HWND hwnd, LPARAM lParam)
{
    struct enum_state *st = (struct enum_state *)lParam;

    st->count++;
    if (hwnd == st->desktop) {
        st->desktop_listed = 1;
    }
    if (hwnd == st->own) {
        st->own_listed = 1;
    }
    if (hwnd == st->first_child) {
        st->child_listed = 1;
    }
    if (st->stop_after && st->count >= st->stop_after) {
        return FALSE;
    }
    return TRUE;
}

static void sec_geometry(void)
{
    HWND desktop, child, next, parent;
    RECT rc;
    int cx, cy;
    BOOL visible;
    FARPROC get_desktop = resolve("GetDesktopWindow");
    FARPROC get_rect = resolve("GetWindowRect");
    FARPROC get_parent = resolve("GetParent");
    FARPROC is_visible = resolve("IsWindowVisible");
    FARPROC get_window = resolve("GetWindow");

    if (get_desktop == NULL || get_rect == NULL || get_parent == NULL ||
        is_visible == NULL || get_window == NULL) {
        return;
    }
    desktop = ((HWND (WINAPI *)(void))get_desktop)();
    line("GetDesktopWindow: non-NULL %s", yesno(desktop != NULL));
    if (desktop == NULL) {
        return;
    }

    arm();
    cx = GetSystemMetrics(SM_CXSCREEN);
    cy = GetSystemMetrics(SM_CYSCREEN);
    if (((BOOL (WINAPI *)(HWND, RECT *))get_rect)(desktop, &rc)) {
        line("GetWindowRect: left==0 %s, top==0 %s, right==SM_CXSCREEN %s, bottom==SM_CYSCREEN %s",
             yesno(rc.left == 0), yesno(rc.top == 0),
             yesno(rc.right == cx), yesno(rc.bottom == cy));
    } else {
        line("GetWindowRect: ret=0 err=%s", leif(1));
    }

    parent = ((HWND (WINAPI *)(HWND))get_parent)(desktop);
    line("GetParent(desktop): NULL %s", yesno(parent == NULL));

    visible = ((BOOL (WINAPI *)(HWND))is_visible)(desktop);
    line("IsWindowVisible(desktop): %s", yesno(visible));

    child = ((HWND (WINAPI *)(HWND, UINT))get_window)(desktop, GW_CHILD_);
    line("GetWindow(desktop, GW_CHILD): non-NULL %s", yesno(child != NULL));
    next = ((HWND (WINAPI *)(HWND, UINT))get_window)(desktop, GW_HWNDNEXT_);
    line("GetWindow(desktop, GW_HWNDNEXT): NULL %s", yesno(next == NULL));
}

static void sec_class(void)
{
    HWND desktop;
    char nameA[64];
    WCHAR nameW[64];
    LONG style, exstyle;
    int n;
    FARPROC get_desktop = resolve("GetDesktopWindow");
    FARPROC get_class_a = resolve("GetClassNameA");
    FARPROC get_class_w = resolve("GetClassNameW");
    FARPROC get_long_a = resolve("GetWindowLongA");
    FARPROC get_long_w = resolve("GetWindowLongW");

    if (get_desktop == NULL || get_class_a == NULL || get_class_w == NULL ||
        get_long_a == NULL || get_long_w == NULL) {
        return;
    }
    desktop = ((HWND (WINAPI *)(void))get_desktop)();
    if (desktop == NULL) {
        line("GetDesktopWindow: NULL");
        return;
    }

    nameA[0] = '\0';
    arm();
    n = ((get_class_a_t)get_class_a)(desktop, nameA, sizeof nameA);
    line("GetClassNameA(desktop): len=%d err=%s name=%s", n, leif(n == 0), nameA);

    nameW[0] = 0;
    arm();
    n = ((get_class_w_t)get_class_w)(desktop, nameW, 64);
    line("GetClassNameW(desktop): len=%d err=%s name=%s", n, leif(n == 0), ws(nameW));

    style = ((get_long_a_t)get_long_a)(desktop, GWL_STYLE_);
    line("GetWindowLongA(GWL_STYLE): WS_POPUP %s, WS_CLIPCHILDREN %s, WS_VISIBLE %s, WS_CHILD %s",
         yesno((style & WS_POPUP_) != 0), yesno((style & WS_CLIPCHILDREN_) != 0),
         yesno((style & WS_VISIBLE_) != 0), yesno((style & WS_CHILD_) != 0));
    exstyle = ((get_long_a_t)get_long_a)(desktop, GWL_EXSTYLE_);
    line("GetWindowLongA(GWL_EXSTYLE): zero %s", yesno(exstyle == 0));

    style = ((get_long_w_t)get_long_w)(desktop, GWL_STYLE_);
    line("GetWindowLongW(GWL_STYLE): WS_POPUP %s, WS_CLIPCHILDREN %s, WS_VISIBLE %s, WS_CHILD %s",
         yesno((style & WS_POPUP_) != 0), yesno((style & WS_CLIPCHILDREN_) != 0),
         yesno((style & WS_VISIBLE_) != 0), yesno((style & WS_CHILD_) != 0));
}

static void sec_enum(void)
{
    HWND desktop, own;
    struct enum_state st;
    BOOL r;
    FARPROC get_desktop = resolve("GetDesktopWindow");
    FARPROC get_window = resolve("GetWindow");
    FARPROC enum_windows = resolve("EnumWindows");
    FARPROC create_window = resolve("CreateWindowExA");
    FARPROC destroy_window = resolve("DestroyWindow");

    if (get_desktop == NULL || get_window == NULL || enum_windows == NULL ||
        create_window == NULL || destroy_window == NULL) {
        return;
    }
    desktop = ((HWND (WINAPI *)(void))get_desktop)();
    if (desktop == NULL) {
        line("GetDesktopWindow: NULL");
        return;
    }

    /* Register the fixture's own class first, so the own-window creation succeeds
     * (without it CreateWindowExA fails and the own-window checks are vacuous). */
    {
        FARPROC register_class = resolve("RegisterClassA");

        if (register_class != NULL) {
            WNDCLASSA wc;

            ZeroMemory(&wc, sizeof wc);
            wc.lpfnWndProc = wndproc;
            wc.hInstance = GetModuleHandleA(NULL);
            wc.lpszClassName = "F2KDeskWnd";
            ((ATOM (WINAPI *)(const WNDCLASSA *))register_class)(&wc);
        }
    }

    own = ((HWND (WINAPI *)(DWORD, LPCSTR, LPCSTR, DWORD, int, int, int, int,
                           HWND, HMENU, HINSTANCE, LPVOID))create_window)(
        0, "F2KDeskWnd", "deskwnd own", WS_POPUP_, 0, 0, 32, 32,
        NULL, NULL, GetModuleHandleA(NULL), NULL);
    line("own hidden top-level window: non-NULL %s", yesno(own != NULL));

    memset(&st, 0, sizeof st);
    st.desktop = desktop;
    st.own = own;
    st.first_child = ((HWND (WINAPI *)(HWND, UINT))get_window)(desktop, GW_CHILD_);
    arm();
    r = ((enum_wnd_t)enum_windows)(enum_proc, (LPARAM)&st);
    line("EnumWindows: ret=%d err=%s count=%ld", r, leif(!r), st.count);
    line("  the desktop window listed: %s", yesno(st.desktop_listed));
    line("  the fixture's own window listed: %s", yesno(st.own_listed));
    line("  the desktop's first child listed: %s", yesno(st.child_listed));

    memset(&st, 0, sizeof st);
    st.desktop = desktop;
    st.stop_after = 2;
    arm();
    r = ((enum_wnd_t)enum_windows)(enum_proc, (LPARAM)&st);
    line("EnumWindows stopped after 2: ret=%d err=%s count=%ld", r, leif(!r), st.count);

    if (own != NULL) {
        ((BOOL (WINAPI *)(HWND))destroy_window)(own);
    }
}

static const section_t sections[] = {
    { "geometry", sec_geometry, F2KT_ALWAYS },
    { "class", sec_class, F2KT_ALWAYS },
    { "enum", sec_enum, F2KT_ALWAYS },
    { NULL, NULL, 0 }
};

int main(int argc, char **argv)
{
    return run_sections("deskwnd", sections, argc, argv);
}
