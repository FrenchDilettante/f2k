/*
 * ncmouse - the non-client area driven by the mouse: mouse and key
 * input injected with SendInput into the program's own foreground
 * window, whose default window procedure turns presses on its frame
 * into system commands and runs the move and size loop, the caption
 * buttons' tracking and the system menu; the messages the window's
 * procedure receives, in order, with the input that caused them.
 *
 * Sections (run all with no argument, or one by name):
 *
 *   params   SystemParametersInfo(SPI_GETDRAGFULLWINDOWS): whether a
 *            window moved or sized by the mouse shows its contents
 *   drag     a press on the caption, a move by (20, 10), a move by
 *            (40, 20), the release
 *   size     a press on the right sizing border, a move by 30 to the
 *            right, a move by 300 to the left (past the smallest
 *            width), the release
 *   close    a click on the close button (the window's WM_CLOSE is
 *            answered 0, the window kept)
 *   outside  a press on the close button, a move onto the caption and
 *            the release there, in one SendInput call
 *   minmax   a click on the maximize button, a click on it again (the
 *            restore button now), a click on the minimize button
 *   dblclk   a double-click on the caption (one SendInput call: press,
 *            release, press, release)
 *   escape   a press on the caption, a move by (30, 30), Esc, then the
 *            release
 *   sysmenu  a click on the system menu's box, a click in the client
 *            area; 600 ms later a double-click on the box
 *
 * Each section but params creates a visible WS_OVERLAPPEDWINDOW window
 * at (60,70), 320x200, of a class it registers, made the foreground
 * and focus window (SetForegroundWindow, SetFocus), and prints whether
 * it is the foreground window. It saves the cursor's position, parks
 * the cursor at the client area's lower right and puts it back at its
 * end. A 50 ms timer on the window takes the section's steps one after
 * another, each once 150 ms have passed since the step before (600 ms
 * where it says so): the move and size loop and the menu loop dispatch
 * the window's WM_TIMER, so the steps run inside them; a step whose
 * press starts a caption button's tracking holds its release in the
 * same SendInput call. Before each step the window must still be the
 * foreground window: otherwise the step and those after it send
 * nothing, and say so. A step is one SendInput call (found with
 * GetProcAddress, its structures declared here): an absolute move to
 * its point (the middle of the pixel's interval of 0-65535), then its
 * buttons' events, or the Esc key's press and release. A point is
 * found from the window's rectangle when the step is taken: the
 * caption (100 pixels in from the window's left, the caption's middle
 * row), the right sizing border's middle (2 pixels in from the right),
 * a caption button's middle (the close button 10 pixels left of the
 * frame's inner right side, the maximize and minimize buttons 18 and
 * 36 pixels further left), the system menu's box (8 pixels in from the
 * frame), or the client area's lower right less 25 pixels; a move of
 * a drag is an offset from the drag's press.
 *
 * The procedure records WM_NCLBUTTONDOWN, WM_NCLBUTTONUP,
 * WM_NCLBUTTONDBLCLK, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_SYSCOMMAND,
 * WM_GETMINMAXINFO (only between a WM_SYSCOMMAND of SC_MOVE or
 * SC_SIZE and WM_ENTERSIZEMOVE: the loop's own), WM_ENTERSIZEMOVE, WM_EXITSIZEMOVE, WM_MOVING and
 * WM_SIZING (with their rectangles), WM_WINDOWPOSCHANGED between
 * WM_ENTERSIZEMOVE and WM_EXITSIZEMOVE (with its place and size),
 * WM_SIZE (its type), WM_CAPTURECHANGED, WM_CANCELMODE, WM_CLOSE,
 * WM_ENTERMENULOOP, WM_EXITMENULOOP, WM_INITMENU, WM_INITMENUPOPUP,
 * WM_UNINITMENUPOPUP, WM_MENUSELECT and WM_CONTEXTMENU, and each step as it is taken,
 * never printing inside the procedure, and passes every message to
 * DefWindowProcW but WM_CLOSE, answered 0. A rectangle prints as its
 * offset from the window's rectangle at the section's start and its
 * size; a point only as whether it is the step's (a non-client
 * message's and WM_SYSCOMMAND's lParam on the screen); a menu as "the
 * system menu" or "another menu". A guard timer sends the window
 * WM_CANCELMODE and calls EndMenu 6 seconds in, recorded as "the
 * deadline". The program pumps (PeekMessageW, TranslateMessage,
 * DispatchMessageW, MsgWaitForMultipleObjects between) until every
 * step is taken and 400 ms pass with nothing queued, or 7 seconds
 * pass; it prints the records, then whether the window is minimized
 * or maximized, and when it is neither its rectangle as an offset and
 * a size. Each window takes its own copy of the system menu
 * (GetSystemMenu) before its steps, so the loop's menu is that copy. Nobody
 * touches the real machine's mouse or keyboard while it runs.
 *
 * Conventions as the other fixtures on f2kt.h: no handle value,
 * address or coordinate is printed; every call under observation is
 * armed with the last-error sentinel and its line prints ret= and err=.
 *
 * Build (real Windows 2000 machine, MSVC 6; tests\build.bat ncmouse):
 *   cl /nologo /I .. /DF2KT_SOURCE_CRC=0x%F2KT_CRC% ncmouse.c user32.lib
 */

#include "../common/f2kt.h"

/* The MSVC 6 headers may predate these. */
#ifndef INPUT_MOUSE
#define INPUT_MOUSE 0
#endif
#ifndef INPUT_KEYBOARD
#define INPUT_KEYBOARD 1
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
#ifndef MOUSEEVENTF_ABSOLUTE
#define MOUSEEVENTF_ABSOLUTE 0x8000
#endif
#ifndef KEYEVENTF_KEYUP
#define KEYEVENTF_KEYUP 0x0002
#endif
#ifndef SPI_GETDRAGFULLWINDOWS
#define SPI_GETDRAGFULLWINDOWS 0x0026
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
#ifndef WM_SIZING
#define WM_SIZING 0x0214
#endif
#ifndef WM_CAPTURECHANGED
#define WM_CAPTURECHANGED 0x0215
#endif
#ifndef WM_MOVING
#define WM_MOVING 0x0216
#endif
#ifndef WM_ENTERSIZEMOVE
#define WM_ENTERSIZEMOVE 0x0231
#endif
#ifndef WM_EXITSIZEMOVE
#define WM_EXITSIZEMOVE 0x0232
#endif
#ifndef WM_CONTEXTMENU
#define WM_CONTEXTMENU 0x007B
#endif
#ifndef SC_MOUSEMENU
#define SC_MOUSEMENU 0xF090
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
    WORD wVk;
    WORD wScan;
    DWORD dwFlags;
    DWORD time;
    DWORD dwExtraInfo;
} f2k_key_input;

typedef struct {
    DWORD type;
    union {
        f2k_mouse_input mi;
        f2k_key_input ki;
        BYTE pad[24];
    } u;
} f2k_input;

typedef UINT (WINAPI *send_input_fn)(UINT count, f2k_input *inputs, int size);
typedef BOOL (WINAPI *end_menu_fn)(void);

static send_input_fn send_input;
static end_menu_fn end_menu;

/* A step's point, found from the window's rectangle as it is taken. */
#define AT_CAPTION 0
#define AT_PRESS 1
#define AT_RIGHT 2
#define AT_CLOSE 3
#define AT_MAX 4
#define AT_MIN 5
#define AT_ICON 6
#define AT_CLIENT 7
#define AT_NONE 8

/* A step's input. */
#define NONE 0
#define DOWN 1
#define UP 2
#define CLICK 3
#define DOUBLE 4
#define ESCAPE 5
#define DOWN_THEN_UP 6

/* The waits before a step. */
#define STEP_MS 150
#define REST_MS 600

/* One step: what it is, its point (with its offset from the drag's
 * press for AT_PRESS), its input, the point of a release that follows
 * a move (DOWN_THEN_UP), its wait. */
typedef struct {
    const char *what;
    int at;
    int dx;
    int dy;
    int input;
    int then;
    DWORD wait;
} step_t;

/* The timers: the steps' tick and the guard's deadline. */
#define TICK_TIMER 1
#define TICK_MS 50
#define GUARD_TIMER 2
#define GUARD_MS 6000

/* What the procedure received, printed after the section. A step taken
 * is recorded as message 0 (wParam its number), the guard as a
 * WM_TIMER, a step that could not be taken as message 1. */
typedef struct {
    UINT msg;
    WPARAM wparam;
    LPARAM lparam;
    RECT rect;
    int at_step;
} nc_record;

#define MAX_RECORDS 96
#define TAKEN 0
#define NOT_TAKEN 1

static nc_record records[MAX_RECORDS];
static int record_count;
static int records_lost;
static int in_size_move;
static int in_command;
static HWND key_window;
static HMENU sys_menu;
static RECT start_rect;

/* The section's steps and how far they went. */
static const step_t *steps;
static int step_count;
static int next_step;
static int steps_stopped;
static DWORD last_step_time;
static POINT step_point;
static POINT press_point;
static const char *not_taken_why;

static int is_recorded(UINT msg)
{
    switch (msg) {
    case WM_NCLBUTTONDOWN:
    case WM_NCLBUTTONUP:
    case WM_NCLBUTTONDBLCLK:
    case WM_LBUTTONDOWN:
    case WM_LBUTTONUP:
    case WM_SYSCOMMAND:
    case WM_GETMINMAXINFO:
    case WM_ENTERSIZEMOVE:
    case WM_EXITSIZEMOVE:
    case WM_MOVING:
    case WM_SIZING:
    case WM_SIZE:
    case WM_CAPTURECHANGED:
    case WM_CANCELMODE:
    case WM_CLOSE:
    case WM_ENTERMENULOOP:
    case WM_EXITMENULOOP:
    case WM_INITMENU:
    case WM_INITMENUPOPUP:
    case WM_UNINITMENUPOPUP:
    case WM_MENUSELECT:
    case WM_CONTEXTMENU:
        return 1;
    }
    return 0;
}

static nc_record *record(UINT msg, WPARAM wparam, LPARAM lparam)
{
    nc_record *r;

    if (record_count == MAX_RECORDS) {
        records_lost++;
        return NULL;
    }
    r = &records[record_count++];
    r->msg = msg;
    r->wparam = wparam;
    r->lparam = lparam;
    r->at_step = (short)LOWORD(lparam) == step_point.x && (short)HIWORD(lparam) == step_point.y;
    SetRectEmpty(&r->rect);
    return r;
}

/* The caption's middle row and the frame's width, of the window as it
 * is now. */
static int caption_y(const RECT *wr)
{
    return wr->top + GetSystemMetrics(SM_CYFRAME) + GetSystemMetrics(SM_CYCAPTION) / 2;
}

/* A step's point on the screen. */
static void find_point(int at, int dx, int dy, POINT *p)
{
    RECT wr;
    RECT rc;
    int fx;

    GetWindowRect(key_window, &wr);
    fx = GetSystemMetrics(SM_CXFRAME);
    p->y = caption_y(&wr);
    switch (at) {
    case AT_CAPTION:
        p->x = wr.left + 100;
        break;
    case AT_PRESS:
        p->x = press_point.x + dx;
        p->y = press_point.y + dy;
        break;
    case AT_RIGHT:
        p->x = wr.right - 2;
        p->y = (wr.top + wr.bottom) / 2;
        break;
    case AT_CLOSE:
        p->x = wr.right - fx - 10;
        break;
    case AT_MAX:
        p->x = wr.right - fx - 28;
        break;
    case AT_MIN:
        p->x = wr.right - fx - 46;
        break;
    case AT_ICON:
        p->x = wr.left + fx + 8;
        break;
    default:
        GetClientRect(key_window, &rc);
        p->x = rc.right - 25;
        p->y = rc.bottom - 25;
        ClientToScreen(key_window, p);
        break;
    }
}

/* A screen coordinate as SendInput's absolute one: the middle of the
 * pixel's interval of 0-65535. */
static LONG normalise(LONG v, int size)
{
    return ((2 * v + 1) * 32768L) / size;
}

static void set_mouse(f2k_input *in, DWORD flags, POINT p)
{
    ZeroMemory(in, sizeof *in);
    in->type = INPUT_MOUSE;
    in->u.mi.dwFlags = flags;
    if (flags & MOUSEEVENTF_MOVE) {
        in->u.mi.dx = normalise(p.x, GetSystemMetrics(SM_CXSCREEN));
        in->u.mi.dy = normalise(p.y, GetSystemMetrics(SM_CYSCREEN));
    }
}

static void set_key(f2k_input *in, WORD vk, DWORD flags)
{
    ZeroMemory(in, sizeof *in);
    in->type = INPUT_KEYBOARD;
    in->u.ki.wVk = vk;
    in->u.ki.dwFlags = flags;
}

/* Stop the steps, recording why. */
static void stop_steps(const char *why)
{
    KillTimer(key_window, TICK_TIMER);
    not_taken_why = why;
    steps_stopped = 1;
    record(NOT_TAKEN, (WPARAM)next_step, 0);
}

/* The next step, if its wait has passed: its point found, then one
 * SendInput call. */
static void take_step(void)
{
    const step_t *s;
    f2k_input in[6];
    POINT p;
    POINT q;
    int n;
    DWORD now;

    if (steps_stopped || next_step >= step_count) {
        KillTimer(key_window, TICK_TIMER);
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
    n = 0;
    if (s->input == ESCAPE) {
        set_key(&in[n++], VK_ESCAPE, 0);
        set_key(&in[n++], VK_ESCAPE, KEYEVENTF_KEYUP);
    } else {
        find_point(s->at, s->dx, s->dy, &p);
        if (s->at != AT_PRESS && (s->input == DOWN || s->input == DOWN_THEN_UP)) {
            press_point = p;
        }
        set_mouse(&in[n++], MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE, p);
        step_point = p;
        switch (s->input) {
        case DOWN:
            set_mouse(&in[n++], MOUSEEVENTF_LEFTDOWN, p);
            break;
        case UP:
            set_mouse(&in[n++], MOUSEEVENTF_LEFTUP, p);
            break;
        case CLICK:
            set_mouse(&in[n++], MOUSEEVENTF_LEFTDOWN, p);
            set_mouse(&in[n++], MOUSEEVENTF_LEFTUP, p);
            break;
        case DOUBLE:
            set_mouse(&in[n++], MOUSEEVENTF_LEFTDOWN, p);
            set_mouse(&in[n++], MOUSEEVENTF_LEFTUP, p);
            set_mouse(&in[n++], MOUSEEVENTF_LEFTDOWN, p);
            set_mouse(&in[n++], MOUSEEVENTF_LEFTUP, p);
            break;
        case DOWN_THEN_UP:
            set_mouse(&in[n++], MOUSEEVENTF_LEFTDOWN, p);
            find_point(s->then, 0, 0, &q);
            set_mouse(&in[n++], MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE, q);
            set_mouse(&in[n++], MOUSEEVENTF_LEFTUP, q);
            break;
        }
    }
    record(TAKEN, (WPARAM)next_step, 0);
    next_step++;
    last_step_time = now;
    send_input((UINT)n, in, (int)sizeof(f2k_input));
}

/* The procedure: the steps taken on the tick, the records, then every
 * message to DefWindowProcW but WM_CLOSE, answered 0. */
static LRESULT CALLBACK nc_proc(HWND hwnd, UINT msg, WPARAM wparam, LPARAM lparam)
{
    nc_record *r;
    WINDOWPOS *pos;

    if (msg == WM_TIMER && wparam == TICK_TIMER) {
        take_step();
        return 0;
    }
    if (msg == WM_TIMER && wparam == GUARD_TIMER) {
        KillTimer(hwnd, GUARD_TIMER);
        record(WM_TIMER, wparam, 0);
        SendMessageW(hwnd, WM_CANCELMODE, 0, 0);
        if (end_menu != NULL) {
            end_menu();
        }
        return 0;
    }
    if (msg == WM_SYSCOMMAND && ((wparam & 0xFFF0) == SC_MOVE || (wparam & 0xFFF0) == SC_SIZE)) {
        in_command = 1;
    }
    if (msg == WM_ENTERSIZEMOVE) {
        in_size_move = 1;
        in_command = 0;
    }
    if (msg == WM_EXITSIZEMOVE) {
        in_size_move = 0;
    }
    if (msg == WM_WINDOWPOSCHANGED && in_size_move && lparam != 0) {
        pos = (WINDOWPOS *)lparam;
        r = record(msg, 0, 0);
        if (r != NULL) {
            SetRect(&r->rect, pos->x, pos->y, pos->x + pos->cx, pos->y + pos->cy);
        }
    } else if (msg == WM_GETMINMAXINFO && !in_command) {
        /* Only the move and size loop's own, before WM_ENTERSIZEMOVE. */
    } else if (is_recorded(msg)) {
        r = record(msg, wparam, lparam);
        if (r != NULL && (msg == WM_MOVING || msg == WM_SIZING) && lparam != 0) {
            CopyRect(&r->rect, (RECT *)lparam);
        }
    }
    if (msg == WM_CLOSE) {
        return 0;
    }
    return DefWindowProcW(hwnd, msg, wparam, lparam);
}

static const char *sc_name(WPARAM command)
{
    switch (command & 0xFFF0) {
    case SC_SIZE: return "SC_SIZE";
    case SC_MOVE: return "SC_MOVE";
    case SC_MINIMIZE: return "SC_MINIMIZE";
    case SC_MAXIMIZE: return "SC_MAXIMIZE";
    case SC_CLOSE: return "SC_CLOSE";
    case SC_MOUSEMENU: return "SC_MOUSEMENU";
    case SC_KEYMENU: return "SC_KEYMENU";
    case SC_RESTORE: return "SC_RESTORE";
    }
    return "?";
}

static const char *ht_name(WPARAM code)
{
    switch (code) {
    case HTCLIENT: return "HTCLIENT";
    case HTCAPTION: return "HTCAPTION";
    case HTSYSMENU: return "HTSYSMENU";
    case HTMINBUTTON: return "HTMINBUTTON";
    case HTMAXBUTTON: return "HTMAXBUTTON";
    case HTRIGHT: return "HTRIGHT";
    case HTCLOSE: return "HTCLOSE";
    case HTNOWHERE: return "HTNOWHERE";
    }
    return "another code";
}

static const char *size_name(WPARAM type)
{
    switch (type) {
    case SIZE_RESTORED: return "SIZE_RESTORED";
    case SIZE_MINIMIZED: return "SIZE_MINIMIZED";
    case SIZE_MAXIMIZED: return "SIZE_MAXIMIZED";
    }
    return "?";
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

static const char *menu_name(HMENU m)
{
    if (m == NULL) {
        return "NULL";
    }
    if (m == sys_menu) {
        return "the system menu";
    }
    return "another menu";
}

/* A rectangle as its offset from the section's start and its size. */
static const char *rect_text(const RECT *r)
{
    static char text[64];

    sprintf(text, "offset (%+ld,%+ld) size %ldx%ld", (long)(r->left - start_rect.left),
            (long)(r->top - start_rect.top), (long)(r->right - r->left),
            (long)(r->bottom - r->top));
    return text;
}

static void print_records(void)
{
    int i;
    nc_record *r;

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
            line("  the deadline: WM_CANCELMODE and EndMenu");
            break;
        case WM_NCLBUTTONDOWN:
            line("  WM_NCLBUTTONDOWN %s at the step's point: %s", ht_name(r->wparam), yesno(r->at_step));
            break;
        case WM_NCLBUTTONUP:
            line("  WM_NCLBUTTONUP %s at the step's point: %s", ht_name(r->wparam), yesno(r->at_step));
            break;
        case WM_NCLBUTTONDBLCLK:
            line("  WM_NCLBUTTONDBLCLK %s at the step's point: %s", ht_name(r->wparam),
                 yesno(r->at_step));
            break;
        case WM_LBUTTONDOWN:
            line("  WM_LBUTTONDOWN");
            break;
        case WM_LBUTTONUP:
            line("  WM_LBUTTONUP");
            break;
        case WM_SYSCOMMAND:
            line("  WM_SYSCOMMAND wParam=0x%04lX (%s) lParam at the step's point: %s",
                 (unsigned long)r->wparam, sc_name(r->wparam), yesno(r->at_step));
            break;
        case WM_GETMINMAXINFO:
            line("  WM_GETMINMAXINFO");
            break;
        case WM_ENTERSIZEMOVE:
            line("  WM_ENTERSIZEMOVE");
            break;
        case WM_EXITSIZEMOVE:
            line("  WM_EXITSIZEMOVE");
            break;
        case WM_MOVING:
            line("  WM_MOVING wParam=%lu %s", (unsigned long)r->wparam, rect_text(&r->rect));
            break;
        case WM_SIZING:
            line("  WM_SIZING wParam=%lu %s", (unsigned long)r->wparam, rect_text(&r->rect));
            break;
        case WM_WINDOWPOSCHANGED:
            line("  WM_WINDOWPOSCHANGED %s", rect_text(&r->rect));
            break;
        case WM_SIZE:
            line("  WM_SIZE %s", size_name(r->wparam));
            break;
        case WM_CAPTURECHANGED:
            line("  WM_CAPTURECHANGED lParam %s", window_name((HWND)r->lparam));
            break;
        case WM_CANCELMODE:
            line("  WM_CANCELMODE");
            break;
        case WM_CLOSE:
            line("  WM_CLOSE");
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
            line("  WM_UNINITMENUPOPUP %s", menu_name((HMENU)r->wparam));
            break;
        case WM_MENUSELECT:
            line("  WM_MENUSELECT item 0x%04X flags 0x%04X %s", (unsigned)LOWORD(r->wparam),
                 (unsigned)HIWORD(r->wparam), menu_name((HMENU)r->lparam));
            break;
        case WM_CONTEXTMENU:
            line("  WM_CONTEXTMENU wParam %s lParam at the step's point: %s",
                 window_name((HWND)r->wparam), yesno(r->at_step));
            break;
        default:
            line("  message 0x%04X", r->msg);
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

/* Pump until every step is taken (or stopped) and 400 ms pass with
 * nothing queued, or 7 seconds pass. */
static void pump_steps(void)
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
        if ((steps_stopped || next_step >= step_count) && now - last >= 400
            && now - last_step_time >= 400) {
            break;
        }
        if (now - start >= 7000) {
            break;
        }
        MsgWaitForMultipleObjects(0, NULL, FALSE, 50, QS_ALLINPUT);
    }
    pump_queued();
}

#define COUNT(a) ((int)(sizeof(a) / sizeof((a)[0])))

/* Run steps and print what came, then where the window is. */
static void run_steps(const step_t *list, int count)
{
    RECT wr;

    if (key_window == NULL) {
        return;
    }
    pump_queued();
    steps = list;
    step_count = count;
    next_step = 0;
    steps_stopped = 0;
    not_taken_why = "";
    record_count = 0;
    records_lost = 0;
    in_size_move = 0;
    in_command = 0;
    last_step_time = GetTickCount();
    SetTimer(key_window, TICK_TIMER, TICK_MS, NULL);
    SetTimer(key_window, GUARD_TIMER, GUARD_MS, NULL);
    pump_steps();
    KillTimer(key_window, TICK_TIMER);
    KillTimer(key_window, GUARD_TIMER);
    print_records();
    if (IsIconic(key_window) || IsZoomed(key_window)) {
        line("the window after: minimized %s, maximized %s", yesno(IsIconic(key_window)),
             yesno(IsZoomed(key_window)));
        return;
    }
    GetWindowRect(key_window, &wr);
    line("the window after: %s; minimized no, maximized no", rect_text(&wr));
}

/* The section's window: a visible WS_OVERLAPPEDWINDOW of a class it
 * registers, made the foreground and focus window; the cursor parked
 * at the client area's lower right. */
static POINT saved_cursor;

static void open_window(const WCHAR *class_name, const char *class_text)
{
    WNDCLASSW wc;
    HINSTANCE inst;
    HMODULE user;
    ATOM atom;
    BOOL r;
    POINT park;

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
    wc.lpfnWndProc = nc_proc;
    wc.hInstance = inst;
    wc.hCursor = LoadCursor(NULL, IDC_ARROW);
    wc.hbrBackground = (HBRUSH)(COLOR_WINDOW + 1);
    wc.lpszClassName = class_name;
    atom = RegisterClassW(&wc);
    key_window = CreateWindowExW(0, class_name, L"ncmouse", WS_OVERLAPPEDWINDOW | WS_VISIBLE, 60,
                                 70, 320, 200, NULL, NULL, inst, NULL);
    line("setup: the class %s and a visible WS_OVERLAPPEDWINDOW window: %s", class_text,
         yesno(atom != 0 && key_window != NULL));
    line("SendInput and EndMenu exported: %s", yesno(send_input != NULL && end_menu != NULL));
    if (key_window == NULL) {
        return;
    }
    arm();
    r = SetForegroundWindow(key_window);
    line("SetForegroundWindow(h): ret=%d err=%s", r, leif(r == 0));
    SetFocus(key_window);
    sys_menu = GetSystemMenu(key_window, FALSE);
    park.x = 0;
    park.y = 0;
    find_point(AT_CLIENT, 0, 0, &park);
    SetCursorPos(park.x, park.y);
    pump_queued();
    GetWindowRect(key_window, &start_rect);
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

/* One section: its window, its steps, its records. */
static void run_section(const WCHAR *class_name, const char *class_text, const step_t *list,
                        int count)
{
    open_window(class_name, class_text);
    run_steps(list, count);
    close_window(class_name);
}

/* --- the sections ------------------------------------------------------ */

static void sec_params(void)
{
    BOOL full;
    BOOL r;

    full = 7;
    arm();
    r = SystemParametersInfoW(SPI_GETDRAGFULLWINDOWS, 0, &full, 0);
    line("SystemParametersInfoW(SPI_GETDRAGFULLWINDOWS): ret=%d err=%s value=%d", r, leif(r == 0), full);
}

static void sec_drag(void)
{
    static const step_t list[] = {
        { "a press on the caption", AT_CAPTION, 0, 0, DOWN, AT_NONE, STEP_MS },
        { "a move by (20, 10)", AT_PRESS, 20, 10, NONE, AT_NONE, STEP_MS },
        { "a move by (40, 20)", AT_PRESS, 40, 20, NONE, AT_NONE, STEP_MS },
        { "the release", AT_PRESS, 40, 20, UP, AT_NONE, STEP_MS }
    };

    run_section(L"F2KNcmouseDrag", "F2KNcmouseDrag", list, COUNT(list));
}

static void sec_size(void)
{
    static const step_t list[] = {
        { "a press on the right sizing border", AT_RIGHT, 0, 0, DOWN, AT_NONE, STEP_MS },
        { "a move by 30 to the right", AT_PRESS, 30, 0, NONE, AT_NONE, STEP_MS },
        { "a move by 300 to the left", AT_PRESS, -300, 0, NONE, AT_NONE, STEP_MS },
        { "the release", AT_PRESS, -300, 0, UP, AT_NONE, STEP_MS }
    };

    run_section(L"F2KNcmouseSize", "F2KNcmouseSize", list, COUNT(list));
}

static void sec_close(void)
{
    static const step_t list[] = {
        { "a click on the close button", AT_CLOSE, 0, 0, CLICK, AT_NONE, STEP_MS }
    };

    run_section(L"F2KNcmouseClose", "F2KNcmouseClose", list, COUNT(list));
}

static void sec_outside(void)
{
    static const step_t list[] = {
        { "a press on the close button, a move onto the caption, the release there", AT_CLOSE,
          0, 0, DOWN_THEN_UP, AT_CAPTION, STEP_MS }
    };

    run_section(L"F2KNcmouseOutside", "F2KNcmouseOutside", list, COUNT(list));
}

static void sec_minmax(void)
{
    static const step_t list[] = {
        { "a click on the maximize button", AT_MAX, 0, 0, CLICK, AT_NONE, STEP_MS },
        { "a click on the restore button", AT_MAX, 0, 0, CLICK, AT_NONE, REST_MS },
        { "a click on the minimize button", AT_MIN, 0, 0, CLICK, AT_NONE, REST_MS }
    };

    run_section(L"F2KNcmouseMinmax", "F2KNcmouseMinmax", list, COUNT(list));
}

static void sec_dblclk(void)
{
    static const step_t list[] = {
        { "a double-click on the caption", AT_CAPTION, 0, 0, DOUBLE, AT_NONE, STEP_MS }
    };

    run_section(L"F2KNcmouseDblclk", "F2KNcmouseDblclk", list, COUNT(list));
}

static void sec_escape(void)
{
    static const step_t list[] = {
        { "a press on the caption", AT_CAPTION, 0, 0, DOWN, AT_NONE, STEP_MS },
        { "a move by (30, 30)", AT_PRESS, 30, 30, NONE, AT_NONE, STEP_MS },
        { "Esc", AT_NONE, 0, 0, ESCAPE, AT_NONE, STEP_MS },
        { "the release", AT_PRESS, 30, 30, UP, AT_NONE, STEP_MS }
    };

    run_section(L"F2KNcmouseEscape", "F2KNcmouseEscape", list, COUNT(list));
}

static void sec_sysmenu(void)
{
    static const step_t list[] = {
        { "a click on the system menu's box", AT_ICON, 0, 0, CLICK, AT_NONE, STEP_MS },
        { "a click in the client area", AT_CLIENT, 0, 0, CLICK, AT_NONE, STEP_MS },
        { "600 ms later, a double-click on the system menu's box", AT_ICON, 0, 0, DOUBLE,
          AT_NONE, REST_MS }
    };

    run_section(L"F2KNcmouseSysmenu", "F2KNcmouseSysmenu", list, COUNT(list));
}

static const section_t sections[] = {
    { "params", sec_params, F2KT_ALWAYS },
    { "drag", sec_drag, F2KT_ALWAYS },
    { "size", sec_size, F2KT_ALWAYS },
    { "close", sec_close, F2KT_ALWAYS },
    { "outside", sec_outside, F2KT_ALWAYS },
    { "minmax", sec_minmax, F2KT_ALWAYS },
    { "dblclk", sec_dblclk, F2KT_ALWAYS },
    { "escape", sec_escape, F2KT_ALWAYS },
    { "sysmenu", sec_sysmenu, F2KT_ALWAYS },
    { NULL, NULL, 0 }
};

int main(int argc, char **argv)
{
    /* A bad handle or window would fault: no dialog stops the capture. */
    SetErrorMode(SEM_NOGPFAULTERRORBOX | SEM_FAILCRITICALERRORS);
    return run_sections("ncmouse", sections, argc, argv);
}
