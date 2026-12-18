/*
 * topmost - the z-order bands a taskbar relies on: a WS_EX_TOPMOST
 * window above every non-topmost one whatever the creation order,
 * SetWindowPos's HWND_TOPMOST/HWND_NOTOPMOST moving a window between
 * the bands, and an owned window above its owner.
 *
 * Every export observed is reached through GetProcAddress: a missing
 * one prints "<Name>: absent" and ends its section only.
 *
 * No handle value is printed: only whether one came back and how two
 * compare. "X above Y" is walked through GetWindow(GW_HWNDPREV) from
 * Y upward (bounded at 512 steps), so other windows on the machine
 * interleaving the chain cannot change the answer. The fixture's
 * windows are small, visible and cascaded at the top left, and every
 * one is destroyed before its section ends.
 *
 * Sections (run all with no argument, or one by name):
 *
 *   bands    three top-level windows: A (plain), B (WS_EX_TOPMOST),
 *            C (plain, created after B); the pairwise above/below
 *            relations (B above A, B above C, C above A)
 *   toggle   SetWindowPos of B to HWND_NOTOPMOST and back to
 *            HWND_TOPMOST (SWP_NOMOVE|SWP_NOSIZE|SWP_NOACTIVATE),
 *            the relations after each; then C to HWND_TOPMOST, the
 *            C-against-B relation
 *   owned    a popup D owned by A (GetWindow(GW_OWNER) against A,
 *            D above A); A set to HWND_TOPMOST and back, D against A
 *            after each
 *
 * Build (real Windows 2000 machine, MSVC 6; tests\build.bat topmost):
 *   cl /nologo /I .. /DF2KT_SOURCE_CRC=0x%F2KT_CRC% topmost.c user32.lib
 */

#include "../common/f2kt.h"

/* GetWindow's commands and SetWindowPos's inserts and flags (winuser.h's). */
#define GW_HWNDPREV_ 3
#define GW_OWNER_ 4
#define HWND_TOPMOST_ ((HWND)-1)
#define HWND_NOTOPMOST_ ((HWND)-2)
#define SWP_NOMOVE_ 0x0002
#define SWP_NOSIZE_ 0x0001
#define SWP_NOACTIVATE_ 0x0010

/* The window styles observed (winuser.h's). */
#define WS_POPUP_ 0x80000000L
#define WS_VISIBLE_ 0x10000000L
#define WS_EX_TOPMOST_ 0x00000008L

typedef HWND (WINAPI *get_window_t)(HWND, UINT);
typedef BOOL (WINAPI *set_pos_t)(HWND, HWND, int, int, int, int, UINT);

/* The export by name, or NULL with "<name>: absent" printed. */
static FARPROC resolve(const char *name)
{
    FARPROC p = GetProcAddress(GetModuleHandleA("user32.dll"), name);

    if (p == NULL) {
        line("%s: absent", name);
    }
    return p;
}

static LRESULT CALLBACK wndproc(HWND hwnd, UINT msg, WPARAM wParam, LPARAM lParam)
{
    return DefWindowProcA(hwnd, msg, wParam, lParam);
}

static int class_registered;

/* A small visible popup of the fixture's own class, at `index`'s cascade slot. */
static HWND make_window(DWORD exstyle, HWND owner, int index)
{
    if (!class_registered) {
        WNDCLASSA wc;

        ZeroMemory(&wc, sizeof wc);
        wc.lpfnWndProc = wndproc;
        wc.hInstance = GetModuleHandleA(NULL);
        wc.lpszClassName = "F2KTopmost";
        RegisterClassA(&wc);
        class_registered = 1;
    }
    return CreateWindowExA(exstyle, "F2KTopmost", "t", WS_POPUP_ | WS_VISIBLE_,
                           10 + 24 * index, 10 + 24 * index, 64, 48, owner, NULL,
                           GetModuleHandleA(NULL), NULL);
}

/* Whether `x` sits above `y` in the z-order: walk up from `y` (bounded). */
static int above(get_window_t get_window, HWND x, HWND y)
{
    HWND cur;
    int steps;

    cur = y;
    for (steps = 0; steps < 512; steps++) {
        cur = get_window(cur, GW_HWNDPREV_);
        if (cur == NULL) {
            return 0;
        }
        if (cur == x) {
            return 1;
        }
    }
    return 0;
}

/* The pairwise relations of three windows, by name. */
static void relations(get_window_t get_window, const char *n1, HWND w1,
                      const char *n2, HWND w2, const char *n3, HWND w3)
{
    line("  %s above %s: %s", n1, n2, yesno(above(get_window, w1, w2)));
    line("  %s above %s: %s", n1, n3, yesno(above(get_window, w1, w3)));
    line("  %s above %s: %s", n2, n3, yesno(above(get_window, w2, w3)));
}

static void sec_bands(void)
{
    HWND a, b, c;
    get_window_t get_window = (get_window_t)resolve("GetWindow");
    FARPROC destroy = resolve("DestroyWindow");

    if (get_window == NULL || destroy == NULL) {
        return;
    }
    a = make_window(0, NULL, 0);
    b = make_window(WS_EX_TOPMOST_, NULL, 1);
    c = make_window(0, NULL, 2);
    line("A, B (topmost), C created: non-NULL %s %s %s",
         yesno(a != NULL), yesno(b != NULL), yesno(c != NULL));
    if (a == NULL || b == NULL || c == NULL) {
        goto done;
    }
    relations(get_window, "B", b, "A", a, "C", c);

done:
    if (c != NULL) {
        ((BOOL (WINAPI *)(HWND))destroy)(c);
    }
    if (b != NULL) {
        ((BOOL (WINAPI *)(HWND))destroy)(b);
    }
    if (a != NULL) {
        ((BOOL (WINAPI *)(HWND))destroy)(a);
    }
}

static void sec_toggle(void)
{
    HWND a, b, c;
    set_pos_t set_pos = (set_pos_t)resolve("SetWindowPos");
    get_window_t get_window = (get_window_t)resolve("GetWindow");
    FARPROC destroy = resolve("DestroyWindow");
    BOOL r;

    if (set_pos == NULL || get_window == NULL || destroy == NULL) {
        return;
    }
    a = make_window(0, NULL, 0);
    b = make_window(WS_EX_TOPMOST_, NULL, 1);
    c = make_window(0, NULL, 2);
    if (a == NULL || b == NULL || c == NULL) {
        line("A, B, C created: non-NULL %s %s %s",
             yesno(a != NULL), yesno(b != NULL), yesno(c != NULL));
        goto done;
    }
    line("created: B (topmost) above A and C:");
    relations(get_window, "B", b, "A", a, "C", c);

    arm();
    r = set_pos(b, HWND_NOTOPMOST_, 0, 0, 0, 0, SWP_NOMOVE_ | SWP_NOSIZE_ | SWP_NOACTIVATE_);
    line("SetWindowPos(B, HWND_NOTOPMOST): ret=%d err=%s", r, leif(!r));
    relations(get_window, "B", b, "A", a, "C", c);

    arm();
    r = set_pos(b, HWND_TOPMOST_, 0, 0, 0, 0, SWP_NOMOVE_ | SWP_NOSIZE_ | SWP_NOACTIVATE_);
    line("SetWindowPos(B, HWND_TOPMOST): ret=%d err=%s", r, leif(!r));
    relations(get_window, "B", b, "A", a, "C", c);

    arm();
    r = set_pos(c, HWND_TOPMOST_, 0, 0, 0, 0, SWP_NOMOVE_ | SWP_NOSIZE_ | SWP_NOACTIVATE_);
    line("SetWindowPos(C, HWND_TOPMOST): ret=%d err=%s", r, leif(!r));
    line("  C above B: %s", yesno(above(get_window, c, b)));
    line("  C above A: %s", yesno(above(get_window, c, a)));

done:
    if (c != NULL) {
        ((BOOL (WINAPI *)(HWND))destroy)(c);
    }
    if (b != NULL) {
        ((BOOL (WINAPI *)(HWND))destroy)(b);
    }
    if (a != NULL) {
        ((BOOL (WINAPI *)(HWND))destroy)(a);
    }
}

static void sec_owned(void)
{
    HWND a, d;
    set_pos_t set_pos = (set_pos_t)resolve("SetWindowPos");
    get_window_t get_window = (get_window_t)resolve("GetWindow");
    FARPROC destroy = resolve("DestroyWindow");
    BOOL r;

    if (set_pos == NULL || get_window == NULL || destroy == NULL) {
        return;
    }
    a = make_window(0, NULL, 0);
    d = make_window(0, a, 1);
    line("A and owned D created: non-NULL %s %s", yesno(a != NULL), yesno(d != NULL));
    if (a == NULL || d == NULL) {
        goto done;
    }
    line("GetWindow(D, GW_OWNER) == A: %s", yesno(get_window(d, GW_OWNER_) == a));
    line("  D above A: %s", yesno(above(get_window, d, a)));

    arm();
    r = set_pos(a, HWND_TOPMOST_, 0, 0, 0, 0, SWP_NOMOVE_ | SWP_NOSIZE_ | SWP_NOACTIVATE_);
    line("SetWindowPos(A, HWND_TOPMOST): ret=%d err=%s", r, leif(!r));
    line("  D above A: %s", yesno(above(get_window, d, a)));

    arm();
    r = set_pos(a, HWND_NOTOPMOST_, 0, 0, 0, 0, SWP_NOMOVE_ | SWP_NOSIZE_ | SWP_NOACTIVATE_);
    line("SetWindowPos(A, HWND_NOTOPMOST): ret=%d err=%s", r, leif(!r));
    line("  D above A: %s", yesno(above(get_window, d, a)));

done:
    if (d != NULL) {
        ((BOOL (WINAPI *)(HWND))destroy)(d);
    }
    if (a != NULL) {
        ((BOOL (WINAPI *)(HWND))destroy)(a);
    }
}

static const section_t sections[] = {
    { "bands", sec_bands, F2KT_ALWAYS },
    { "toggle", sec_toggle, F2KT_ALWAYS },
    { "owned", sec_owned, F2KT_ALWAYS },
    { NULL, NULL, 0 }
};

int main(int argc, char **argv)
{
    return run_sections("topmost", sections, argc, argv);
}
