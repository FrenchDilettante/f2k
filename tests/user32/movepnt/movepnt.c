/*
 * movepnt - what SetWindowPos repaints: a window moved, sized and hidden
 * over another, and a move without a redraw. The messages each window
 * receives while the call runs and then from a pump, and the update
 * regions the call leaves.
 *
 * Two top-most popups of the program's own class (no class style, a
 * white background), each with WS_BORDER, shown without activation at
 * the screen's top-left corner: the lower one at (0, 0), 160x120, and
 * the upper one made after it at (80, 60), 120x90, over the lower one's
 * lower right. Each section makes them anew. The procedure records
 * WM_SHOWWINDOW, WM_WINDOWPOSCHANGING, WM_NCCALCSIZE,
 * WM_WINDOWPOSCHANGED, WM_MOVE, WM_SIZE, WM_NCPAINT, WM_ERASEBKGND and
 * WM_PAINT (BeginPaint's fErase and rcPaint, in client coordinates)
 * per window, and the records print after each step. Nothing drawn on
 * the screen is read back.
 *
 * Conventions as the other fixtures on f2kt.h: no handle value or
 * address is printed; every call under observation is armed with the
 * last-error sentinel and its line prints ret= and err=.
 *
 * Sections (run all with no argument, or one by name):
 *
 *   move      MoveWindow of the upper window 40 pixels to the right,
 *             bRepaint TRUE: its bits move with it, what it uncovered
 *             of the lower window is that window's to paint
 *   size      MoveWindow of the upper window 40 pixels wider, in place,
 *             bRepaint TRUE: what of it is new to paint
 *   hide      ShowWindow(SW_HIDE) of the upper window: what it
 *             uncovered of the lower window
 *   noredraw  MoveWindow of the upper window 40 pixels to the right,
 *             bRepaint FALSE: nothing to paint
 *
 * Build (real Windows 2000 machine, MSVC 6; tests\build.bat movepnt):
 *   cl /nologo /I .. /DF2KT_SOURCE_CRC=0x%F2KT_CRC% movepnt.c user32.lib gdi32.lib
 */

#include "../common/f2kt.h"

static HWND lower, upper;

/* --- the log ----------------------------------------------------------- */

#define LOG_MAX 32
static char log_lines[LOG_MAX][96];
static int log_count;

static void note(const char *fmt, ...)
{
    va_list ap;

    if (log_count == LOG_MAX) {
        return;
    }
    va_start(ap, fmt);
    _vsnprintf(log_lines[log_count], sizeof log_lines[0] - 1, fmt, ap);
    log_lines[log_count][sizeof log_lines[0] - 1] = '\0';
    va_end(ap);
    log_count++;
}

static void print_log(const char *what)
{
    int i;

    line("%s: %d message(s)", what, log_count);
    for (i = 0; i < log_count; i++) {
        line("    %s", log_lines[i]);
    }
    log_count = 0;
}

static const char *who(HWND h)
{
    return h == upper ? "the upper window" : h == lower ? "the lower window" : "another";
}

/* A rectangle in `h`'s client coordinates: "the client area" when it is
 * all of it. */
static const char *client_rect(HWND h, const RECT *r)
{
    static char b[2][64];
    static int n;
    char *s = b[n++ & 1];
    RECT c;

    GetClientRect(h, &c);
    if (IsRectEmpty(r)) {
        return "empty";
    }
    if (EqualRect(r, &c)) {
        return "the client area";
    }
    sprintf(s, "(%ld,%ld)-(%ld,%ld)", r->left, r->top, r->right, r->bottom);
    return s;
}

static LRESULT CALLBACK movepnt_proc(HWND h, UINT msg, WPARAM wparam, LPARAM lparam)
{
    PAINTSTRUCT ps;

    switch (msg) {
    case WM_SHOWWINDOW:
        note("%s: WM_SHOWWINDOW wParam=%d", who(h), (int)wparam);
        break;
    case WM_WINDOWPOSCHANGING:
        note("%s: WM_WINDOWPOSCHANGING", who(h));
        break;
    case WM_NCCALCSIZE:
        note("%s: WM_NCCALCSIZE wParam=%d", who(h), (int)wparam);
        break;
    case WM_WINDOWPOSCHANGED:
        note("%s: WM_WINDOWPOSCHANGED", who(h));
        break;
    case WM_MOVE:
        note("%s: WM_MOVE", who(h));
        break;
    case WM_SIZE:
        note("%s: WM_SIZE", who(h));
        break;
    case WM_NCPAINT:
        note("%s: WM_NCPAINT", who(h));
        break;
    case WM_ERASEBKGND:
        note("%s: WM_ERASEBKGND", who(h));
        break;
    case WM_PAINT:
        BeginPaint(h, &ps);
        note("%s: WM_PAINT, fErase %d, rcPaint %s", who(h), ps.fErase, client_rect(h, &ps.rcPaint));
        EndPaint(h, &ps);
        return 0;
    }
    return DefWindowProcW(h, msg, wparam, lparam);
}

static void pump(void)
{
    MSG m;

    while (PeekMessageW(&m, NULL, 0, 0, PM_REMOVE)) {
        DispatchMessageW(&m);
    }
}

static HWND make(int x, int y, int cx, int cy)
{
    return CreateWindowExW(WS_EX_TOPMOST | WS_EX_TOOLWINDOW, L"F2KMovePnt", L"movepnt", WS_POPUP | WS_BORDER, x, y,
                           cx, cy, NULL, NULL, GetModuleHandleA(NULL), NULL);
}

static void setup(void)
{
    static BOOL registered;
    WNDCLASSW wc;

    if (!registered) {
        ZeroMemory(&wc, sizeof wc);
        wc.lpfnWndProc = movepnt_proc;
        wc.hInstance = GetModuleHandleA(NULL);
        wc.hbrBackground = (HBRUSH)(COLOR_WINDOW + 1);
        wc.lpszClassName = L"F2KMovePnt";
        registered = RegisterClassW(&wc) != 0;
    }
    lower = make(0, 0, 160, 120);
    upper = make(80, 60, 120, 90);
    ShowWindow(lower, SW_SHOWNA);
    ShowWindow(upper, SW_SHOWNA);
    UpdateWindow(lower);
    UpdateWindow(upper);
    pump();
    log_count = 0;
    line("setup: the two windows shown, the upper above the lower: %s",
         yesno(lower != NULL && upper != NULL && GetWindow(upper, GW_HWNDNEXT) == lower));
}

static void teardown(void)
{
    DestroyWindow(upper);
    DestroyWindow(lower);
    lower = upper = NULL;
    pump();
    log_count = 0;
}

static const char *rtype(int t)
{
    switch (t) {
    case ERROR: return "ERROR";
    case NULLREGION: return "NULLREGION";
    case SIMPLEREGION: return "SIMPLEREGION";
    case COMPLEXREGION: return "COMPLEXREGION";
    }
    return "?";
}

/* The update region of a window: its type and box. */
static void update_of(HWND h)
{
    HRGN r = CreateRectRgn(0, 0, 0, 0);
    RECT box;
    int t;

    t = GetUpdateRgn(h, r, FALSE);
    GetRgnBox(r, &box);
    if (t == SIMPLEREGION || t == COMPLEXREGION) {
        line("  then: %s's update region %s, box %s", who(h), rtype(t), client_rect(h, &box));
    } else {
        line("  then: %s's update region %s", who(h), rtype(t));
    }
    DeleteObject(r);
}

/* What a step brought: the messages before its return, the update
 * regions, the messages a pump then brings. */
static void after(const char *what, BOOL r)
{
    line("%s: ret=%d err=%s", what, r, leif(r == 0));
    print_log("  before it returned");
    update_of(upper);
    update_of(lower);
    pump();
    print_log("  a pump then");
}

/* --- the sections ------------------------------------------------------ */

static void sec_move(void)
{
    BOOL r;

    setup();
    arm();
    r = MoveWindow(upper, 120, 60, 120, 90, TRUE);
    after("MoveWindow(the upper window, 40 to the right, TRUE)", r);
    teardown();
}

static void sec_size(void)
{
    BOOL r;

    setup();
    arm();
    r = MoveWindow(upper, 80, 60, 160, 90, TRUE);
    after("MoveWindow(the upper window, 40 wider, TRUE)", r);
    teardown();
}

static void sec_hide(void)
{
    BOOL r;

    setup();
    arm();
    r = ShowWindow(upper, SW_HIDE);
    after("ShowWindow(the upper window, SW_HIDE)", r);
    teardown();
}

static void sec_noredraw(void)
{
    BOOL r;

    setup();
    arm();
    r = MoveWindow(upper, 120, 60, 120, 90, FALSE);
    after("MoveWindow(the upper window, 40 to the right, FALSE)", r);
    teardown();
}

static const section_t sections[] = {
    { "move", sec_move, F2KT_ALWAYS },
    { "size", sec_size, F2KT_ALWAYS },
    { "hide", sec_hide, F2KT_ALWAYS },
    { "noredraw", sec_noredraw, F2KT_ALWAYS },
    { NULL, NULL, 0 }
};

int main(int argc, char **argv)
{
    return run_sections("movepnt", sections, argc, argv);
}
