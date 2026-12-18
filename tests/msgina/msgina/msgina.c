/*
 * msgina - the interactive GINA's Wlx* export surface, probed standalone:
 * the fixture LoadLibraryA("msgina.dll")s the DLL and resolves every export
 * through GetProcAddress, then calls the Wlx* functions with fabricated
 * parameters to observe return values, last errors and faults. On the
 * capture machine this loads the real msgina; on F2K it loads the GINA stub,
 * whose answers differ, which the [pending] declaration expects.
 *
 * What is probeable standalone and what is not follows from the interface
 * contract (the public winwlx.h lineage): the Wlx* functions are normally
 * called BY winlogon, so a probe supplies what winlogon would pass. The
 * probes never print machine-specific values: no addresses, handle values or
 * account names - pointer arguments print only as set/NULL, small integer
 * arguments (versions, SAS types, options, timeouts) as themselves.
 *
 * Blocking calls: every probe that could show UI goes through a NULL (or
 * bogus) context, which the GINA cannot build any window from - every UI
 * path needs the hWlx handle, the dispatch table and the desktops the
 * context carries - so the call faults on the context or refuses; it cannot
 * block. The one exception is WlxInitialize, whose green path passes the
 * fixture's OWN 25-entry dispatch table: every winlogon callback msgina
 * makes lands in a recording stub that prints and returns a canned value,
 * so no modal path through the table exists. The green paths of the SAS and
 * display exports (a real context: the logon dialog, the security dialog,
 * the unlock dialog) are modal on the real msgina and are deliberately not
 * probed here.
 *
 * Standalone-init limitation (recorded by the first captures): the real
 * msgina refused every WlxInitialize from this fixture process. The first
 * capture showed it refusing right after WlxGetOption(WLX_OPTION_DISPATCH_
 * TABLE_SIZE) - the stub answered the entry count where winlogon answers
 * the table's size in bytes; the option stubs now answer as winlogon itself
 * answers and print the answer they give. The second capture showed the
 * refusal moving to right after WlxUseCtrlAltDel when hWlx was a bogus
 * handle - msgina uses hWlx as a window - so the green calls now pass the
 * fixture's own real window's HWND as hWlx. If the green call still refuses
 * with no further dispatch calls (the dispatch= count on each initialize
 * line shows how far msgina got), the cause lies outside the table and the
 * window - a caller-identity check no standalone process can satisfy - and
 * the context-dependent green paths are unprobeable from a corpus fixture:
 * they would need an in-winlogon capture on the real machine. Either way
 * the blocks print an explicit "green probes unavailable" line rather than
 * silently skipping.
 *
 * Every call runs inside __try: a fault inside the DLL prints as
 * fault=0x... instead of ending the process. The last error is armed with
 * the sentinel before each call, so a call that fails without setting it
 * prints err=-.
 *
 * Sections (run all with no argument, or one by name):
 *
 *   exports    the 19 named exports of the DLL resolved by name, found or
 *              not found (ShellShutdownDialog is resolved but never called:
 *              it is the shutdown dialog itself)
 *   negotiate  WlxNegotiate over a winlogon-version matrix (0, 1.0 to 1.4,
 *              2.0, 0xFFFFFFFF) with a sentinel preset in the out parameter,
 *              and a NULL out parameter in __try
 *   initialize WlxInitialize with the fixture's own recording dispatch
 *              table (the plausible call, then a second call in the same
 *              process), then the refusals: NULL winstation, a bogus
 *              winstation, NULL hWlx, NULL context out, NULL table
 *   queries    the non-UI query and notification exports with the context
 *              WlxInitialize handed back - WlxIsLockOk, WlxIsLogoffOk,
 *              WlxLogoff, WlxShutdown over shutdown action-code types,
 *              WlxScreenSaverNotify, WlxNetworkProviderLoad - each with
 *              NULL-context (and for WlxIsLockOk bogus-context) refusals
 *   sasred     the SAS, display, status and shell-start exports, red paths
 *              only: NULL context over the SAS types (and a bogus context
 *              for the three Wlx*SAS functions), every other parameter a
 *              valid buffer
 *
 * Build (real Windows 2000 machine, MSVC 6; tests\build.bat msgina):
 *   cl /nologo /MD /I .. /DF2KT_SOURCE_CRC=0x%F2KT_CRC% msgina.c
 */

#include "../common/f2kt.h"

/* --- the public GINA interface constants (winwlx.h lineage) -------------- */

#define WLX_VERSION_1_3 0x00010003
#define WLX_OPTION_USE_CTRL_ALT_DEL 1
#define WLX_OPTION_CONTEXT_POINTER 2
#define WLX_OPTION_USE_SMART_CARD 3
#define WLX_OPTION_SMART_CARD_PRESENT 0x00010001
#define WLX_OPTION_SMART_CARD_INFO 0x00010002
#define WLX_OPTION_DISPATCH_TABLE_SIZE 0x00010003

/* --- the Wlx* exports, through GetProcAddress ----------------------------- */

typedef BOOL(WINAPI *negotiate_fn)(DWORD, DWORD *);
typedef BOOL(WINAPI *initialize_fn)(LPWSTR, HANDLE, PVOID, PVOID, PVOID *);
typedef VOID(WINAPI *display_sas_notice_fn)(PVOID);
typedef int(WINAPI *logged_out_sas_fn)(PVOID, DWORD, PVOID, PVOID, DWORD *, HANDLE *, PVOID, PVOID *);
typedef BOOL(WINAPI *activate_shell_fn)(PVOID, LPWSTR, LPWSTR, PVOID);
typedef int(WINAPI *logged_on_sas_fn)(PVOID, DWORD, PVOID);
typedef VOID(WINAPI *display_locked_notice_fn)(PVOID);
typedef int(WINAPI *wksta_locked_sas_fn)(PVOID, DWORD);
typedef BOOL(WINAPI *is_lock_ok_fn)(PVOID);
typedef BOOL(WINAPI *is_logoff_ok_fn)(PVOID);
typedef VOID(WINAPI *logoff_fn)(PVOID);
typedef VOID(WINAPI *shutdown_fn)(PVOID, DWORD);
typedef BOOL(WINAPI *screen_saver_notify_fn)(PVOID, BOOL *);
typedef BOOL(WINAPI *start_app_fn)(PVOID, LPWSTR, PVOID, LPWSTR);
typedef BOOL(WINAPI *network_provider_load_fn)(PVOID, PVOID);
typedef BOOL(WINAPI *display_status_fn)(PVOID, HDESK, DWORD, LPWSTR, LPWSTR);
typedef BOOL(WINAPI *get_status_fn)(PVOID, DWORD *, LPWSTR, DWORD);
typedef BOOL(WINAPI *remove_status_fn)(PVOID);
typedef BOOL(WINAPI *shell_shutdown_dialog_fn)(PVOID);

static negotiate_fn p_negotiate;
static initialize_fn p_initialize;
static display_sas_notice_fn p_display_sas_notice;
static logged_out_sas_fn p_logged_out_sas;
static activate_shell_fn p_activate_shell;
static logged_on_sas_fn p_logged_on_sas;
static display_locked_notice_fn p_display_locked_notice;
static wksta_locked_sas_fn p_wksta_locked_sas;
static is_lock_ok_fn p_is_lock_ok;
static is_logoff_ok_fn p_is_logoff_ok;
static logoff_fn p_logoff;
static shutdown_fn p_shutdown;
static screen_saver_notify_fn p_screen_saver_notify;
static start_app_fn p_start_app;
static network_provider_load_fn p_network_provider_load;
static display_status_fn p_display_status;
static get_status_fn p_get_status;
static remove_status_fn p_remove_status;
static shell_shutdown_dialog_fn p_shell_shutdown_dialog;

static HMODULE g_msgina;

/* The MPR notification block WlxLoggedOutSAS and WlxNetworkProviderLoad
 * take (the public WLX_MPR_NOTIFY_INFO layout). */
typedef struct mprnotifyinfo {
    LPWSTR pszUserName;
    LPWSTR pszDomain;
    LPWSTR pszPassword;
    LPWSTR pszOldPassword;
} mprnotifyinfo;

/* Whether an export is there: a probe whose call is missing prints
 * "not found" and stops. */
static int have(const char *name, void *p)
{
    if (p == NULL) {
        line("%s not found", name);
        return 0;
    }
    return 1;
}

/* One call the DLL may fault on, inside __try: the fault's code and the
 * last error print instead of ending the process. The sentinel is armed
 * first, so a call that fails without setting the last error prints err=-. */
static DWORD g_code, g_err;
static int g_ret;
#define GUARD(stmt)                                                                                                    \
    do {                                                                                                               \
        arm();                                                                                                         \
        g_code = 0;                                                                                                    \
        g_ret = 0;                                                                                                     \
        g_err = F2KT_UNTOUCHED;                                                                                        \
        __try {                                                                                                        \
            stmt;                                                                                                      \
            g_err = GetLastError();                                                                                    \
        } __except (EXCEPTION_EXECUTE_HANDLER) {                                                                      \
            g_code = GetExceptionCode();                                                                               \
            g_err = F2KT_UNTOUCHED;                                                                                    \
        }                                                                                                              \
    } while (0)

static void guard_bool(const char *label)
{
    if (g_code != 0) {
        line("%s: fault=0x%08lX", label, g_code);
    } else {
        line("%s: ret=%s err=%s", label, yesno(g_ret), leif_of(g_err, !g_ret));
    }
}

/* An int-returning Wlx*SAS call: the return is a WLX_SAS_ACTION_* code,
 * which starts at 1, so 0 or below is the failure test for the last error. */
static void guard_int(const char *label)
{
    if (g_code != 0) {
        line("%s: fault=0x%08lX", label, g_code);
    } else {
        line("%s: ret=%d err=%s", label, g_ret, leif_of(g_err, g_ret <= 0));
    }
}

static void guard_void(const char *label)
{
    if (g_code != 0) {
        line("%s: fault=0x%08lX", label, g_code);
    } else {
        line("%s: returned", label);
    }
}

/* An out parameter's value: the sentinel survives as "untouched", anything
 * else prints as itself (a version constant, never a machine value). */
static const char *hexout(DWORD v)
{
    static char bufs[4][16];
    static int next;
    char *b = bufs[next++ & 3];

    if (v == 0xCCCCCCCC) {
        sprintf(b, "untouched");
    } else {
        sprintf(b, "0x%08lX", v);
    }
    return b;
}

/* A small integer argument as itself, anything pointer-shaped as "ptr". */
static const char *valshape(unsigned long v)
{
    static char bufs[4][24];
    static int next;
    char *b = bufs[next++ & 3];

    if (v < 0x10000) {
        sprintf(b, "%lu", v);
    } else {
        sprintf(b, "ptr");
    }
    return b;
}

/* A dialog template argument: a resource id as "#id", a string as itself. */
static const char *resname(const WCHAR *s)
{
    static char bufs[4][64];
    static int next;
    char *b = bufs[next++ & 3];

    if (s == NULL) {
        sprintf(b, "(null)");
    } else if ((DWORD)s < 0x10000) {
        sprintf(b, "#%lu", (DWORD)s);
    } else {
        sprintf(b, "%s", ws(s));
    }
    return b;
}

/* --- the fixture's own winlogon dispatch table ----------------------------
 * WlxInitialize receives winlogon's 25-entry dispatch table; the fixture
 * passes its own, whose every entry is a recording stub with the public
 * signature. msgina's callbacks therefore print and return canned values
 * instead of reaching a real winlogon - no modal path exists through the
 * table, and which entries msgina calls (with what arguments) is itself
 * pinned by the capture. Each stub saves and restores the last error around
 * its own printing, so the fixture's err= pins read what msgina set, not
 * the stub's WriteFile. */

#define STUB_ENTER()                                                                                                   \
    DWORD savederr;                                                                                                    \
    savederr = GetLastError();                                                                                         \
    g_dispatch_calls++
#define STUB_LEAVE() SetLastError(savederr)

/* How many dispatch-table entries msgina has called so far: printed per
 * initialize call, so the capture shows how far msgina got before answering. */
static unsigned long g_dispatch_calls;

static VOID WINAPI stub_use_cad(HANDLE hWlx)
{
    STUB_ENTER();
    line("  dispatch WlxUseCtrlAltDel");
    STUB_LEAVE();
}

static VOID WINAPI stub_set_context(HANDLE hWlx, PVOID ctx)
{
    STUB_ENTER();
    line("  dispatch WlxSetContextPointer(ctx=%s)", yesno(ctx != NULL));
    STUB_LEAVE();
}

static VOID WINAPI stub_sas_notify(HANDLE hWlx, DWORD sasType)
{
    STUB_ENTER();
    line("  dispatch WlxSasNotify(type=%lu)", sasType);
    STUB_LEAVE();
}

static BOOL WINAPI stub_set_timeout(HANDLE hWlx, DWORD timeout)
{
    STUB_ENTER();
    line("  dispatch WlxSetTimeout(%lu)", timeout);
    STUB_LEAVE();
    return TRUE;
}

static int WINAPI stub_assign_shell(HANDLE hWlx, HANDLE hToken, HANDLE hProcess, HANDLE hThread)
{
    STUB_ENTER();
    line("  dispatch WlxAssignShellProtection");
    STUB_LEAVE();
    return 1;
}

static int WINAPI stub_message_box(HANDLE hWlx, HWND hwndOwner, LPWSTR lpszText, LPWSTR lpszTitle, UINT fuStyle)
{
    STUB_ENTER();
    line("  dispatch WlxMessageBox(text=%s title=%s style=%u)", ws(lpszText), ws(lpszTitle), fuStyle);
    STUB_LEAVE();
    return 0;
}

static int WINAPI stub_dialog_box(HANDLE hWlx, HANDLE hInst, LPWSTR lpszTemplate, HWND hwndOwner, PVOID dlgProc)
{
    STUB_ENTER();
    line("  dispatch WlxDialogBox(template=%s)", resname(lpszTemplate));
    STUB_LEAVE();
    return 0;
}

static int WINAPI stub_dialog_box_param(HANDLE hWlx, HANDLE hInst, LPWSTR lpszTemplate, HWND hwndOwner, PVOID dlgProc,
                                        LPARAM dwInitParam)
{
    STUB_ENTER();
    line("  dispatch WlxDialogBoxParam(template=%s param=%s)", resname(lpszTemplate), valshape((unsigned long)dwInitParam));
    STUB_LEAVE();
    return 0;
}

static int WINAPI stub_dialog_box_indirect(HANDLE hWlx, HANDLE hInst, PVOID hDialogTemplate, HWND hwndOwner, PVOID dlgProc)
{
    STUB_ENTER();
    line("  dispatch WlxDialogBoxIndirect");
    STUB_LEAVE();
    return 0;
}

static int WINAPI stub_dialog_box_indirect_param(HANDLE hWlx, HANDLE hInst, PVOID hDialogTemplate, HWND hwndOwner,
                                                 PVOID dlgProc, LPARAM dwInitParam)
{
    STUB_ENTER();
    line("  dispatch WlxDialogBoxIndirectParam(param=%s)", valshape((unsigned long)dwInitParam));
    STUB_LEAVE();
    return 0;
}

static int WINAPI stub_switch_to_user(HANDLE hWlx)
{
    STUB_ENTER();
    line("  dispatch WlxSwitchDesktopToUser");
    STUB_LEAVE();
    return 1;
}

static int WINAPI stub_switch_to_winlogon(HANDLE hWlx)
{
    STUB_ENTER();
    line("  dispatch WlxSwitchDesktopToWinlogon");
    STUB_LEAVE();
    return 1;
}

static int WINAPI stub_change_pwd(HANDLE hWlx, PVOID pMprInfo, DWORD dwChangeInfo)
{
    STUB_ENTER();
    line("  dispatch WlxChangePasswordNotify(info=%lu)", dwChangeInfo);
    STUB_LEAVE();
    return 0;
}

static BOOL WINAPI stub_get_source_desktop(HANDLE hWlx, PVOID *ppDesktop)
{
    STUB_ENTER();
    line("  dispatch WlxGetSourceDesktop");
    STUB_LEAVE();
    if (ppDesktop != NULL) {
        *ppDesktop = NULL;
    }
    return FALSE;
}

static BOOL WINAPI stub_set_return_desktop(HANDLE hWlx, PVOID pDesktop)
{
    STUB_ENTER();
    line("  dispatch WlxSetReturnDesktop");
    STUB_LEAVE();
    return TRUE;
}

static BOOL WINAPI stub_create_user_desktop(HANDLE hWlx, HANDLE hToken, DWORD flags, LPWSTR pszDesktopName,
                                            PVOID *ppDesktop)
{
    STUB_ENTER();
    line("  dispatch WlxCreateUserDesktop(flags=%lu name=%s)", flags, ws(pszDesktopName));
    STUB_LEAVE();
    if (ppDesktop != NULL) {
        *ppDesktop = NULL;
    }
    return FALSE;
}

static int WINAPI stub_change_pwd_ex(HANDLE hWlx, PVOID pMprInfo, DWORD dwChangeInfo, LPWSTR pszProvider, PVOID pReserved)
{
    STUB_ENTER();
    line("  dispatch WlxChangePasswordNotifyEx(info=%lu)", dwChangeInfo);
    STUB_LEAVE();
    return 0;
}

static BOOL WINAPI stub_close_user_desktop(HANDLE hWlx, PVOID pDesktop, HANDLE hToken)
{
    STUB_ENTER();
    line("  dispatch WlxCloseUserDesktop");
    STUB_LEAVE();
    return TRUE;
}

/* The option stubs answer as winlogon itself answers (the round-1 capture
 * showed the real msgina refusing WlxInitialize right after asking
 * WlxGetOption(WLX_OPTION_DISPATCH_TABLE_SIZE): the stub answered the entry
 * count 25 where winlogon answers the table's size in bytes, 25 pointers).
 * Known options succeed with a plausible value; an option winlogon would
 * refuse answers FALSE with ERROR_INVALID_PARAMETER (87), as winlogon does.
 * Each stub prints the answer it gives, so the capture records what msgina
 * was told. */
static BOOL WINAPI stub_set_option(HANDLE hWlx, DWORD option, unsigned long value, unsigned long *pOldValue)
{
    STUB_ENTER();
    switch (option) {
    case WLX_OPTION_USE_CTRL_ALT_DEL:
    case WLX_OPTION_CONTEXT_POINTER:
    case WLX_OPTION_USE_SMART_CARD:
        line("  dispatch WlxSetOption(option=%lu value=%s) answering TRUE", option, valshape(value));
        STUB_LEAVE();
        if (pOldValue != NULL) {
            *pOldValue = 0;
        }
        return TRUE;
    default:
        line("  dispatch WlxSetOption(option=%lu value=%s) answering FALSE err=87", option, valshape(value));
        STUB_LEAVE();
        SetLastError(87);
        return FALSE;
    }
}

static BOOL WINAPI stub_get_option(HANDLE hWlx, DWORD option, unsigned long *pValue)
{
    STUB_ENTER();
    switch (option) {
    case WLX_OPTION_USE_CTRL_ALT_DEL:
    case WLX_OPTION_CONTEXT_POINTER:
    case WLX_OPTION_USE_SMART_CARD:
    case WLX_OPTION_SMART_CARD_PRESENT:
    case WLX_OPTION_SMART_CARD_INFO:
        line("  dispatch WlxGetOption(option=%lu) answering TRUE value=0", option);
        STUB_LEAVE();
        if (pValue != NULL) {
            *pValue = 0;
        }
        return TRUE;
    case WLX_OPTION_DISPATCH_TABLE_SIZE:
        /* The dispatch table's size in bytes, as winlogon answers it. */
        line("  dispatch WlxGetOption(option=%lu) answering TRUE value=%lu",
             option, (unsigned long)(25 * sizeof(void *)));
        STUB_LEAVE();
        if (pValue != NULL) {
            *pValue = 25 * sizeof(void *);
        }
        return TRUE;
    default:
        line("  dispatch WlxGetOption(option=%lu) answering FALSE err=87", option);
        STUB_LEAVE();
        SetLastError(87);
        return FALSE;
    }
}

static VOID WINAPI stub_win31_migrate(HANDLE hWlx)
{
    STUB_ENTER();
    line("  dispatch WlxWin31Migrate");
    STUB_LEAVE();
}

static BOOL WINAPI stub_query_client_creds(PVOID pCred)
{
    STUB_ENTER();
    line("  dispatch WlxQueryClientCredentials");
    STUB_LEAVE();
    return FALSE;
}

static BOOL WINAPI stub_query_ic_creds(PVOID pCred)
{
    STUB_ENTER();
    line("  dispatch WlxQueryInetConnectorCredentials");
    STUB_LEAVE();
    return FALSE;
}

static BOOL WINAPI stub_disconnect(void)
{
    STUB_ENTER();
    line("  dispatch WlxDisconnect");
    STUB_LEAVE();
    return TRUE;
}

static DWORD WINAPI stub_query_ts_data(HANDLE hWlx, PVOID pTSData, WCHAR *pUserName, WCHAR *pDomain)
{
    STUB_ENTER();
    line("  dispatch WlxQueryTerminalServicesData");
    STUB_LEAVE();
    return 0;
}

/* The table, in the public WLX_DISPATCH_VERSION_1_3 entry order. */
typedef struct dispatchtable {
    VOID(WINAPI *WlxUseCtrlAltDel)(HANDLE);
    VOID(WINAPI *WlxSetContextPointer)(HANDLE, PVOID);
    VOID(WINAPI *WlxSasNotify)(HANDLE, DWORD);
    BOOL(WINAPI *WlxSetTimeout)(HANDLE, DWORD);
    int(WINAPI *WlxAssignShellProtection)(HANDLE, HANDLE, HANDLE, HANDLE);
    int(WINAPI *WlxMessageBox)(HANDLE, HWND, LPWSTR, LPWSTR, UINT);
    int(WINAPI *WlxDialogBox)(HANDLE, HANDLE, LPWSTR, HWND, PVOID);
    int(WINAPI *WlxDialogBoxParam)(HANDLE, HANDLE, LPWSTR, HWND, PVOID, LPARAM);
    int(WINAPI *WlxDialogBoxIndirect)(HANDLE, HANDLE, PVOID, HWND, PVOID);
    int(WINAPI *WlxDialogBoxIndirectParam)(HANDLE, HANDLE, PVOID, HWND, PVOID, LPARAM);
    int(WINAPI *WlxSwitchDesktopToUser)(HANDLE);
    int(WINAPI *WlxSwitchDesktopToWinlogon)(HANDLE);
    int(WINAPI *WlxChangePasswordNotify)(HANDLE, PVOID, DWORD);
    BOOL(WINAPI *WlxGetSourceDesktop)(HANDLE, PVOID *);
    BOOL(WINAPI *WlxSetReturnDesktop)(HANDLE, PVOID);
    BOOL(WINAPI *WlxCreateUserDesktop)(HANDLE, HANDLE, DWORD, LPWSTR, PVOID *);
    int(WINAPI *WlxChangePasswordNotifyEx)(HANDLE, PVOID, DWORD, LPWSTR, PVOID);
    BOOL(WINAPI *WlxCloseUserDesktop)(HANDLE, PVOID, HANDLE);
    BOOL(WINAPI *WlxSetOption)(HANDLE, DWORD, unsigned long, unsigned long *);
    BOOL(WINAPI *WlxGetOption)(HANDLE, DWORD, unsigned long *);
    VOID(WINAPI *WlxWin31Migrate)(HANDLE);
    BOOL(WINAPI *WlxQueryClientCredentials)(PVOID);
    BOOL(WINAPI *WlxQueryInetConnectorCredentials)(PVOID);
    BOOL(WINAPI *WlxDisconnect)(void);
    DWORD(WINAPI *WlxQueryTerminalServicesData)(HANDLE, PVOID, WCHAR *, WCHAR *);
} dispatchtable;

static dispatchtable g_dispatch = {
    stub_use_cad,
    stub_set_context,
    stub_sas_notify,
    stub_set_timeout,
    stub_assign_shell,
    stub_message_box,
    stub_dialog_box,
    stub_dialog_box_param,
    stub_dialog_box_indirect,
    stub_dialog_box_indirect_param,
    stub_switch_to_user,
    stub_switch_to_winlogon,
    stub_change_pwd,
    stub_get_source_desktop,
    stub_set_return_desktop,
    stub_create_user_desktop,
    stub_change_pwd_ex,
    stub_close_user_desktop,
    stub_set_option,
    stub_get_option,
    stub_win31_migrate,
    stub_query_client_creds,
    stub_query_ic_creds,
    stub_disconnect,
    stub_query_ts_data
};

/* --- the fixture's own window ---------------------------------------------
 * The green WlxInitialize calls pass a real window's HWND as hWlx: the real
 * msgina uses hWlx as a window (the round-2 capture shows it refusing right
 * after WlxUseCtrlAltDel when hWlx was a bogus handle, every window call on
 * it failing). The window is the fixture's own - its own class, hidden, on
 * the fixture's own desktop - created lazily by the sections that need it
 * and destroyed at their end. */
static HWND g_probe_hwnd;

static LRESULT WINAPI probe_wnd_proc(HWND hwnd, UINT msg, WPARAM wParam, LPARAM lParam)
{
    return DefWindowProcA(hwnd, msg, wParam, lParam);
}

static void ensure_probe_window(void)
{
    WNDCLASSA wc;
    HINSTANCE inst;

    if (g_probe_hwnd != NULL) {
        return;
    }
    inst = GetModuleHandleA(NULL);
    memset(&wc, 0, sizeof wc);
    wc.lpfnWndProc = probe_wnd_proc;
    wc.hInstance = inst;
    wc.lpszClassName = "F2KMsginaProbe";
    arm();
    if (!RegisterClassA(&wc)) {
        line("probe window: RegisterClass failed err=%s", leif(1));
        return;
    }
    arm();
    g_probe_hwnd = CreateWindowExA(0, "F2KMsginaProbe", "msgina probe", 0, 0, 0, 0, 0,
                                   NULL, NULL, inst, NULL);
    if (g_probe_hwnd == NULL) {
        line("probe window: CreateWindowEx failed err=%s", leif(1));
    } else {
        line("probe window: created");
    }
}

static void free_probe_window(void)
{
    if (g_probe_hwnd != NULL) {
        DestroyWindow(g_probe_hwnd);
        g_probe_hwnd = NULL;
    }
}

/* One WlxInitialize with the fixture's own dispatch table and winlogon's
 * argument shape: the winstation name, a hWlx handle, no reserved pointer,
 * the table, the context out. The green calls pass the fixture's own real
 * window as hWlx. Returns the context msgina handed back, NULL on failure
 * or fault. The dispatch= count is how many table entries msgina called
 * during the call - with a refusal right after WlxUseCtrlAltDel and no
 * further calls, the cause is outside the table (a caller-identity check no
 * standalone process can satisfy). */
static PVOID gina_init(const char *label)
{
    PVOID ctx;
    unsigned long before;

    before = g_dispatch_calls;
    ctx = NULL;
    GUARD(g_ret = p_initialize(L"WinSta0", g_probe_hwnd, NULL, (PVOID)&g_dispatch, &ctx));
    if (g_code != 0) {
        line("%s: fault=0x%08lX dispatch=%lu", label, g_code, g_dispatch_calls - before);
        return NULL;
    }
    line("%s: ret=%s err=%s ctx=%s dispatch=%lu", label, yesno(g_ret), leif_of(g_err, !g_ret),
         yesno(ctx != NULL), g_dispatch_calls - before);
    return g_ret ? ctx : NULL;
}

/* --- sections -------------------------------------------------------------- */

static void sec_exports(void)
{
    static const char *names[] = {
        "ShellShutdownDialog", "WlxActivateUserShell", "WlxDisplayLockedNotice",
        "WlxDisplaySASNotice", "WlxDisplayStatusMessage", "WlxGetStatusMessage",
        "WlxInitialize", "WlxIsLockOk", "WlxIsLogoffOk", "WlxLoggedOnSAS",
        "WlxLoggedOutSAS", "WlxLogoff", "WlxNegotiate", "WlxNetworkProviderLoad",
        "WlxRemoveStatusMessage", "WlxScreenSaverNotify", "WlxShutdown",
        "WlxStartApplication", "WlxWkstaLockedSAS"
    };
    int i;
    void *p;

    if (g_msgina == NULL) {
        line("msgina.dll not loaded");
        return;
    }
    for (i = 0; i < 19; i++) {
        p = GetProcAddress(g_msgina, names[i]);
        line("export %s: %s", names[i], p != NULL ? "found" : "not found");
    }
}

static void sec_negotiate(void)
{
    static const DWORD versions[] = {
        0x00000000, 0x00010000, 0x00010001, 0x00010002,
        0x00010003, 0x00010004, 0x00020000, 0xFFFFFFFF
    };
    DWORD out;
    BOOL r;
    int i;

    if (!have("WlxNegotiate", (void *)p_negotiate)) {
        return;
    }
    for (i = 0; i < 8; i++) {
        out = 0xCCCCCCCC;
        arm();
        r = p_negotiate(versions[i], &out);
        line("WlxNegotiate(winlogon=0x%08lX): ret=%s err=%s dll=%s",
             versions[i], yesno(r), leif(!r), hexout(out));
    }
    GUARD(g_ret = p_negotiate(WLX_VERSION_1_3, NULL));
    guard_bool("WlxNegotiate(1.3, NULL out)");
}

static void sec_initialize(void)
{
    PVOID ctx;

    if (!have("WlxInitialize", (void *)p_initialize)) {
        return;
    }
    ensure_probe_window();
    /* The plausible call with the fixture's own real window as hWlx, then a
     * second initialization in the same process (pins whether re-init is
     * refused once initialized). If the green call yields no context, the
     * block says so in its output: every context-dependent green probe (the
     * queries section, the SAS and display green paths) then cannot run from
     * this process, and the capture records that limitation instead of
     * silently skipping them. */
    ctx = gina_init("WlxInitialize(WinSta0, real hwnd, table)");
    if (ctx == NULL) {
        line("initialize: green call gave no context (refused or faulted, see above);"
             " context-dependent green probes unavailable from this process");
    }
    gina_init("WlxInitialize(second call)");
    /* The refusals, the context out valid unless it is the probe; the NULL
     * table last, so a red that unexpectedly succeeds cannot color the rest.
     * The bogus-hWlx probe keeps the earlier green call's conditions (a bogus
     * handle) pinned as a red fact now that the green call passes a real
     * window; the other reds keep their captured arguments. */
    ctx = NULL;
    GUARD(g_ret = p_initialize(L"WinSta0", (HANDLE)0x1234, NULL, (PVOID)&g_dispatch, &ctx));
    guard_bool("WlxInitialize(bogus hWlx)");
    ctx = NULL;
    GUARD(g_ret = p_initialize(NULL, (HANDLE)0x1234, NULL, (PVOID)&g_dispatch, &ctx));
    guard_bool("WlxInitialize(NULL winsta)");
    ctx = NULL;
    GUARD(g_ret = p_initialize(L"F2KNoSuchWinsta", (HANDLE)0x1234, NULL, (PVOID)&g_dispatch, &ctx));
    guard_bool("WlxInitialize(bogus winsta)");
    ctx = NULL;
    GUARD(g_ret = p_initialize(L"WinSta0", NULL, NULL, (PVOID)&g_dispatch, &ctx));
    guard_bool("WlxInitialize(NULL hWlx)");
    ctx = NULL;
    GUARD(g_ret = p_initialize(L"WinSta0", (HANDLE)0x1234, NULL, (PVOID)&g_dispatch, NULL));
    guard_bool("WlxInitialize(NULL context out)");
    ctx = NULL;
    GUARD(g_ret = p_initialize(L"WinSta0", (HANDLE)0x1234, NULL, NULL, &ctx));
    guard_bool("WlxInitialize(NULL table)");
    free_probe_window();
}

static void sec_queries(void)
{
    static const DWORD shutdownTypes[] = { 0, 1, 5, 10, 11, 0xFFFFFFFF };
    PVOID ctx;
    BOOL r;
    BOOL secure;
    mprnotifyinfo mpr;
    int i;
    char label[72];

    secure = 0;
    if (!have("WlxInitialize", (void *)p_initialize)) {
        return;
    }
    ensure_probe_window();
    ctx = gina_init("WlxInitialize(for queries)");
    if (ctx == NULL) {
        line("queries: green probes unavailable - WlxInitialize gave no context"
             " (see the initialize block); red probes still run");
    }

    /* The green probes run purest query first and the riskiest last
     * (WlxNetworkProviderLoad can load providers; the notifications follow
     * the queries): every modal path through the dispatch table is stubbed,
     * so only a direct-UI path could block, and the last printed line names
     * the probe if one ever does. */
    if (have("WlxIsLockOk", (void *)p_is_lock_ok)) {
        if (ctx != NULL) {
            arm();
            r = p_is_lock_ok(ctx);
            line("WlxIsLockOk(ctx): ret=%s err=%s", yesno(r), leif(!r));
        }
        GUARD(g_ret = p_is_lock_ok(NULL));
        guard_bool("WlxIsLockOk(NULL ctx)");
        GUARD(g_ret = p_is_lock_ok((PVOID)0x1234));
        guard_bool("WlxIsLockOk(bogus ctx)");
    }
    if (have("WlxIsLogoffOk", (void *)p_is_logoff_ok)) {
        if (ctx != NULL) {
            arm();
            r = p_is_logoff_ok(ctx);
            line("WlxIsLogoffOk(ctx): ret=%s err=%s", yesno(r), leif(!r));
        }
        GUARD(g_ret = p_is_logoff_ok(NULL));
        guard_bool("WlxIsLogoffOk(NULL ctx)");
    }
    if (have("WlxScreenSaverNotify", (void *)p_screen_saver_notify)) {
        if (ctx != NULL) {
            secure = 0xCC;
            arm();
            r = p_screen_saver_notify(ctx, &secure);
            line("WlxScreenSaverNotify(ctx): ret=%s err=%s secure=%s",
                 yesno(r), leif(!r), secure == 0xCC ? "untouched" : yesno(secure));
            GUARD(g_ret = p_screen_saver_notify(ctx, NULL));
            guard_bool("WlxScreenSaverNotify(NULL secure out)");
        }
        GUARD(g_ret = p_screen_saver_notify(NULL, &secure));
        guard_bool("WlxScreenSaverNotify(NULL ctx)");
    }
    if (have("WlxLogoff", (void *)p_logoff)) {
        if (ctx != NULL) {
            GUARD(p_logoff(ctx));
            guard_void("WlxLogoff(ctx)");
        }
        GUARD(p_logoff(NULL));
        guard_void("WlxLogoff(NULL ctx)");
    }
    if (have("WlxShutdown", (void *)p_shutdown)) {
        if (ctx != NULL) {
            for (i = 0; i < 6; i++) {
                sprintf(label, "WlxShutdown(ctx, type=%lu)", shutdownTypes[i]);
                GUARD(p_shutdown(ctx, shutdownTypes[i]));
                guard_void(label);
            }
        }
        GUARD(p_shutdown(NULL, 5));
        guard_void("WlxShutdown(NULL ctx, type=5)");
    }
    if (have("WlxNetworkProviderLoad", (void *)p_network_provider_load)) {
        memset(&mpr, 0, sizeof mpr);
        if (ctx != NULL) {
            arm();
            r = p_network_provider_load(ctx, &mpr);
            line("WlxNetworkProviderLoad(ctx): ret=%s err=%s", yesno(r), leif(!r));
        }
        GUARD(g_ret = p_network_provider_load(NULL, &mpr));
        guard_bool("WlxNetworkProviderLoad(NULL ctx)");
    }
    free_probe_window();
}

static void sec_sasred(void)
{
    static const DWORD outTypes[] = { 1, 4, 0xFFFFFFFF };
    static const DWORD onTypes[] = { 0, 1, 2, 3, 4, 5, 6, 7, 0xFFFFFFFF };
    static const DWORD lockedTypes[] = { 1, 4, 0xFFFFFFFF };
    unsigned char authId[8];
    unsigned char logonSid[68];
    mprnotifyinfo mpr;
    DWORD options;
    HANDLE token;
    PVOID profile;
    WCHAR msgBuf[64];
    DWORD opts;
    int i;
    char label[72];

    /* Red paths only: a NULL (or bogus) context, every other parameter a
     * valid buffer, so the context is the only invalid input. */
    memset(authId, 0, sizeof authId);
    memset(logonSid, 0, sizeof logonSid);

    if (have("WlxLoggedOutSAS", (void *)p_logged_out_sas)) {
        for (i = 0; i < 3; i++) {
            options = 0;
            token = NULL;
            profile = NULL;
            memset(&mpr, 0, sizeof mpr);
            sprintf(label, "WlxLoggedOutSAS(NULL ctx, type=%lu)", outTypes[i]);
            GUARD(g_ret = p_logged_out_sas(NULL, outTypes[i], authId, logonSid, &options, &token, &mpr, &profile));
            guard_int(label);
        }
        options = 0;
        token = NULL;
        profile = NULL;
        memset(&mpr, 0, sizeof mpr);
        GUARD(g_ret = p_logged_out_sas((PVOID)0x1234, 1, authId, logonSid, &options, &token, &mpr, &profile));
        guard_int("WlxLoggedOutSAS(bogus ctx, type=1)");
    }
    if (have("WlxLoggedOnSAS", (void *)p_logged_on_sas)) {
        for (i = 0; i < 9; i++) {
            sprintf(label, "WlxLoggedOnSAS(NULL ctx, type=%lu)", onTypes[i]);
            GUARD(g_ret = p_logged_on_sas(NULL, onTypes[i], NULL));
            guard_int(label);
        }
        GUARD(g_ret = p_logged_on_sas((PVOID)0x1234, 1, NULL));
        guard_int("WlxLoggedOnSAS(bogus ctx, type=1)");
    }
    if (have("WlxWkstaLockedSAS", (void *)p_wksta_locked_sas)) {
        for (i = 0; i < 3; i++) {
            sprintf(label, "WlxWkstaLockedSAS(NULL ctx, type=%lu)", lockedTypes[i]);
            GUARD(g_ret = p_wksta_locked_sas(NULL, lockedTypes[i]));
            guard_int(label);
        }
        GUARD(g_ret = p_wksta_locked_sas((PVOID)0x1234, 1));
        guard_int("WlxWkstaLockedSAS(bogus ctx, type=1)");
    }
    if (have("WlxDisplaySASNotice", (void *)p_display_sas_notice)) {
        GUARD(p_display_sas_notice(NULL));
        guard_void("WlxDisplaySASNotice(NULL ctx)");
    }
    if (have("WlxDisplayLockedNotice", (void *)p_display_locked_notice)) {
        GUARD(p_display_locked_notice(NULL));
        guard_void("WlxDisplayLockedNotice(NULL ctx)");
    }
    if (have("WlxDisplayStatusMessage", (void *)p_display_status)) {
        GUARD(g_ret = p_display_status(NULL, NULL, 0, NULL, NULL));
        guard_bool("WlxDisplayStatusMessage(NULL ctx)");
    }
    if (have("WlxGetStatusMessage", (void *)p_get_status)) {
        opts = 0;
        memset(msgBuf, 0, sizeof msgBuf);
        GUARD(g_ret = p_get_status(NULL, &opts, msgBuf, 64));
        guard_bool("WlxGetStatusMessage(NULL ctx)");
    }
    if (have("WlxRemoveStatusMessage", (void *)p_remove_status)) {
        GUARD(g_ret = p_remove_status(NULL));
        guard_bool("WlxRemoveStatusMessage(NULL ctx)");
    }
    if (have("WlxActivateUserShell", (void *)p_activate_shell)) {
        GUARD(g_ret = p_activate_shell(NULL, L"WinSta0\\Default", NULL, NULL));
        guard_bool("WlxActivateUserShell(NULL ctx)");
    }
    if (have("WlxStartApplication", (void *)p_start_app)) {
        GUARD(g_ret = p_start_app(NULL, L"WinSta0\\Default", NULL, L"f2k-no-such-app.exe"));
        guard_bool("WlxStartApplication(NULL ctx)");
    }
}

static const section_t sections[] = {
    { "exports", sec_exports, F2KT_ALWAYS },
    { "negotiate", sec_negotiate, F2KT_ALWAYS },
    { "initialize", sec_initialize, F2KT_ALWAYS },
    { "queries", sec_queries, F2KT_ALWAYS },
    { "sasred", sec_sasred, F2KT_ALWAYS },
    { NULL, NULL, 0 }
};

int main(int argc, char **argv)
{
    SetErrorMode(SEM_NOGPFAULTERRORBOX | SEM_FAILCRITICALERRORS);
    /* No static msgina import in this file, so the linker adds no import
     * entry for it: load the DLL explicitly and resolve every export by
     * name, so the fixture still runs where F2K's msgina lacks one (the
     * probe prints "not found" and the block fails, as [pending] expects). */
    arm();
    g_msgina = LoadLibraryA("msgina.dll");
    if (g_msgina == NULL) {
        line("LoadLibraryA(msgina.dll): failed err=%s", leif(1));
    } else {
        p_negotiate = (negotiate_fn)GetProcAddress(g_msgina, "WlxNegotiate");
        p_initialize = (initialize_fn)GetProcAddress(g_msgina, "WlxInitialize");
        p_display_sas_notice = (display_sas_notice_fn)GetProcAddress(g_msgina, "WlxDisplaySASNotice");
        p_logged_out_sas = (logged_out_sas_fn)GetProcAddress(g_msgina, "WlxLoggedOutSAS");
        p_activate_shell = (activate_shell_fn)GetProcAddress(g_msgina, "WlxActivateUserShell");
        p_logged_on_sas = (logged_on_sas_fn)GetProcAddress(g_msgina, "WlxLoggedOnSAS");
        p_display_locked_notice = (display_locked_notice_fn)GetProcAddress(g_msgina, "WlxDisplayLockedNotice");
        p_wksta_locked_sas = (wksta_locked_sas_fn)GetProcAddress(g_msgina, "WlxWkstaLockedSAS");
        p_is_lock_ok = (is_lock_ok_fn)GetProcAddress(g_msgina, "WlxIsLockOk");
        p_is_logoff_ok = (is_logoff_ok_fn)GetProcAddress(g_msgina, "WlxIsLogoffOk");
        p_logoff = (logoff_fn)GetProcAddress(g_msgina, "WlxLogoff");
        p_shutdown = (shutdown_fn)GetProcAddress(g_msgina, "WlxShutdown");
        p_screen_saver_notify = (screen_saver_notify_fn)GetProcAddress(g_msgina, "WlxScreenSaverNotify");
        p_start_app = (start_app_fn)GetProcAddress(g_msgina, "WlxStartApplication");
        p_network_provider_load = (network_provider_load_fn)GetProcAddress(g_msgina, "WlxNetworkProviderLoad");
        p_display_status = (display_status_fn)GetProcAddress(g_msgina, "WlxDisplayStatusMessage");
        p_get_status = (get_status_fn)GetProcAddress(g_msgina, "WlxGetStatusMessage");
        p_remove_status = (remove_status_fn)GetProcAddress(g_msgina, "WlxRemoveStatusMessage");
        /* Resolved for the exports section's surface only: never called (it
         * is the shutdown dialog itself). */
        p_shell_shutdown_dialog = (shell_shutdown_dialog_fn)GetProcAddress(g_msgina, "ShellShutdownDialog");
    }

    return run_sections("msgina", sections, argc, argv);
}
