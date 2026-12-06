/*
 * edmouse - user32's built-in Edit control driven by the mouse:
 * SendInput's presses, drags, Shift-clicks, double-clicks and wheel
 * turns on single-line and ES_MULTILINE edits, with EM_GETSEL and the
 * first visible line after each; EM_CHARFROMPOS, the hit test the mouse
 * uses, at the same points.
 *
 * The edits are children of a visible top-most popup window of the
 * section's own class (WS_POPUP | WS_BORDER, 420x300, centred on the
 * screen), all in ANSI_FIXED_FONT (WM_SETFONT): "single", id 101,
 * ES_LEFT | ES_AUTOHSCROLL, one line high and 40 average characters
 * wide (12 for autoscroll's), at (10, 10); "multi", id 102,
 * ES_MULTILINE | ES_AUTOHSCROLL | ES_AUTOVSCROLL, its client area four
 * and a half lines high (four whole lines show) and 30 average
 * characters wide, at (10, 60). Both have WS_BORDER. The parent records
 * the WM_COMMAND notifications (not EN_HSCROLL and EN_VSCROLL) and the
 * mouse messages it receives itself; each edit is subclassed by a
 * procedure that records the mouse messages it receives before handing
 * them on (CallWindowProcW), so the program knows when its input has
 * arrived. The records print after each input, never from inside a
 * procedure.
 *
 * Nothing printed depends on a glyph's width: every point is computed
 * from the edit's own EM_POSFROMCHAR (a point a quarter or three
 * quarters into a character, half a line down), the edit's client
 * rectangle and the font's tmHeight, and prints by what it was meant to
 * be ("a quarter into 7"); only character indices, line numbers and
 * relations print. The caret's end of a selection prints as the end its
 * GetCaretPos is nearer to.
 *
 * Input goes as in the mousein fixture: SendInput (found with
 * GetProcAddress; its structures declared here) with absolute moves
 * normalised to 0-65535, only while the parent is the foreground window
 * and WindowFromPoint at the point is the window meant; every button
 * pressed is released by the end of its section. A press that would
 * fall within the double-click time and rectangle of the one before
 * (unless meant as a double-click) waits the double-click time out
 * first. After each SendInput the program pumps its queue until the
 * input's last message reaches its window, or 2 seconds pass; a held
 * drag past the edit's edge pumps until the selection reaches what it
 * should, or 5 seconds pass. Each section saves the cursor's place and
 * puts it back at its end. Nobody touches the real machine's mouse
 * while it runs.
 *
 * Conventions as the other fixtures on f2kt.h: no handle value or
 * address is printed; a call under observation is armed with the
 * last-error sentinel and its line prints ret= and err=.
 *
 * Sections (run all with no argument, or one by name):
 *
 *   click      single holding "alpha beta gamma", the focus on the
 *              parent and EM_SETSEL(0, 5) set: EM_CHARFROMPOS at the
 *              points first; then clicks a quarter into 7 (the first,
 *              which takes the focus), three quarters into 2, right of
 *              the text and in the left margin
 *   mlclick    multi holding eight lines of different lengths:
 *              EM_CHARFROMPOS inside a line, past a line's end, above
 *              the client area and in the part line below the whole
 *              ones; clicks inside a line and past its end, then after
 *              EM_LINESCROLL(0, 2) on the second line shown, then in
 *              the part line below the whole ones
 *   drag       presses dragged and released: single forward (2 to 9,
 *              GetCapture while held and after) and backward (12 to 4),
 *              multi across three lines
 *   autoscroll a press held past the edit's edge: multi (twelve lines)
 *              12 pixels below it, then above it; single (36
 *              characters, 12 wide) 12 pixels right of it, then left
 *   shift      Shift-clicks (Shift pressed by SendInput too): from a
 *              click, forward then backward, then from EM_SETSEL(5, 2)
 *              (the caret at 2); multi across lines
 *   dblclk     double-clicks on single holding "alpha beta,
 *              gamma.delta  epsilon": in a word followed by a comma, in
 *              "gamma.delta", in the two blanks after it, in the last
 *              word; a double-click dragged to the last word; on multi,
 *              a word at a line's end and one inside the next line
 *   readonly   an ES_READONLY single-line edit: a click that takes the
 *              focus, a drag, a double-click; the text after
 *   disabled   a WS_DISABLED single-line edit with EM_SETSEL(1, 3): what
 *              WindowFromPoint finds there, a click on it, what the
 *              parent received, the selection and the focus after
 *   wheel      multi (twelve lines, focused): WHEEL_DELTA notches toward
 *              the user, past the end, away; two half notches; one with
 *              Ctrl held; then a multiline edit two lines high
 *   wheelsl    single (focused): a notch, the selection after and what
 *              the parent received (the default procedure's)
 *
 * Build (real Windows 2000 machine, MSVC 6; tests\build.bat edmouse):
 *   cl /nologo /I .. /DF2KT_SOURCE_CRC=0x%F2KT_CRC% edmouse.c user32.lib gdi32.lib
 */

#include "../common/f2kt.h"
#include <stdlib.h>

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
#ifndef MOUSEEVENTF_WHEEL
#define MOUSEEVENTF_WHEEL 0x0800
#endif
#ifndef MOUSEEVENTF_ABSOLUTE
#define MOUSEEVENTF_ABSOLUTE 0x8000
#endif
#ifndef KEYEVENTF_KEYUP
#define KEYEVENTF_KEYUP 0x0002
#endif
#ifndef WM_MOUSEWHEEL
#define WM_MOUSEWHEEL 0x020A
#endif
#ifndef WHEEL_DELTA
#define WHEEL_DELTA 120
#endif
#ifndef EM_POSFROMCHAR
#define EM_POSFROMCHAR 0x00D6
#endif
#ifndef EM_CHARFROMPOS
#define EM_CHARFROMPOS 0x00D7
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
} f2k_keybd_input;

typedef struct {
    DWORD type;
    union {
        f2k_mouse_input mi;
        f2k_keybd_input ki;
    } u;
} f2k_input;

typedef UINT (WINAPI *send_input_fn)(UINT count, f2k_input *inputs, int size);

static send_input_fn send_input;

#define PARENT_CLASS L"F2KEditMouseParent"
#define ID_SINGLE 101
#define ID_MULTI 102
#define ID_OTHER 103

#define SINGLE_STYLE (WS_CHILD | WS_VISIBLE | WS_BORDER | ES_LEFT | ES_AUTOHSCROLL)
#define MULTI_STYLE (WS_CHILD | WS_VISIBLE | WS_BORDER | ES_MULTILINE | ES_AUTOHSCROLL | ES_AUTOVSCROLL)

static HWND parent;
static HFONT font;
static int line_h;   /* the font's tmHeight */
static int avg_w;    /* the font's tmAveCharWidth */

/* --- What the windows record ------------------------------------------- */

#define MAX_COMMANDS 16

static int commands[MAX_COMMANDS][2];   /* id, code */
static int command_count;

/* The parent's own mouse messages. */
static int parent_downs;
static int parent_ups;
static int parent_wheels;

/* The edits' original procedure (EditWndProcW, the same for each). */
static WNDPROC edit_proc;

/* The input awaited: `wait_count` of message `wait_msg` reaching
 * `wait_hwnd` (a WM_MOUSEMOVE only at `wait_pt`, within a pixel). */
static HWND wait_hwnd;
static UINT wait_msg;
static int wait_count;
static int wait_moves;
static POINT wait_pt;
static int batch_done;

static int near1(int a, int b)
{
    return a - b >= -1 && a - b <= 1;
}

static void seen(HWND hwnd, UINT msg, LPARAM lparam)
{
    if (hwnd != wait_hwnd || msg != wait_msg || batch_done) {
        return;
    }
    if (msg == WM_MOUSEMOVE && !wait_moves
        && !(near1((short)LOWORD(lparam), wait_pt.x) && near1((short)HIWORD(lparam), wait_pt.y))) {
        return;
    }
    if (--wait_count <= 0) {
        batch_done = 1;
    }
}

static LRESULT CALLBACK watch_proc(HWND hwnd, UINT msg, WPARAM wparam, LPARAM lparam)
{
    LRESULT r = CallWindowProcW(edit_proc, hwnd, msg, wparam, lparam);

    if (msg == WM_MOUSEMOVE || msg == WM_LBUTTONDOWN || msg == WM_LBUTTONUP || msg == WM_LBUTTONDBLCLK
        || msg == WM_MOUSEWHEEL) {
        seen(hwnd, msg, lparam);
    }
    return r;
}

static LRESULT CALLBACK parent_proc(HWND hwnd, UINT msg, WPARAM wparam, LPARAM lparam)
{
    int code;

    if (msg == WM_COMMAND && lparam != 0) {
        code = HIWORD(wparam);
        if (code != EN_HSCROLL && code != EN_VSCROLL && command_count < MAX_COMMANDS) {
            commands[command_count][0] = LOWORD(wparam);
            commands[command_count][1] = code;
            command_count++;
        }
        return 0;
    }
    if (msg == WM_LBUTTONDOWN) {
        parent_downs++;
    } else if (msg == WM_LBUTTONUP) {
        parent_ups++;
    } else if (msg == WM_MOUSEWHEEL) {
        parent_wheels++;
        seen(hwnd, msg, lparam);
        return 0;
    }
    if (msg == WM_LBUTTONDOWN || msg == WM_LBUTTONUP) {
        seen(hwnd, msg, lparam);
    }
    return DefWindowProcW(hwnd, msg, wparam, lparam);
}

static const char *code_name(int code)
{
    static char b[16];

    switch (code) {
    case EN_SETFOCUS: return "EN_SETFOCUS";
    case EN_KILLFOCUS: return "EN_KILLFOCUS";
    case EN_CHANGE: return "EN_CHANGE";
    case EN_UPDATE: return "EN_UPDATE";
    case EN_MAXTEXT: return "EN_MAXTEXT";
    }
    sprintf(b, "0x%X", (unsigned)code);
    return b;
}

/* The notifications since the last print, on one line, then forgotten. */
static void print_commands(void)
{
    char buf[400];
    int n = 0;
    int i;

    if (command_count == 0) {
        line("  notifications: none");
        return;
    }
    for (i = 0; i < command_count; i++) {
        n += sprintf(buf + n, "%s%d %s", i == 0 ? "" : ", ", commands[i][0], code_name(commands[i][1]));
    }
    line("  notifications: %s", buf);
    command_count = 0;
}

/* --- Helpers ----------------------------------------------------------- */

static HINSTANCE instance(void)
{
    return GetModuleHandleW(NULL);
}

static void dispatch_queued(void)
{
    MSG m;
    int n = 0;

    while (n++ < 2000 && PeekMessageW(&m, NULL, 0, 0, PM_REMOVE)) {
        TranslateMessage(&m);
        DispatchMessageW(&m);
    }
}

/* Pump for `limit` milliseconds at most, until batch_done. */
static int pump_batch(DWORD limit)
{
    DWORD start = GetTickCount();
    DWORD elapsed;

    for (;;) {
        dispatch_queued();
        if (batch_done) {
            break;
        }
        elapsed = GetTickCount() - start;
        if (elapsed >= limit) {
            break;
        }
        MsgWaitForMultipleObjects(0, NULL, FALSE, limit - elapsed, QS_ALLINPUT);
    }
    dispatch_queued();
    return batch_done;
}

static const char *who(HWND h)
{
    if (h == NULL) {
        return "none";
    }
    if (h == parent) {
        return "the parent";
    }
    if (GetParent(h) == parent) {
        switch (GetDlgCtrlID(h)) {
        case ID_SINGLE: return "the single-line edit";
        case ID_MULTI: return "the multiline edit";
        case ID_OTHER: return "the other edit";
        }
    }
    return "another window";
}

/* A child edit, its font set, subclassed; the notifications forgotten. */
static HWND make_edit(DWORD style, int id, int x, int y, int cx, int cy, const WCHAR *text, const char *what)
{
    HWND h;
    DWORD err;

    arm();
    h = CreateWindowExW(0, L"Edit", text, style, x, y, cx, cy, parent, (HMENU)id, instance(), NULL);
    err = GetLastError();
    line("CreateWindowExW(\"Edit\", %s, id %d): non-NULL %s err=%s", what, id, yesno(h != NULL), leif_of(err, h == NULL));
    if (h == NULL) {
        return NULL;
    }
    SendMessageW(h, WM_SETFONT, (WPARAM)font, TRUE);
    edit_proc = (WNDPROC)SetWindowLongW(h, GWL_WNDPROC, (LONG)watch_proc);
    UpdateWindow(h);
    dispatch_queued();
    command_count = 0;
    return h;
}

/* The single-line edit: one line high, `chars` average characters wide. */
static HWND make_single(DWORD extra, int id, int chars, const WCHAR *text, const char *what)
{
    return make_edit(SINGLE_STYLE | extra, id, 10, 10, chars * avg_w + 8, line_h + 8, text, what);
}

/* The multiline edit: its client area `lines` and a half lines high. */
static HWND make_multi(int lines, const WCHAR *text, const char *what)
{
    return make_edit(MULTI_STYLE, ID_MULTI, 10, 60, 30 * avg_w + 8, lines * line_h + line_h / 2 + 4, text, what);
}

/* The parent: registered, created centred and top-most, the foreground
 * asked for; the font's metrics measured. */
static void open_parent(void)
{
    WNDCLASSW wc;
    ATOM a;
    DWORD err;
    HDC dc;
    HGDIOBJ old;
    TEXTMETRICW tm;
    int cx = GetSystemMetrics(SM_CXSCREEN);
    int cy = GetSystemMetrics(SM_CYSCREEN);
    HMODULE user = GetModuleHandleA("user32.dll");

    send_input = user != NULL ? (send_input_fn)GetProcAddress(user, "SendInput") : NULL;
    ZeroMemory(&wc, sizeof wc);
    wc.lpfnWndProc = parent_proc;
    wc.hInstance = instance();
    wc.hCursor = LoadCursorW(NULL, MAKEINTRESOURCEW(32512));
    wc.hbrBackground = (HBRUSH)(COLOR_BTNFACE + 1);
    wc.lpszClassName = PARENT_CLASS;
    arm();
    a = RegisterClassW(&wc);
    err = GetLastError();
    line("RegisterClassW(F2KEditMouseParent): atom nonzero %s err=%s", yesno(a != 0), leif_of(err, a == 0));
    arm();
    parent = CreateWindowExW(WS_EX_TOPMOST, PARENT_CLASS, L"F2K edit mouse", WS_POPUP | WS_BORDER | WS_VISIBLE,
                             (cx - 420) / 2, (cy - 300) / 2, 420, 300, NULL, NULL, instance(), NULL);
    err = GetLastError();
    line("CreateWindowExW(F2KEditMouseParent, visible, top-most, centred): non-NULL %s err=%s",
         yesno(parent != NULL), leif_of(err, parent == NULL));
    font = (HFONT)GetStockObject(ANSI_FIXED_FONT);
    dc = GetDC(parent);
    old = SelectObject(dc, font);
    ZeroMemory(&tm, sizeof tm);
    GetTextMetricsW(dc, &tm);
    SelectObject(dc, old);
    ReleaseDC(parent, dc);
    line_h = tm.tmHeight > 0 ? tm.tmHeight : 16;
    avg_w = tm.tmAveCharWidth > 0 ? tm.tmAveCharWidth : 8;
    dispatch_queued();
    SetForegroundWindow(parent);
    dispatch_queued();
    SetFocus(parent);
    line("SetForegroundWindow(the parent): the foreground %s", yesno(GetForegroundWindow() == parent));
    command_count = 0;
}

static void close_parent(void)
{
    if (parent != NULL) {
        DestroyWindow(parent);
    }
    dispatch_queued();
    UnregisterClassW(PARENT_CLASS, instance());
    parent = NULL;
}

/* EM_POSFROMCHAR's point of unit `i` (not under observation). */
static POINT pos_of(HWND h, int i)
{
    LRESULT r = SendMessageW(h, EM_POSFROMCHAR, (WPARAM)i, 0);
    POINT p;

    p.x = (short)LOWORD(r);
    p.y = (short)HIWORD(r);
    return p;
}

/* The client point `quarters` quarters into unit `i` (on its line: the
 * next unit's point when it is on the same line, else an average
 * character on), half a line down. */
static POINT into(HWND h, int i, int quarters)
{
    POINT p = pos_of(h, i);
    POINT n = pos_of(h, i + 1);
    int w = (n.y == p.y && n.x > p.x) ? n.x - p.x : avg_w;

    p.x += w * quarters / 4;
    p.y += line_h / 2;
    return p;
}

/* The client point right of a single-line edit's text, 3 pixels in from
 * its client area's right edge, half a line down. */
static POINT right_end(HWND h)
{
    RECT rc;
    POINT p;

    GetClientRect(h, &rc);
    p.x = rc.right - 3;
    p.y = pos_of(h, 0).y + line_h / 2;
    return p;
}

static POINT to_screen(HWND h, POINT p)
{
    ClientToScreen(h, &p);
    return p;
}

/* A screen coordinate as SendInput's absolute one. */
static LONG normalise(LONG v, int size)
{
    return ((2 * v + 1) * 32768L) / size;
}

static void set_move(f2k_input *in, POINT screen)
{
    ZeroMemory(in, sizeof *in);
    in->type = INPUT_MOUSE;
    in->u.mi.dx = normalise(screen.x, GetSystemMetrics(SM_CXSCREEN));
    in->u.mi.dy = normalise(screen.y, GetSystemMetrics(SM_CYSCREEN));
    in->u.mi.dwFlags = MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE;
}

static void set_button(f2k_input *in, DWORD flags)
{
    ZeroMemory(in, sizeof *in);
    in->type = INPUT_MOUSE;
    in->u.mi.dwFlags = flags;
}

static void set_wheel(f2k_input *in, int delta)
{
    ZeroMemory(in, sizeof *in);
    in->type = INPUT_MOUSE;
    in->u.mi.mouseData = (DWORD)delta;
    in->u.mi.dwFlags = MOUSEEVENTF_WHEEL;
}

static void set_key(f2k_input *in, WORD vk, int up)
{
    ZeroMemory(in, sizeof *in);
    in->type = INPUT_KEYBOARD;
    in->u.ki.wVk = vk;
    in->u.ki.dwFlags = up ? KEYEVENTF_KEYUP : 0;
}

/* Whether input may go: SendInput is there, the parent is the
 * foreground window, and WindowFromPoint at the client point `p` of `h`
 * is `expected`; says why not otherwise. */
static int may_send(HWND h, POINT p, HWND expected)
{
    HWND w;

    if (send_input == NULL) {
        line("SendInput: not exported by user32, no input sent");
        return 0;
    }
    if (parent == NULL || h == NULL || GetForegroundWindow() != parent) {
        line("the parent is not the foreground window: no input sent");
        return 0;
    }
    w = WindowFromPoint(to_screen(h, p));
    if (w != expected) {
        line("WindowFromPoint finds %s, not %s: no input sent", who(w), who(expected));
        return 0;
    }
    return 1;
}

/* The last press, so the next one is no double-click unless meant. */
static DWORD last_press_time;
static POINT last_press;
static int pressed_once;

static void settle(POINT screen)
{
    DWORD since = GetTickCount() - last_press_time;
    DWORD wait = GetDoubleClickTime() + 50;

    if (pressed_once && since < wait && abs(screen.x - last_press.x) <= GetSystemMetrics(SM_CXDOUBLECLK)
        && abs(screen.y - last_press.y) <= GetSystemMetrics(SM_CYDOUBLECLK)) {
        Sleep(wait - since);
    }
}

static void pressed(POINT screen)
{
    last_press_time = GetTickCount();
    last_press = screen;
    pressed_once = 1;
}

/* Send the batch and pump until `count` of `msg` reach `target` (a
 * WM_MOUSEMOVE at the client point `pt`), or 2 seconds pass. */
static void send_batch(f2k_input *in, int n, HWND target, UINT msg, int count, POINT pt, const char *what)
{
    UINT sent;
    int arrived;

    dispatch_queued();
    wait_hwnd = target;
    wait_msg = msg;
    wait_count = count;
    wait_moves = 0;
    wait_pt = pt;
    batch_done = 0;
    parent_downs = 0;
    parent_ups = 0;
    parent_wheels = 0;
    arm();
    sent = send_input((UINT)n, in, (int)sizeof(f2k_input));
    line("%s: SendInput(%d events) ret=%u err=%s", what, n, sent, leif(sent == 0));
    arrived = pump_batch(2000);
    if (!arrived) {
        line("  the input did not arrive within 2 seconds");
    }
}

/* EM_GETSEL of `h`, and for a selection the end the caret is at. */
static void print_sel(HWND h)
{
    DWORD a = 0, b = 0;
    POINT c, pa, pb;
    int da, db;
    char end[48];

    SendMessageW(h, EM_GETSEL, (WPARAM)&a, (LPARAM)&b);
    end[0] = '\0';
    if (a != b && GetFocus() == h && GetCaretPos(&c)) {
        pa = pos_of(h, (int)a);
        pb = pos_of(h, (int)(b > 0 ? b - 1 : b));
        if (b > 0) {
            pb.x += avg_w;
        }
        da = abs(c.x - pa.x) + abs(c.y - pa.y);
        db = abs(c.x - pb.x) + abs(c.y - pb.y);
        sprintf(end, ", the caret at its %s", da < db ? "start" : "end");
    }
    line("  EM_GETSEL (%lu, %lu)%s", (unsigned long)a, (unsigned long)b, end);
}

/* EM_GETFIRSTVISIBLELINE of `h`. */
static void print_first(HWND h)
{
    LRESULT r;

    arm();
    r = SendMessageW(h, EM_GETFIRSTVISIBLELINE, 0, 0);
    line("  EM_GETFIRSTVISIBLELINE: ret=%ld err=%s", (long)r, leif(0));
}

static void print_focus_capture(void)
{
    line("  the focus: %s; GetCapture: %s", who(GetFocus()), who(GetCapture()));
}

/* A click (or `clicks` of them at once: 2 is a double-click) at the
 * client point `p` of `h`, with Shift held for `shift`. */
static void click(HWND h, POINT p, int clicks, int shift, const char *what)
{
    f2k_input in[8];
    int n = 0;
    int i;
    POINT screen = to_screen(h, p);

    if (!may_send(h, p, h)) {
        return;
    }
    settle(screen);
    set_move(&in[n++], screen);
    if (shift) {
        set_key(&in[n++], VK_SHIFT, 0);
    }
    for (i = 0; i < clicks; i++) {
        set_button(&in[n++], MOUSEEVENTF_LEFTDOWN);
        set_button(&in[n++], MOUSEEVENTF_LEFTUP);
    }
    if (shift) {
        set_key(&in[n++], VK_SHIFT, 1);
    }
    send_batch(in, n, h, WM_LBUTTONUP, clicks, p, what);
    pressed(screen);
}

/* A press at `from` dragged to `to` (client points of `h`), held there. */
static void press_to(HWND h, POINT from, POINT to, const char *what)
{
    f2k_input in[3];
    POINT screen = to_screen(h, from);

    if (!may_send(h, from, h)) {
        return;
    }
    settle(screen);
    set_move(&in[0], screen);
    set_button(&in[1], MOUSEEVENTF_LEFTDOWN);
    set_move(&in[2], to_screen(h, to));
    send_batch(in, 3, h, WM_MOUSEMOVE, 1, to, what);
    pressed(screen);
}

/* The held button moved to `to`, still held. */
static void move_held(HWND h, POINT to, const char *what)
{
    f2k_input in[1];

    set_move(&in[0], to_screen(h, to));
    send_batch(in, 1, h, WM_MOUSEMOVE, 1, to, what);
}

/* The held button released where it is. */
static void release(HWND h, const char *what)
{
    f2k_input in[1];
    POINT none;

    none.x = none.y = 0;
    set_button(&in[0], MOUSEEVENTF_LEFTUP);
    send_batch(in, 1, h, WM_LBUTTONUP, 1, none, what);
}

/* Wheel turns of `delta` each (`count` of them), Ctrl held for `ctrl`,
 * the cursor over `h`'s client point `p`; awaited at `target`. */
static void turn(HWND h, POINT p, int delta, int count, int ctrl, HWND target, const char *what)
{
    f2k_input in[8];
    int n = 0;
    int i;

    if (!may_send(h, p, h)) {
        return;
    }
    set_move(&in[n++], to_screen(h, p));
    if (ctrl) {
        set_key(&in[n++], VK_CONTROL, 0);
    }
    for (i = 0; i < count; i++) {
        set_wheel(&in[n++], delta);
    }
    if (ctrl) {
        set_key(&in[n++], VK_CONTROL, 1);
    }
    send_batch(in, n, target, WM_MOUSEWHEEL, count, p, what);
}

/* EM_CHARFROMPOS at the client point `p`, its answer as the unit and the
 * line. */
static void char_from_pos(HWND h, POINT p, const char *what)
{
    LRESULT r;

    arm();
    r = SendMessageW(h, EM_CHARFROMPOS, 0, MAKELPARAM(p.x, p.y));
    line("EM_CHARFROMPOS(%s): ret=0x%08lX (unit %u, line %u) err=%s", what, (unsigned long)r,
         (unsigned)LOWORD(r), (unsigned)HIWORD(r), leif(0));
}

/* Pump while the button is held, until `h`'s selection is (a, b) and
 * its first visible line `first` (-1: any), or 5 seconds pass. */
static void hold_until(HWND h, DWORD a, DWORD b, int first)
{
    DWORD start = GetTickCount();
    DWORD s = 0, e = 0;
    int reached = 0;

    for (;;) {
        dispatch_queued();
        SendMessageW(h, EM_GETSEL, (WPARAM)&s, (LPARAM)&e);
        if (s == a && e == b
            && (first < 0 || SendMessageW(h, EM_GETFIRSTVISIBLELINE, 0, 0) == (LRESULT)first)) {
            reached = 1;
            break;
        }
        if (GetTickCount() - start >= 5000) {
            break;
        }
        MsgWaitForMultipleObjects(0, NULL, FALSE, 50, QS_ALLINPUT);
    }
    line("  held: the selection reached (%lu, %lu)%s within 5 seconds: %s", (unsigned long)a, (unsigned long)b,
         first < 0 ? "" : " and its first line", yesno(reached));
}

/* The section's common start and end. */
static void begin(POINT *saved)
{
    GetCursorPos(saved);
    open_parent();
}

static void end(POINT saved)
{
    close_parent();
    SetCursorPos(saved.x, saved.y);
}

/* --- click ------------------------------------------------------------- */

static void sec_click(void)
{
    POINT saved;
    POINT p;
    HWND h;

    begin(&saved);
    h = make_single(0, ID_SINGLE, 40, L"alpha beta gamma", "single, \"alpha beta gamma\"");
    if (h != NULL) {
        SendMessageW(h, EM_SETSEL, 0, 5);
        char_from_pos(h, into(h, 7, 1), "a quarter into 7");
        char_from_pos(h, into(h, 2, 3), "three quarters into 2");
        char_from_pos(h, right_end(h), "right of the text");
        p.x = 0;
        p.y = line_h / 2;
        char_from_pos(h, p, "the left margin");
        line("the focus before: %s; EM_SETSEL(0, 5) set", who(GetFocus()));
        click(h, into(h, 7, 1), 1, 0, "click a quarter into 7");
        print_sel(h);
        print_focus_capture();
        print_commands();
        click(h, into(h, 2, 3), 1, 0, "click three quarters into 2");
        print_sel(h);
        click(h, right_end(h), 1, 0, "click right of the text");
        print_sel(h);
        p.x = 0;
        p.y = line_h / 2;
        click(h, p, 1, 0, "click in the left margin");
        print_sel(h);
        print_focus_capture();
        print_commands();
    }
    end(saved);
}

/* --- mlclick ----------------------------------------------------------- */

static const WCHAR eight_lines[] =
    L"zero one\r\nfirst line here\r\n2\r\nthird line is longer\r\nfour\r\nfifth\r\nsixth line\r\nseventh";

static void sec_mlclick(void)
{
    POINT saved;
    POINT p;
    HWND h;

    begin(&saved);
    h = make_multi(4, eight_lines, "multi, eight lines");
    if (h != NULL) {
        char_from_pos(h, into(h, 13, 1), "a quarter into line 1's unit 13 (its 3)");
        p = into(h, 28, 0);
        p.x += 3 * avg_w;
        char_from_pos(h, p, "three characters past line 2's end");
        p = into(h, 2, 1);
        p.y = -3;
        char_from_pos(h, p, "3 pixels above the client area");
        p.y = pos_of(h, 0).y + 4 * line_h + line_h / 4;
        char_from_pos(h, p, "in the part line below the four whole ones");
        click(h, into(h, 13, 1), 1, 0, "click a quarter into unit 13 (line 1)");
        print_sel(h);
        print_first(h);
        print_focus_capture();
        print_commands();
        p = into(h, 28, 0);
        p.x += 3 * avg_w;
        click(h, p, 1, 0, "click three characters past line 2's end");
        print_sel(h);
        SendMessageW(h, EM_LINESCROLL, 0, 2);
        line("EM_LINESCROLL(0, 2) sent");
        print_first(h);
        click(h, into(h, 31, 1), 1, 0, "click a quarter into unit 31 (line 3, the second shown)");
        print_sel(h);
        print_first(h);
        p = into(h, 31, 1);
        p.y = pos_of(h, 31).y + 3 * line_h + line_h / 4;
        click(h, p, 1, 0, "click in the part line below the four whole ones");
        print_sel(h);
        print_first(h);
    }
    end(saved);
}

/* --- drag -------------------------------------------------------------- */

static void sec_drag(void)
{
    POINT saved;
    HWND h;
    HWND m;

    begin(&saved);
    h = make_single(0, ID_SINGLE, 40, L"alpha beta gamma", "single, \"alpha beta gamma\"");
    m = make_multi(4, eight_lines, "multi, eight lines");
    if (h != NULL && m != NULL) {
        SetFocus(h);
        command_count = 0;
        press_to(h, into(h, 2, 1), into(h, 9, 1), "press a quarter into 2, move a quarter into 9");
        print_sel(h);
        print_focus_capture();
        release(h, "release");
        print_sel(h);
        print_focus_capture();
        press_to(h, into(h, 12, 1), into(h, 4, 1), "press a quarter into 12, move a quarter into 4");
        release(h, "release");
        print_sel(h);
        press_to(m, into(m, 2, 1), into(m, 28, 1), "press a quarter into unit 2 (line 0), move into unit 28 (line 2)");
        release(m, "release");
        print_sel(m);
        print_first(m);
        print_focus_capture();
        print_commands();
    }
    end(saved);
}

/* --- autoscroll -------------------------------------------------------- */

static const WCHAR twelve_lines[] =
    L"line 00\r\nline 01\r\nline 02\r\nline 03\r\nline 04\r\nline 05\r\n"
    L"line 06\r\nline 07\r\nline 08\r\nline 09\r\nline 10\r\nline 11";

static void sec_autoscroll(void)
{
    POINT saved;
    POINT p;
    HWND h;
    HWND m;
    RECT rc;

    begin(&saved);
    m = make_multi(4, twelve_lines, "multi, twelve lines");
    if (m != NULL) {
        SetFocus(m);
        GetClientRect(m, &rc);
        p = into(m, 11, 1);
        p.y = rc.bottom + 12;
        press_to(m, into(m, 11, 1), p, "press a quarter into unit 11 (line 1), move 12 below the edit");
        hold_until(m, 11, 101, 8);
        print_sel(m);
        print_first(m);
        p.y = -12;
        move_held(m, p, "move 12 above the edit");
        hold_until(m, 2, 11, 0);
        print_sel(m);
        print_first(m);
        release(m, "release");
        print_focus_capture();
        DestroyWindow(m);
    }
    h = make_single(0, ID_SINGLE, 12, L"abcdefghijklmnopqrstuvwxyz0123456789", "single, 36 characters, 12 wide");
    if (h != NULL) {
        SetFocus(h);
        GetClientRect(h, &rc);
        p = into(h, 1, 1);
        p.x = rc.right + 12;
        press_to(h, into(h, 1, 1), p, "press a quarter into 1, move 12 right of the edit");
        hold_until(h, 1, 36, -1);
        print_sel(h);
        line("  EM_GETFIRSTVISIBLELINE nonzero: %s", yesno(SendMessageW(h, EM_GETFIRSTVISIBLELINE, 0, 0) != 0));
        p.x = -12;
        move_held(h, p, "move 12 left of the edit");
        hold_until(h, 0, 1, 0);
        print_sel(h);
        print_first(h);
        release(h, "release");
        print_focus_capture();
    }
    print_commands();
    end(saved);
}

/* --- shift ------------------------------------------------------------- */

static void sec_shift(void)
{
    POINT saved;
    HWND h;
    HWND m;

    begin(&saved);
    h = make_single(0, ID_SINGLE, 40, L"alpha beta gamma", "single, \"alpha beta gamma\"");
    m = make_multi(4, eight_lines, "multi, eight lines");
    if (h != NULL && m != NULL) {
        SetFocus(h);
        command_count = 0;
        click(h, into(h, 3, 1), 1, 0, "click a quarter into 3");
        print_sel(h);
        click(h, into(h, 8, 1), 1, 1, "Shift-click a quarter into 8");
        print_sel(h);
        click(h, into(h, 1, 1), 1, 1, "Shift-click a quarter into 1");
        print_sel(h);
        SendMessageW(h, EM_SETSEL, 5, 2);
        line("EM_SETSEL(5, 2) sent");
        print_sel(h);
        click(h, into(h, 7, 1), 1, 1, "Shift-click a quarter into 7");
        print_sel(h);
        line("GetKeyState(VK_SHIFT) down after: %s", yesno(GetKeyState(VK_SHIFT) < 0));
        click(m, into(m, 2, 1), 1, 0, "click a quarter into unit 2 (line 0)");
        print_sel(m);
        click(m, into(m, 28, 1), 1, 1, "Shift-click a quarter into unit 28 (line 2)");
        print_sel(m);
        print_commands();
    }
    end(saved);
}

/* --- dblclk ------------------------------------------------------------ */

static void sec_dblclk(void)
{
    POINT saved;
    HWND h;
    HWND m;
    f2k_input in[6];
    POINT from;
    POINT to;

    begin(&saved);
    h = make_single(0, ID_SINGLE, 40, L"alpha beta, gamma.delta  epsilon",
                    "single, \"alpha beta, gamma.delta  epsilon\"");
    m = make_multi(4, L"first line\r\nsecond word here", "multi, \"first line\\r\\nsecond word here\"");
    if (h != NULL && m != NULL) {
        SetFocus(h);
        command_count = 0;
        click(h, into(h, 7, 1), 2, 0, "double-click a quarter into 7 (beta)");
        print_sel(h);
        print_focus_capture();
        click(h, into(h, 14, 1), 2, 0, "double-click a quarter into 14 (gamma.delta)");
        print_sel(h);
        click(h, into(h, 23, 1), 2, 0, "double-click a quarter into 23 (the first blank of two)");
        print_sel(h);
        click(h, into(h, 27, 1), 2, 0, "double-click a quarter into 27 (epsilon)");
        print_sel(h);
        /* A double-click whose second press is dragged to epsilon. */
        from = into(h, 7, 1);
        to = into(h, 27, 1);
        if (may_send(h, from, h)) {
            Sleep(GetDoubleClickTime() + 50);
            set_move(&in[0], to_screen(h, from));
            set_button(&in[1], MOUSEEVENTF_LEFTDOWN);
            set_button(&in[2], MOUSEEVENTF_LEFTUP);
            set_button(&in[3], MOUSEEVENTF_LEFTDOWN);
            set_move(&in[4], to_screen(h, to));
            set_button(&in[5], MOUSEEVENTF_LEFTUP);
            send_batch(in, 6, h, WM_LBUTTONUP, 2, to, "double-click a quarter into 7, the second press dragged into 27");
            pressed(to_screen(h, to));
            print_sel(h);
            print_focus_capture();
        }
        click(m, into(m, 7, 1), 2, 0, "double-click a quarter into unit 7 (\"line\", line 0's end)");
        print_sel(m);
        click(m, into(m, 21, 1), 2, 0, "double-click a quarter into unit 21 (\"word\", line 1)");
        print_sel(m);
        print_commands();
    }
    end(saved);
}

/* --- readonly ---------------------------------------------------------- */

static void sec_readonly(void)
{
    POINT saved;
    HWND h;
    WCHAR buf[64];

    begin(&saved);
    h = make_single(ES_READONLY, ID_SINGLE, 40, L"alpha beta gamma", "single, ES_READONLY, \"alpha beta gamma\"");
    if (h != NULL) {
        click(h, into(h, 6, 1), 1, 0, "click a quarter into 6");
        print_sel(h);
        print_focus_capture();
        print_commands();
        press_to(h, into(h, 2, 1), into(h, 9, 1), "press a quarter into 2, move a quarter into 9");
        release(h, "release");
        print_sel(h);
        click(h, into(h, 12, 1), 2, 0, "double-click a quarter into 12 (gamma)");
        print_sel(h);
        buf[0] = 0;
        SendMessageW(h, WM_GETTEXT, 64, (LPARAM)buf);
        line("  text \"%s\"", ws(buf));
        print_commands();
    }
    end(saved);
}

/* --- disabled ---------------------------------------------------------- */

static void sec_disabled(void)
{
    POINT saved;
    POINT p;
    HWND h;
    HWND w;

    begin(&saved);
    h = make_single(WS_DISABLED, ID_SINGLE, 40, L"alpha beta gamma", "single, WS_DISABLED, \"alpha beta gamma\"");
    if (h != NULL) {
        SendMessageW(h, EM_SETSEL, 1, 3);
        p = into(h, 6, 1);
        w = WindowFromPoint(to_screen(h, p));
        line("WindowFromPoint(a quarter into 6): %s", who(w));
        if (w == parent && may_send(h, p, parent)) {
            f2k_input in[3];

            settle(to_screen(h, p));
            set_move(&in[0], to_screen(h, p));
            set_button(&in[1], MOUSEEVENTF_LEFTDOWN);
            set_button(&in[2], MOUSEEVENTF_LEFTUP);
            send_batch(in, 3, parent, WM_LBUTTONUP, 1, p, "click a quarter into 6");
            pressed(to_screen(h, p));
            line("  the parent received WM_LBUTTONDOWN %s, WM_LBUTTONUP %s", yesno(parent_downs == 1),
                 yesno(parent_ups == 1));
        }
        print_sel(h);
        print_focus_capture();
        print_commands();
    }
    end(saved);
}

/* --- wheel ------------------------------------------------------------- */

static void sec_wheel(void)
{
    POINT saved;
    POINT p;
    HWND m;
    HWND two;

    begin(&saved);
    m = make_multi(4, twelve_lines, "multi, twelve lines");
    if (m != NULL) {
        SetFocus(m);
        command_count = 0;
        p = into(m, 2, 1);
        turn(m, p, -WHEEL_DELTA, 1, 0, m, "a notch toward the user");
        print_first(m);
        turn(m, p, -WHEEL_DELTA, 1, 0, m, "another");
        print_first(m);
        turn(m, p, -WHEEL_DELTA, 2, 0, m, "two more");
        print_first(m);
        turn(m, p, WHEEL_DELTA, 1, 0, m, "a notch away");
        print_first(m);
        turn(m, p, -WHEEL_DELTA / 2, 1, 0, m, "half a notch toward the user");
        print_first(m);
        turn(m, p, -WHEEL_DELTA / 2, 1, 0, m, "another half");
        print_first(m);
        turn(m, p, WHEEL_DELTA, 1, 1, m, "a notch away, Ctrl held");
        print_first(m);
        print_sel(m);
        print_commands();
        DestroyWindow(m);
    }
    two = make_multi(2, L"one\r\ntwo\r\nthree\r\nfour\r\nfive\r\nsix", "multi, two lines high, six lines");
    if (two != NULL) {
        SetFocus(two);
        command_count = 0;
        p = into(two, 1, 1);
        turn(two, p, -WHEEL_DELTA, 1, 0, two, "a notch toward the user");
        print_first(two);
    }
    end(saved);
}

/* --- wheelsl ----------------------------------------------------------- */

static void sec_wheelsl(void)
{
    POINT saved;
    HWND h;

    begin(&saved);
    h = make_single(0, ID_SINGLE, 40, L"alpha beta gamma", "single, \"alpha beta gamma\"");
    if (h != NULL) {
        SetFocus(h);
        SendMessageW(h, EM_SETSEL, 2, 4);
        command_count = 0;
        turn(h, into(h, 6, 1), -WHEEL_DELTA, 1, 0, parent, "a notch toward the user");
        line("  the parent received WM_MOUSEWHEEL: %s", yesno(parent_wheels == 1));
        print_sel(h);
        print_commands();
    }
    end(saved);
}

static const section_t sections[] = {
    { "click", sec_click, F2KT_ALWAYS },
    { "mlclick", sec_mlclick, F2KT_ALWAYS },
    { "drag", sec_drag, F2KT_ALWAYS },
    { "autoscroll", sec_autoscroll, F2KT_ALWAYS },
    { "shift", sec_shift, F2KT_ALWAYS },
    { "dblclk", sec_dblclk, F2KT_ALWAYS },
    { "readonly", sec_readonly, F2KT_ALWAYS },
    { "disabled", sec_disabled, F2KT_ALWAYS },
    { "wheel", sec_wheel, F2KT_ALWAYS },
    { "wheelsl", sec_wheelsl, F2KT_ALWAYS },
    { NULL, NULL, 0 }
};

int main(int argc, char **argv)
{
    /* A bad handle or window would fault: no dialog stops the capture. */
    SetErrorMode(SEM_NOGPFAULTERRORBOX | SEM_FAILCRITICALERRORS);
    return run_sections("edmouse", sections, argc, argv);
}
