/*
 * mousemnu - the menu loop driven by the mouse: mouse input injected
 * with SendInput into the program's own foreground window, whose menu
 * bar (menu 200 of mousemnu.rc, as the menus fixture's) the default
 * window procedure runs the menu loop for, and a popup tracked with
 * TrackPopupMenu; the menu messages the window's procedure receives,
 * in order, with the input that caused them.
 *
 * Menu 200 (mousemnu.rc), by position: 0 "&File", a popup holding
 * &New (201), &Open (202, grayed), a separator, &Recent (a popup
 * holding First, 205) and E&xit (203, checked); 1 "&View", a popup
 * holding &Standard (211, checked), S&cientific (212) and &Programmer
 * (213); 2 "&Help" (220), an item of the bar itself.
 *
 * Sections (run all with no argument, or one by name):
 *
 *   click    a click on File (its popup opens), a move onto New, a
 *            click on New (chosen)
 *   drag     a press on View, a move onto Scientific with the button
 *            held, the release there (chosen)
 *   switch   a click on File, a move onto View (the popups switch), a
 *            move onto Help (an item of the bar itself: View's popup
 *            closes), a click on Help (chosen)
 *   outside  a click on File, then a press and a release in the
 *            window's client area, away from the menus: the loop ends,
 *            and which of the two the window receives
 *   toggle   a click on File, then a click on File again
 *   hover    a click on File; a move onto the grayed Open and a click
 *            on it; a move onto the separator and a click on it; a
 *            move onto Recent, resting there 500 ms (past the menu
 *            show delay, 400 ms by default); a move onto First in
 *            Recent's popup; a move back onto New, resting 500 ms; a
 *            click on New
 *   track    TrackPopupMenu of View's popup (TPM_RETURNCMD, at the
 *            client area's (20, 20)): a move onto Scientific and a
 *            left click; then with TPM_RIGHTBUTTON, a move onto
 *            Programmer and a right click; the returns
 *
 * Each section creates a visible WS_OVERLAPPEDWINDOW window at
 * (60,70), 320x200, of a class it registers, with a fresh copy of
 * menu 200, made the foreground and focus window (SetForegroundWindow,
 * SetFocus), and prints whether it is the foreground window. It saves
 * the cursor's position, parks the cursor at the client area's lower
 * right (where no menu opens) and puts it back at its end. A 50 ms
 * timer on the window takes the section's steps one after another,
 * each once the time it waits has passed since the step before (50
 * ms, or 500 ms where it rests): the menu loop dispatches the window's
 * WM_TIMER, so the steps run inside the loop. Before each step the
 * window must still be the foreground window and the window under the
 * step's point one of the program's own (its window or a menu popup of
 * its thread): otherwise the step and those after it send nothing, and
 * say so. A step is one SendInput call (found with GetProcAddress, its
 * structures declared here): an absolute move to its point (the middle
 * of the pixel's interval of 0-65535), then its buttons' events. A
 * point is an item's centre: a bar item's from GetMenuItemRect of the
 * window, a popup item's from GetMenuItemRect(NULL, the popup) while
 * the popup is shown (a step whose popup is not shown sends nothing,
 * and says so); or the client area's lower right less 25 pixels.
 *
 * The procedure records the menu messages (WM_SYSCOMMAND,
 * WM_ENTERMENULOOP, WM_EXITMENULOOP, WM_INITMENU, WM_INITMENUPOPUP,
 * WM_UNINITMENUPOPUP, WM_MENUSELECT, WM_MENUCHAR, WM_COMMAND,
 * WM_CAPTURECHANGED, WM_CANCELMODE), the window's own button messages
 * (WM_LBUTTONDOWN, WM_LBUTTONUP, WM_RBUTTONDOWN, WM_RBUTTONUP,
 * WM_NCLBUTTONDOWN, WM_NCLBUTTONUP), and each step as it is taken,
 * never printing inside the procedure, and passes every message to
 * DefWindowProcW but WM_COMMAND, answered 0. Not recorded:
 * WM_ENTERIDLE (how many come depends on timing), the moves, the
 * WM_SETCURSOR and WM_NCHITTEST the mouse brings. A menu prints by its
 * place in menu 200 ("the bar", "File's popup", "View's popup",
 * "Recent's popup"), a window as "the window" or "another window", a
 * point only as whether it is the step's (WM_SYSCOMMAND's lParam on the
 * screen, a client message's in the client area). A guard timer ends a
 * loop still open 300 ms after the last step with EndMenu (found with
 * GetProcAddress), recorded as "EndMenu at the deadline". The program
 * pumps (PeekMessageW, TranslateMessage, DispatchMessageW,
 * MsgWaitForMultipleObjects between) until every step is taken, the
 * loop has ended (WM_EXITMENULOOP, or the guard's deadline, which may
 * not end it where EndMenu is not served) and 300 ms pass with nothing
 * queued, or 4 seconds pass; it prints whether the loop ended, then
 * the records.
 * Nobody touches the real machine's mouse or keyboard while it runs.
 *
 * Conventions as the other fixtures on f2kt.h: no handle value,
 * address or coordinate is printed; every call under observation is
 * armed with the last-error sentinel and its line prints ret= and err=.
 *
 * Build (real Windows 2000 machine, MSVC 6; tests\build.bat mousemnu):
 *   rc mousemnu.rc
 *   cl /nologo /I .. /DF2KT_SOURCE_CRC=0x%F2KT_CRC% mousemnu.c mousemnu.res user32.lib
 */

#include "../common/f2kt.h"

/* mousemnu.rc's ids. */
#define MENU_ID 200

/* The MSVC 6 headers may predate these. */
#ifndef INPUT_MOUSE
#define INPUT_MOUSE 0
#endif
#ifndef MOUSEEVENTF_MOVE
#define MOUSEEVENTF_MOVE 0x0001
#endif
#ifndef MOUSEEVENTF_LEFTDOWN
#define MOUSEEVENTF_LEFTDOWN 0x0002
#endif
#ifndef MOUSEEVENTF_LEFTUP
#define MOUSEEVENTF_LEFTUP 0x0004
#endif
#ifndef MOUSEEVENTF_RIGHTDOWN
#define MOUSEEVENTF_RIGHTDOWN 0x0008
#endif
#ifndef MOUSEEVENTF_RIGHTUP
#define MOUSEEVENTF_RIGHTUP 0x0010
#endif
#ifndef MOUSEEVENTF_ABSOLUTE
#define MOUSEEVENTF_ABSOLUTE 0x8000
#endif
#ifndef WM_UNINITMENUPOPUP
#define WM_UNINITMENUPOPUP 0x0125
#endif
#ifndef WM_ENTERMENULOOP
#define WM_ENTERMENULOOP 0x0211
#endif
#ifndef WM_EXITMENULOOP
#define WM_EXITMENULOOP 0x0212
#endif
#ifndef WM_CAPTURECHANGED
#define WM_CAPTURECHANGED 0x0215
#endif

/* SendInput's structures in their public layout (MOUSEINPUT is the
 * union's largest member, so the record is 28 bytes, as INPUT is). */
typedef struct {
    LONG dx;
    LONG dy;
    DWORD mouseData;
    DWORD dwFlags;
    DWORD time;
    DWORD dwExtraInfo;
} f2k_mouse_input;

typedef struct {
    DWORD type;
    union {
        f2k_mouse_input mi;
        BYTE pad[24];
    } u;
} f2k_input;

typedef UINT (WINAPI *send_input_fn)(UINT count, f2k_input *inputs, int size);
typedef BOOL (WINAPI *end_menu_fn)(void);

static send_input_fn send_input;
static end_menu_fn end_menu;

/* A step's point: a bar item, an item of a popup, the client area. */
#define AT_BAR 0
#define AT_FILE 1
#define AT_VIEW 2
#define AT_RECENT 3
#define AT_CLIENT 4

/* A step's buttons. */
#define NONE 0
#define LEFT_CLICK (MOUSEEVENTF_LEFTDOWN | MOUSEEVENTF_LEFTUP)
#define LEFT_DOWN MOUSEEVENTF_LEFTDOWN
#define LEFT_UP MOUSEEVENTF_LEFTUP
#define RIGHT_CLICK (MOUSEEVENTF_RIGHTDOWN | MOUSEEVENTF_RIGHTUP)

/* The waits before a step. */
#define STEP_MS 50
#define REST_MS 500

/* One step: what it is, its point, its buttons, its wait. */
typedef struct {
    const char *what;
    int at;
    UINT index;
    DWORD buttons;
    DWORD wait;
} step_t;

/* The timers: the steps' tick and the guard's deadline (restarted on
 * each step, so the guard ends a loop still open after the last one). */
#define TICK_TIMER 1
#define TICK_MS 50
#define GUARD_TIMER 2
#define GUARD_MS 300

/* What the procedure received, printed after the section. A step taken
 * is recorded as message 0 (wParam its number), the guard's EndMenu as
 * a WM_TIMER, a step that could not be taken as message 1. */
typedef struct {
    UINT msg;
    WPARAM wparam;
    LPARAM lparam;
} menu_record;

#define MAX_RECORDS 96
#define TAKEN 0
#define NOT_TAKEN 1

static menu_record records[MAX_RECORDS];
static int record_count;
static int records_lost;
static int exit_seen;
static int guard_fired;
static HWND key_window;

/* The section's steps and how far they went. */
static const step_t *steps;
static int step_count;
static int next_step;
static int steps_stopped;
static DWORD last_step_time;
static POINT step_point;
static const char *not_taken_why;

static int is_recorded(UINT msg)
{
    switch (msg) {
    case WM_SYSCOMMAND:
    case WM_ENTERMENULOOP:
    case WM_EXITMENULOOP:
    case WM_INITMENU:
    case WM_INITMENUPOPUP:
    case WM_UNINITMENUPOPUP:
    case WM_MENUSELECT:
    case WM_MENUCHAR:
    case WM_COMMAND:
    case WM_CAPTURECHANGED:
    case WM_CANCELMODE:
    case WM_LBUTTONDOWN:
    case WM_LBUTTONUP:
    case WM_RBUTTONDOWN:
    case WM_RBUTTONUP:
    case WM_NCLBUTTONDOWN:
    case WM_NCLBUTTONUP:
        return 1;
    }
    return 0;
}

static void record(UINT msg, WPARAM wparam, LPARAM lparam)
{
    menu_record *r;

    if (record_count == MAX_RECORDS) {
        records_lost++;
        return;
    }
    r = &records[record_count++];
    r->msg = msg;
    r->wparam = wparam;
    r->lparam = lparam;
}

/* The menu a step's point names, NULL for none. */
static HMENU step_menu(int at)
{
    HMENU bar;

    bar = GetMenu(key_window);
    switch (at) {
    case AT_BAR: return bar;
    case AT_FILE: return GetSubMenu(bar, 0);
    case AT_VIEW: return GetSubMenu(bar, 1);
    case AT_RECENT: return GetSubMenu(GetSubMenu(bar, 0), 3);
    }
    return NULL;
}

/* A step's point on the screen; FALSE when its item cannot be found. */
static int find_point(const step_t *s, POINT *p)
{
    RECT rc;
    HMENU m;

    if (s->at == AT_CLIENT) {
        GetClientRect(key_window, &rc);
        p->x = rc.right - 25;
        p->y = rc.bottom - 25;
        ClientToScreen(key_window, p);
        return 1;
    }
    m = step_menu(s->at);
    if (m == NULL || !GetMenuItemRect(s->at == AT_BAR ? key_window : NULL, m, s->index, &rc)) {
        return 0;
    }
    p->x = (rc.left + rc.right) / 2;
    p->y = (rc.top + rc.bottom) / 2;
    return 1;
}

/* Whether the window under a screen point is one of the thread's. */
static int ours(POINT p)
{
    HWND w;

    w = WindowFromPoint(p);
    return w != NULL && GetWindowThreadProcessId(w, NULL) == GetCurrentThreadId();
}

/* A screen coordinate as SendInput's absolute one: the middle of the
 * pixel's interval of 0-65535. */
static LONG normalise(LONG v, int size)
{
    return ((2 * v + 1) * 32768L) / size;
}

static void set_event(f2k_input *in, DWORD flags, POINT p)
{
    ZeroMemory(in, sizeof *in);
    in->type = INPUT_MOUSE;
    in->u.mi.dwFlags = flags;
    if (flags & MOUSEEVENTF_MOVE) {
        in->u.mi.dx = normalise(p.x, GetSystemMetrics(SM_CXSCREEN));
        in->u.mi.dy = normalise(p.y, GetSystemMetrics(SM_CYSCREEN));
    }
}

/* Stop the steps, recording why. */
static void stop_steps(const char *why)
{
    not_taken_why = why;
    steps_stopped = 1;
    record(NOT_TAKEN, (WPARAM)next_step, 0);
}

/* The next step, if its wait has passed: its point found and checked,
 * then one SendInput call (the move, then each button's event). */
static void take_step(void)
{
    const step_t *s;
    f2k_input in[5];
    POINT p;
    int n;
    DWORD b;
    DWORD now;

    if (steps_stopped || next_step >= step_count) {
        return;
    }
    s = &steps[next_step];
    now = GetTickCount();
    if (now - last_step_time < s->wait) {
        return;
    }
    if (send_input == NULL) {
        stop_steps("SendInput is not exported by user32");
        return;
    }
    if (GetForegroundWindow() != key_window) {
        stop_steps("the window is not the foreground window");
        return;
    }
    if (!find_point(s, &p)) {
        stop_steps("its item is not shown");
        return;
    }
    if (!ours(p)) {
        stop_steps("the window under its point is not the program's");
        return;
    }
    n = 0;
    set_event(&in[n++], MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE, p);
    for (b = MOUSEEVENTF_LEFTDOWN; b <= MOUSEEVENTF_RIGHTUP; b <<= 1) {
        if (s->buttons & b) {
            set_event(&in[n++], b, p);
        }
    }
    step_point = p;
    record(TAKEN, (WPARAM)next_step, 0);
    next_step++;
    last_step_time = now;
    send_input((UINT)n, in, (int)sizeof(f2k_input));
    KillTimer(key_window, GUARD_TIMER);
    SetTimer(key_window, GUARD_TIMER, GUARD_MS, NULL);
}

/* The procedure: the steps taken on the tick, the records, then every
 * message to DefWindowProcW but WM_COMMAND, answered 0. */
static LRESULT CALLBACK menu_proc(HWND hwnd, UINT msg, WPARAM wparam, LPARAM lparam)
{
    if (msg == WM_TIMER && wparam == TICK_TIMER) {
        take_step();
        return 0;
    }
    if (msg == WM_TIMER && wparam == GUARD_TIMER) {
        KillTimer(hwnd, GUARD_TIMER);
        record(WM_TIMER, wparam, 0);
        guard_fired = 1;
        if (end_menu != NULL) {
            end_menu();
        }
        return 0;
    }
    if (is_recorded(msg)) {
        record(msg, wparam, lparam);
    }
    if (msg == WM_EXITMENULOOP) {
        exit_seen = 1;
    }
    if (msg == WM_COMMAND) {
        return 0;
    }
    return DefWindowProcW(hwnd, msg, wparam, lparam);
}

static const char *menu_name(HMENU m)
{
    if (m == NULL) {
        return "NULL";
    }
    if (m == step_menu(AT_BAR)) {
        return "the bar";
    }
    if (m == step_menu(AT_FILE)) {
        return "File's popup";
    }
    if (m == step_menu(AT_VIEW)) {
        return "View's popup";
    }
    if (m == step_menu(AT_RECENT)) {
        return "Recent's popup";
    }
    return "another menu";
}

static const char *window_name(HWND h)
{
    if (h == NULL) {
        return "NULL";
    }
    if (h == key_window) {
        return "the window";
    }
    return "another window";
}

static const char *sc_name(WPARAM command)
{
    switch (command & 0xFFF0) {
    case SC_KEYMENU: return "SC_KEYMENU";
    case SC_MOUSEMENU: return "SC_MOUSEMENU";
    case SC_CLOSE: return "SC_CLOSE";
    case SC_MOVE: return "SC_MOVE";
    case SC_SIZE: return "SC_SIZE";
    }
    return "?";
}

static const char *ht_name(WPARAM code)
{
    switch (code) {
    case HTCLIENT: return "HTCLIENT";
    case HTCAPTION: return "HTCAPTION";
    case HTSYSMENU: return "HTSYSMENU";
    case HTMENU: return "HTMENU";
    case HTNOWHERE: return "HTNOWHERE";
    }
    return "another code";
}

/* Whether a screen lParam is the last step's point. */
static const char *at_step_screen(LPARAM lparam)
{
    return yesno((short)LOWORD(lparam) == step_point.x && (short)HIWORD(lparam) == step_point.y);
}

/* Whether a client lParam is the last step's point. */
static const char *at_step_client(LPARAM lparam)
{
    POINT p;

    p = step_point;
    ScreenToClient(key_window, &p);
    return yesno((short)LOWORD(lparam) == p.x && (short)HIWORD(lparam) == p.y);
}

static const char *button_name(UINT msg)
{
    switch (msg) {
    case WM_LBUTTONDOWN: return "WM_LBUTTONDOWN";
    case WM_LBUTTONUP: return "WM_LBUTTONUP";
    case WM_RBUTTONDOWN: return "WM_RBUTTONDOWN";
    case WM_RBUTTONUP: return "WM_RBUTTONUP";
    case WM_NCLBUTTONDOWN: return "WM_NCLBUTTONDOWN";
    case WM_NCLBUTTONUP: return "WM_NCLBUTTONUP";
    }
    return "?";
}

static void print_records(void)
{
    int i;
    menu_record *r;

    line("received: %d record(s)%s", record_count, records_lost ? ", more lost" : "");
    for (i = 0; i < record_count; i++) {
        r = &records[i];
        switch (r->msg) {
        case TAKEN:
            line("  -- %s", steps[r->wparam].what);
            break;
        case NOT_TAKEN:
            line("  -- %s: not taken, %s; nothing more sent", steps[r->wparam].what, not_taken_why);
            break;
        case WM_TIMER:
            line("  EndMenu at the deadline");
            break;
        case WM_SYSCOMMAND:
            line("  WM_SYSCOMMAND wParam=0x%04lX (%s) lParam at the step's point: %s",
                 (unsigned long)r->wparam, sc_name(r->wparam), at_step_screen(r->lparam));
            break;
        case WM_ENTERMENULOOP:
            line("  WM_ENTERMENULOOP wParam=%lu", (unsigned long)r->wparam);
            break;
        case WM_EXITMENULOOP:
            line("  WM_EXITMENULOOP wParam=%lu", (unsigned long)r->wparam);
            break;
        case WM_INITMENU:
            line("  WM_INITMENU %s", menu_name((HMENU)r->wparam));
            break;
        case WM_INITMENUPOPUP:
            line("  WM_INITMENUPOPUP %s position %u system menu %u", menu_name((HMENU)r->wparam),
                 (unsigned)LOWORD(r->lparam), (unsigned)HIWORD(r->lparam));
            break;
        case WM_UNINITMENUPOPUP:
            line("  WM_UNINITMENUPOPUP %s lParam=0x%08lX", menu_name((HMENU)r->wparam),
                 (unsigned long)r->lparam);
            break;
        case WM_MENUSELECT:
            line("  WM_MENUSELECT item %u flags 0x%04X %s", (unsigned)LOWORD(r->wparam),
                 (unsigned)HIWORD(r->wparam), menu_name((HMENU)r->lparam));
            break;
        case WM_MENUCHAR:
            line("  WM_MENUCHAR char 0x%04X flags 0x%04X %s", (unsigned)LOWORD(r->wparam),
                 (unsigned)HIWORD(r->wparam), menu_name((HMENU)r->lparam));
            break;
        case WM_COMMAND:
            line("  WM_COMMAND wParam=0x%08lX lParam %s", (unsigned long)r->wparam,
                 window_name((HWND)r->lparam));
            break;
        case WM_CAPTURECHANGED:
            line("  WM_CAPTURECHANGED lParam %s", window_name((HWND)r->lparam));
            break;
        case WM_CANCELMODE:
            line("  WM_CANCELMODE");
            break;
        case WM_NCLBUTTONDOWN:
        case WM_NCLBUTTONUP:
            line("  %s %s at the step's point: %s", button_name(r->msg), ht_name(r->wparam),
                 at_step_screen(r->lparam));
            break;
        default:
            line("  %s at the step's point: %s", button_name(r->msg), at_step_client(r->lparam));
            break;
        }
    }
}

static void pump_queued(void)
{
    MSG m;

    while (PeekMessageW(&m, NULL, 0, 0, PM_REMOVE)) {
        TranslateMessage(&m);
        DispatchMessageW(&m);
    }
}

/* Pump until every step is taken (or stopped), WM_EXITMENULOOP has
 * come (or the guard fired) and 300 ms pass with nothing queued — the
 * tick timer is stopped once the steps are done, or its WM_TIMERs
 * count as queued forever — or 4 seconds pass; whether the loop
 * ended. */
static int pump_steps(void)
{
    MSG m;
    DWORD start;
    DWORD last;
    DWORD now;
    int got;

    start = GetTickCount();
    last = start;
    for (;;) {
        got = 0;
        while (PeekMessageW(&m, NULL, 0, 0, PM_REMOVE)) {
            got = 1;
            TranslateMessage(&m);
            DispatchMessageW(&m);
        }
        now = GetTickCount();
        if (got) {
            last = now;
        }
        if (steps_stopped || next_step >= step_count) {
            /* No more steps: stop the tick, or its WM_TIMERs keep this
             * loop's "nothing queued" from ever passing. */
            KillTimer(key_window, TICK_TIMER);
        }
        if ((exit_seen || guard_fired) && (steps_stopped || next_step >= step_count)
            && now - last >= 300) {
            break;
        }
        if (now - start >= 4000) {
            break;
        }
        MsgWaitForMultipleObjects(0, NULL, FALSE, 50, QS_ALLINPUT);
    }
    pump_queued();
    return exit_seen;
}

/* The section's records and steps started afresh, the timers set. */
static void start_steps(const step_t *list, int count)
{
    pump_queued();
    steps = list;
    step_count = count;
    next_step = 0;
    steps_stopped = 0;
    not_taken_why = "";
    record_count = 0;
    records_lost = 0;
    exit_seen = 0;
    guard_fired = 0;
    last_step_time = GetTickCount();
    SetTimer(key_window, TICK_TIMER, TICK_MS, NULL);
    SetTimer(key_window, GUARD_TIMER, GUARD_MS, NULL);
}

static void stop_timers(void)
{
    KillTimer(key_window, TICK_TIMER);
    KillTimer(key_window, GUARD_TIMER);
}

/* Run steps through the menu bar's loop and print what came. */
static void run_steps(const step_t *list, int count)
{
    int ended;

    if (key_window == NULL) {
        return;
    }
    start_steps(list, count);
    ended = pump_steps();
    stop_timers();
    line("the menu loop ended: %s", yesno(ended));
    print_records();
}

/* The section's window: a visible WS_OVERLAPPEDWINDOW of a class it
 * registers, with a fresh copy of menu 200, made the foreground and
 * focus window; the cursor parked at the client area's lower right. */
static POINT saved_cursor;

static void open_window(const WCHAR *class_name, const char *class_text)
{
    WNDCLASSW wc;
    HINSTANCE inst;
    HMODULE user;
    HMENU m;
    ATOM atom;
    BOOL r;
    POINT park;
    RECT rc;

    GetCursorPos(&saved_cursor);
    inst = GetModuleHandleW(NULL);
    user = GetModuleHandleA("user32.dll");
    send_input = NULL;
    end_menu = NULL;
    if (user != NULL) {
        send_input = (send_input_fn)GetProcAddress(user, "SendInput");
        end_menu = (end_menu_fn)GetProcAddress(user, "EndMenu");
    }
    pump_queued();
    UnregisterClassW(class_name, inst);
    ZeroMemory(&wc, sizeof wc);
    wc.lpfnWndProc = menu_proc;
    wc.hInstance = inst;
    wc.hCursor = LoadCursor(NULL, IDC_ARROW);
    wc.hbrBackground = (HBRUSH)(COLOR_WINDOW + 1);
    wc.lpszClassName = class_name;
    atom = RegisterClassW(&wc);
    m = LoadMenuW(inst, MAKEINTRESOURCEW(MENU_ID));
    key_window = CreateWindowExW(0, class_name, L"mousemnu", WS_OVERLAPPEDWINDOW | WS_VISIBLE, 60,
                                 70, 320, 200, NULL, m, inst, NULL);
    line("setup: the class %s, menu 200 and a visible WS_OVERLAPPEDWINDOW window with it: %s",
         class_text, yesno(atom != 0 && m != NULL && key_window != NULL));
    line("SendInput and EndMenu exported: %s", yesno(send_input != NULL && end_menu != NULL));
    if (key_window == NULL) {
        if (m != NULL) {
            DestroyMenu(m);
        }
        return;
    }
    arm();
    r = SetForegroundWindow(key_window);
    line("SetForegroundWindow(h): ret=%d err=%s", r, leif(r == 0));
    SetFocus(key_window);
    GetClientRect(key_window, &rc);
    park.x = rc.right - 25;
    park.y = rc.bottom - 25;
    ClientToScreen(key_window, &park);
    SetCursorPos(park.x, park.y);
    pump_queued();
    line("the foreground window: %s; the focus: %s", yesno(GetForegroundWindow() == key_window),
         yesno(GetFocus() == key_window));
}

static void close_window(const WCHAR *class_name)
{
    if (key_window != NULL) {
        DestroyWindow(key_window);
        key_window = NULL;
    }
    pump_queued();
    UnregisterClassW(class_name, GetModuleHandleW(NULL));
    SetCursorPos(saved_cursor.x, saved_cursor.y);
}

#define COUNT(a) ((int)(sizeof(a) / sizeof((a)[0])))

/* --- the menu bar's sections ---------------------------------------- */

static void sec_click(void)
{
    static const step_t list[] = {
        { "a click on File", AT_BAR, 0, LEFT_CLICK, STEP_MS },
        { "a move onto New", AT_FILE, 0, NONE, STEP_MS },
        { "a click on New", AT_FILE, 0, LEFT_CLICK, STEP_MS }
    };

    open_window(L"F2KMousemnuClick", "F2KMousemnuClick");
    run_steps(list, COUNT(list));
    close_window(L"F2KMousemnuClick");
}

static void sec_drag(void)
{
    static const step_t list[] = {
        { "a press on View", AT_BAR, 1, LEFT_DOWN, STEP_MS },
        { "a move onto Scientific, the button held", AT_VIEW, 1, NONE, STEP_MS },
        { "the release on Scientific", AT_VIEW, 1, LEFT_UP, STEP_MS }
    };

    open_window(L"F2KMousemnuDrag", "F2KMousemnuDrag");
    run_steps(list, COUNT(list));
    close_window(L"F2KMousemnuDrag");
}

static void sec_switch(void)
{
    static const step_t list[] = {
        { "a click on File", AT_BAR, 0, LEFT_CLICK, STEP_MS },
        { "a move onto View", AT_BAR, 1, NONE, STEP_MS },
        { "a move onto Help", AT_BAR, 2, NONE, STEP_MS },
        { "a click on Help", AT_BAR, 2, LEFT_CLICK, STEP_MS }
    };

    open_window(L"F2KMousemnuSwitch", "F2KMousemnuSwitch");
    run_steps(list, COUNT(list));
    close_window(L"F2KMousemnuSwitch");
}

static void sec_outside(void)
{
    static const step_t list[] = {
        { "a click on File", AT_BAR, 0, LEFT_CLICK, STEP_MS },
        { "a click in the client area, away from the menus", AT_CLIENT, 0, LEFT_CLICK, STEP_MS }
    };

    open_window(L"F2KMousemnuOutside", "F2KMousemnuOutside");
    run_steps(list, COUNT(list));
    close_window(L"F2KMousemnuOutside");
}

static void sec_toggle(void)
{
    static const step_t list[] = {
        { "a click on File", AT_BAR, 0, LEFT_CLICK, STEP_MS },
        { "a click on File again", AT_BAR, 0, LEFT_CLICK, STEP_MS }
    };

    open_window(L"F2KMousemnuToggle", "F2KMousemnuToggle");
    run_steps(list, COUNT(list));
    close_window(L"F2KMousemnuToggle");
}

static void sec_hover(void)
{
    static const step_t list[] = {
        { "a click on File", AT_BAR, 0, LEFT_CLICK, STEP_MS },
        { "a move onto the grayed Open", AT_FILE, 1, NONE, STEP_MS },
        { "a click on Open", AT_FILE, 1, LEFT_CLICK, STEP_MS },
        { "a move onto the separator", AT_FILE, 2, NONE, STEP_MS },
        { "a click on the separator", AT_FILE, 2, LEFT_CLICK, STEP_MS },
        { "a move onto Recent", AT_FILE, 3, NONE, STEP_MS },
        { "500 ms later, a move onto First", AT_RECENT, 0, NONE, REST_MS },
        { "a move back onto New", AT_FILE, 0, NONE, STEP_MS },
        { "500 ms later, a click on New", AT_FILE, 0, LEFT_CLICK, REST_MS }
    };

    open_window(L"F2KMousemnuHover", "F2KMousemnuHover");
    run_steps(list, COUNT(list));
    close_window(L"F2KMousemnuHover");
}

/* --- track ------------------------------------------------------------ */

/* TrackPopupMenu of View's popup at the client area's (20, 20), its
 * steps taken inside it; the return and the records. */
static void track(const char *what, UINT flags, const step_t *list, int count)
{
    POINT at;
    int r;

    if (key_window == NULL) {
        return;
    }
    at.x = 20;
    at.y = 20;
    ClientToScreen(key_window, &at);
    start_steps(list, count);
    arm();
    r = (int)TrackPopupMenu(step_menu(AT_VIEW), flags, at.x, at.y, 0, key_window, NULL);
    line("TrackPopupMenu(View's popup, %s, the window): ret=%d err=%s", what, r, leif(r == 0));
    pump_steps();
    stop_timers();
    print_records();
}

static void sec_track(void)
{
    static const step_t left[] = {
        { "a move onto Scientific", AT_VIEW, 1, NONE, STEP_MS },
        { "a left click on Scientific", AT_VIEW, 1, LEFT_CLICK, STEP_MS }
    };
    static const step_t right[] = {
        { "a move onto Programmer", AT_VIEW, 2, NONE, STEP_MS },
        { "a right click on Programmer", AT_VIEW, 2, RIGHT_CLICK, STEP_MS }
    };

    open_window(L"F2KMousemnuTrack", "F2KMousemnuTrack");
    track("TPM_LEFTBUTTON | TPM_RETURNCMD", TPM_LEFTALIGN | TPM_TOPALIGN | TPM_LEFTBUTTON | TPM_RETURNCMD,
          left, COUNT(left));
    track("TPM_RIGHTBUTTON | TPM_RETURNCMD", TPM_LEFTALIGN | TPM_TOPALIGN | TPM_RIGHTBUTTON | TPM_RETURNCMD,
          right, COUNT(right));
    close_window(L"F2KMousemnuTrack");
}

static const section_t sections[] = {
    { "click", sec_click, F2KT_ALWAYS },
    { "drag", sec_drag, F2KT_ALWAYS },
    { "switch", sec_switch, F2KT_ALWAYS },
    { "outside", sec_outside, F2KT_ALWAYS },
    { "toggle", sec_toggle, F2KT_ALWAYS },
    { "hover", sec_hover, F2KT_ALWAYS },
    { "track", sec_track, F2KT_ALWAYS },
    { NULL, NULL, 0 }
};

int main(int argc, char **argv)
{
    /* A bad handle or window would fault: no dialog stops the capture. */
    SetErrorMode(SEM_NOGPFAULTERRORBOX | SEM_FAILCRITICALERRORS);
    return run_sections("mousemnu", sections, argc, argv);
}
