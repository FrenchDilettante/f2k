/*
 * userenv - the userenv.dll exports winlogon's profile and environment
 * setup calls (the W6 surface): LoadUserProfileA/W, UnloadUserProfile, the
 * profile-directory queries, CreateEnvironmentBlock/DestroyEnvironmentBlock,
 * ExpandEnvironmentStringsForUserA/W, and the policy/GPO entry points. All
 * 30 named exports are resolved through GetProcAddress on
 * GetModuleHandleA("userenv.dll"), so where F2K lacks an export the section
 * prints "not found" and the block fails, which the [pending] declaration
 * expects. The kernel32 helpers the probes need (GetCurrentProcess,
 * OpenProcessToken, CloseHandle, CreateEventA, GetEnvironmentVariableA/W)
 * are resolved the same way, so no OS call in this file is a static import
 * and no __imp__ for any of them appears. Every probe pins both paths: the
 * plausible call (own process
 * token, real buffers) and the refusal (NULL or bogus arguments), each
 * printing the return value and the last error through leif().
 *
 * Nothing machine-specific prints: profile paths come out as their shape
 * (each letter as 'a', each digit as 'd', separators and the drive colon as
 * themselves), the account name is only ever passed in, never printed, and
 * buffer lengths print only as whether they were set. The environment block's
 * content is the user's own, so only its creation and destruction print.
 *
 * Sections (run all with no argument, or one by name):
 *
 *   loadprofile  LoadUserProfileA/W with the own process token and the own
 *                user name, then UnloadUserProfile of the loaded profile;
 *                NULL token, a bogus token, an unknown user name, a wrong
 *                dwSize, a NULL PROFILEINFO in __try; UnloadUserProfile of
 *                NULL and of a bogus profile handle
 *   profiledirs  GetProfilesDirectory, GetDefaultUserProfileDirectory and
 *                GetAllUsersProfileDirectory (A and W): a full buffer (the
 *                path's shape), a zero and a one-unit size, a NULL buffer,
 *                a NULL size pointer; GetUserProfileDirectory A/W with the
 *                own token, NULL and a bogus token
 *   envblock     CreateEnvironmentBlock with the own token (inherit no and
 *                yes) and DestroyEnvironmentBlock of the created block; NULL
 *                token, a bogus token, a NULL out pointer in __try;
 *                DestroyEnvironmentBlock of NULL and of a bogus pointer in
 *                __try
 *   expanduser   ExpandEnvironmentStringsForUser A/W: a literal with no
 *                variables and an unknown %VAR% (the expanded text, both
 *                fixed), a short buffer, NULL token, a bogus token, a NULL
 *                destination, a NULL source in __try
 *   policy       GetProfileType (whether it writes its flags), RefreshPolicy
 *                machine and user, EnterCriticalPolicySection machine and
 *                user with LeaveCriticalPolicySection of each handle,
 *                LeaveCriticalPolicySection(NULL)
 *   gpo          GetGPOList A/W with the own token and with NULL, FreeGPOList
 *                of the returned list and of NULL, a NULL list out in
 *                __try; GetAppliedGPOList A/W red path; ProcessGroupPolicy-
 *                Completed with NULLs; RegisterGPNotification of a real event
 *                and of NULL, UnregisterGPNotification of each;
 *                DeleteProfile A/W with a bogus SID and with NULL
 *
 * Build (real Windows 2000 machine, MSVC 6; tests\build.bat userenv):
 *   cl /nologo /MD /I .. /DF2KT_SOURCE_CRC=0x%F2KT_CRC% userenv.c
 */

#include "../common/f2kt.h"

/* --- the userenv calls, through GetProcAddress ------------------------- */

/* The MSVC 6 SDK ships no userenv.h: the profile block the loader fills in. */
typedef struct profileinfo_a {
    DWORD dwSize;
    DWORD dwFlags;
    LPSTR lpUserName;
    LPSTR lpProfilePath;
    LPSTR lpDefaultPath;
    LPSTR lpServerName;
    LPSTR lpPolicyPath;
    HANDLE hProfile;
} profileinfo_a, *lpprofileinfo_a;

typedef struct profileinfo_w {
    DWORD dwSize;
    DWORD dwFlags;
    LPWSTR lpUserName;
    LPWSTR lpProfilePath;
    LPWSTR lpDefaultPath;
    LPWSTR lpServerName;
    LPWSTR lpPolicyPath;
    HANDLE hProfile;
} profileinfo_w, *lpprofileinfo_w;

#define PI_NOUI 0x00000001

typedef BOOL(WINAPI *load_profile_a_fn)(HANDLE, lpprofileinfo_a);
typedef BOOL(WINAPI *load_profile_w_fn)(HANDLE, lpprofileinfo_w);
typedef BOOL(WINAPI *unload_profile_fn)(HANDLE, HANDLE);
typedef BOOL(WINAPI *get_dir_a_fn)(LPSTR, LPDWORD);
typedef BOOL(WINAPI *get_dir_w_fn)(LPWSTR, LPDWORD);
typedef BOOL(WINAPI *get_user_dir_a_fn)(HANDLE, LPSTR, LPDWORD);
typedef BOOL(WINAPI *get_user_dir_w_fn)(HANDLE, LPWSTR, LPDWORD);
typedef BOOL(WINAPI *create_env_fn)(LPVOID *, HANDLE, BOOL);
typedef BOOL(WINAPI *destroy_env_fn)(LPVOID);
typedef DWORD(WINAPI *expand_user_a_fn)(HANDLE, LPCSTR, LPSTR, DWORD);
typedef DWORD(WINAPI *expand_user_w_fn)(HANDLE, LPCWSTR, LPWSTR, DWORD);
typedef BOOL(WINAPI *refresh_policy_fn)(BOOL);
typedef HANDLE(WINAPI *enter_policy_fn)(BOOL);
typedef BOOL(WINAPI *leave_policy_fn)(HANDLE);
typedef BOOL(WINAPI *get_profile_type_fn)(DWORD *);
typedef BOOL(WINAPI *get_gpo_list_a_fn)(HANDLE, LPCSTR, LPCSTR, LPCSTR, DWORD, void **);
typedef BOOL(WINAPI *get_gpo_list_w_fn)(HANDLE, LPCWSTR, LPCWSTR, LPCWSTR, DWORD, void **);
typedef BOOL(WINAPI *free_gpo_list_a_fn)(void *);
typedef BOOL(WINAPI *free_gpo_list_w_fn)(void *);
typedef DWORD(WINAPI *get_applied_gpo_a_fn)(DWORD, LPCSTR, void *, void *, void **);
typedef DWORD(WINAPI *get_applied_gpo_w_fn)(DWORD, LPCWSTR, void *, void *, void **);
typedef DWORD(WINAPI *process_gpo_fn)(void *, void *, DWORD);
typedef BOOL(WINAPI *reg_gp_notif_fn)(HANDLE, BOOL);
typedef BOOL(WINAPI *unreg_gp_notif_fn)(HANDLE);
typedef BOOL(WINAPI *delete_profile_a_fn)(LPCSTR, LPCSTR, LPCSTR);
typedef BOOL(WINAPI *delete_profile_w_fn)(LPCWSTR, LPCWSTR, LPCWSTR);

/* The kernel32 helpers the probes use, resolved the same way: no OS call
 * in this file is a static import, so the binary carries no __imp__ for any
 * of them and loads where F2K lacks them (the loader bootstrap in main -
 * GetModuleHandleA/LoadLibraryA/GetProcAddress/SetErrorMode, as in every
 * fixture - excepted). */
typedef HANDLE(WINAPI *get_current_process_fn)(void);
typedef BOOL(WINAPI *open_process_token_fn)(HANDLE, DWORD, HANDLE *);
typedef BOOL(WINAPI *close_handle_fn)(HANDLE);
typedef HANDLE(WINAPI *create_event_a_fn)(void *, BOOL, BOOL, LPCSTR);
typedef DWORD(WINAPI *get_env_a_fn)(LPCSTR, LPSTR, DWORD);
typedef DWORD(WINAPI *get_env_w_fn)(LPCWSTR, LPWSTR, DWORD);

static get_current_process_fn p_get_current_process;
static open_process_token_fn p_open_process_token;
static close_handle_fn p_close_handle;
static create_event_a_fn p_create_event_a;
static get_env_a_fn p_get_env_a;
static get_env_w_fn p_get_env_w;

static load_profile_a_fn p_load_a;
static load_profile_w_fn p_load_w;
static unload_profile_fn p_unload;
static get_dir_a_fn p_get_profiles_a, p_get_default_a, p_get_allusers_a;
static get_dir_w_fn p_get_profiles_w, p_get_default_w, p_get_allusers_w;
static get_user_dir_a_fn p_get_user_a;
static get_user_dir_w_fn p_get_user_w;
static create_env_fn p_create_env;
static destroy_env_fn p_destroy_env;
static expand_user_a_fn p_expand_a;
static expand_user_w_fn p_expand_w;
static refresh_policy_fn p_refresh;
static enter_policy_fn p_enter;
static leave_policy_fn p_leave;
static get_profile_type_fn p_profile_type;
static get_gpo_list_a_fn p_gpo_a;
static get_gpo_list_w_fn p_gpo_w;
static free_gpo_list_a_fn p_free_gpo_a;
static free_gpo_list_w_fn p_free_gpo_w;
static get_applied_gpo_a_fn p_applied_a;
static get_applied_gpo_w_fn p_applied_w;
static process_gpo_fn p_process_gpo;
static reg_gp_notif_fn p_reg_gp;
static unreg_gp_notif_fn p_unreg_gp;
static delete_profile_a_fn p_delete_a;
static delete_profile_w_fn p_delete_w;

static HMODULE uenv;
static HMODULE k32;

/* Whether the exports a section needs are there: a section whose call is
 * missing prints "not found" and stops. */
static int have(const char *name, void *p)
{
    if (p == NULL) {
        line("%s not found", name);
        return 0;
    }
    return 1;
}

/* One call the real machine may fault on, inside __try: the fault's code
 * and the error print instead of ending the process. */
static DWORD g_code, g_err;
#define GUARD(stmt)                                                                                                    \
    do {                                                                                                               \
        g_code = 0;                                                                                                    \
        g_err = F2KT_UNTOUCHED;                                                                                        \
        __try {                                                                                                        \
            stmt;                                                                                                      \
            g_err = GetLastError();                                                                                    \
        } __except (EXCEPTION_EXECUTE_HANDLER) {                                                                      \
            g_code = GetExceptionCode();                                                                               \
            g_err = F2KT_UNTOUCHED;                                                                                    \
        }                                                                                                              \
    } while (0)

/* A path's shape: each letter as 'a', each digit as 'd', a separator or the
 * drive colon as itself, anything else as '.'; the path never prints. */
static const char *pshape_a(const char *s)
{
    static char buf[1024];
    int i;

    if (s == NULL) {
        return "(null)";
    }
    for (i = 0; s[i] != 0 && i < (int)sizeof buf - 1; i++) {
        char c = s[i];
        if ((c >= 'a' && c <= 'z') || (c >= 'A' && c <= 'Z')) {
            buf[i] = 'a';
        } else if (c >= '0' && c <= '9') {
            buf[i] = 'd';
        } else if (c == '\\' || c == ':') {
            buf[i] = c;
        } else {
            buf[i] = '.';
        }
    }
    buf[i] = 0;
    return buf;
}

static const char *pshape_w(const WCHAR *s)
{
    static char buf[1024];
    int i;

    if (s == NULL) {
        return "(null)";
    }
    for (i = 0; s[i] != 0 && i < (int)sizeof buf - 1; i++) {
        WCHAR c = s[i];
        if (c < 0x100) {
            char ch = (char)c;
            if ((ch >= 'a' && ch <= 'z') || (ch >= 'A' && ch <= 'Z')) {
                buf[i] = 'a';
            } else if (ch >= '0' && ch <= '9') {
                buf[i] = 'd';
            } else if (ch == '\\' || ch == ':') {
                buf[i] = ch;
            } else {
                buf[i] = '.';
            }
        } else {
            buf[i] = '.';
        }
    }
    buf[i] = 0;
    return buf;
}

/* The own process token, for the probes that take one (NULL on failure). */
static HANDLE own_token(void)
{
    HANDLE tok;
    BOOL r;

    if (!have("kernel32.OpenProcessToken", (void *)p_open_process_token)
        || !have("kernel32.GetCurrentProcess", (void *)p_get_current_process)) {
        return NULL;
    }
    tok = NULL;
    arm();
    r = p_open_process_token(p_get_current_process(), TOKEN_QUERY, &tok);
    line("OpenProcessToken(own process): ret=%s err=%s token=%s", yesno(r), leif(!r), tok != NULL ? "yes" : "no");
    if (!r) {
        return NULL;
    }
    return tok;
}

/* --- sections ----------------------------------------------------------- */

static void sec_loadprofile(void)
{
    profileinfo_a pia;
    profileinfo_w piw;
    HANDLE tok;
    BOOL r;
    char user[256];
    WCHAR wuser[256];
    DWORD n;

    if (!have("LoadUserProfileA", (void *)p_load_a) || !have("LoadUserProfileW", (void *)p_load_w)
        || !have("UnloadUserProfile", (void *)p_unload)) {
        return;
    }

    tok = own_token();

    /* The own user name, only ever passed in, never printed. */
    if (have("kernel32.GetEnvironmentVariableA", (void *)p_get_env_a)) {
        n = p_get_env_a("USERNAME", user, sizeof user);
    } else {
        n = 0;
    }
    if (n == 0 || n >= sizeof user) {
        user[0] = 0;
    }
    if (have("kernel32.GetEnvironmentVariableW", (void *)p_get_env_w)) {
        n = p_get_env_w(L"USERNAME", wuser, sizeof wuser / sizeof wuser[0]);
    } else {
        n = 0;
    }
    if (n == 0 || n >= sizeof wuser / sizeof wuser[0]) {
        wuser[0] = 0;
    }

    /* The plausible call: own token, own user, no UI. */
    memset(&piw, 0, sizeof piw);
    piw.dwSize = sizeof piw;
    piw.dwFlags = PI_NOUI;
    piw.lpUserName = wuser;
    arm();
    r = p_load_w(tok, &piw);
    line("LoadUserProfileW(own token, own user): ret=%s err=%s profile=%s", yesno(r), leif(!r),
         piw.hProfile != NULL ? "yes" : "no");
    if (r && piw.hProfile != NULL) {
        arm();
        r = p_unload(tok, piw.hProfile);
        line("UnloadUserProfile(own token, loaded profile): ret=%s err=%s", yesno(r), leif(!r));
    }

    memset(&pia, 0, sizeof pia);
    pia.dwSize = sizeof pia;
    pia.dwFlags = PI_NOUI;
    pia.lpUserName = user;
    arm();
    r = p_load_a(tok, &pia);
    line("LoadUserProfileA(own token, own user): ret=%s err=%s profile=%s", yesno(r), leif(!r),
         pia.hProfile != NULL ? "yes" : "no");
    if (r && pia.hProfile != NULL) {
        arm();
        r = p_unload(tok, pia.hProfile);
        line("UnloadUserProfile(own token, loaded profile): ret=%s err=%s", yesno(r), leif(!r));
    }

    /* The refusals. */
    memset(&piw, 0, sizeof piw);
    piw.dwSize = sizeof piw;
    piw.lpUserName = wuser;
    arm();
    r = p_load_w(NULL, &piw);
    line("LoadUserProfileW(NULL token): ret=%s err=%s", yesno(r), leif(!r));
    memset(&pia, 0, sizeof pia);
    pia.dwSize = sizeof pia;
    pia.lpUserName = user;
    arm();
    r = p_load_a((HANDLE)0x1234, &pia);
    line("LoadUserProfileA(bogus token): ret=%s err=%s", yesno(r), leif(!r));
    memset(&pia, 0, sizeof pia);
    pia.dwSize = sizeof pia;
    pia.lpUserName = "F2KNoSuchUser";
    arm();
    r = p_load_a(tok, &pia);
    line("LoadUserProfileA(own token, unknown user): ret=%s err=%s", yesno(r), leif(!r));
    memset(&piw, 0, sizeof piw);
    piw.dwSize = 4;
    piw.lpUserName = wuser;
    arm();
    r = p_load_w(tok, &piw);
    line("LoadUserProfileW(dwSize=4): ret=%s err=%s", yesno(r), leif(!r));
    GUARD(r = p_load_w(tok, NULL));
    if (g_code != 0) {
        line("LoadUserProfileW(NULL info): fault=0x%08lX", g_code);
    } else {
        line("LoadUserProfileW(NULL info): ret=%s err=%s", yesno(r), leif_of(g_err, !r));
    }

    arm();
    r = p_unload(NULL, NULL);
    line("UnloadUserProfile(NULL, NULL): ret=%s err=%s", yesno(r), leif(!r));
    arm();
    r = p_unload(tok, (HANDLE)0x1234);
    line("UnloadUserProfile(own token, bogus profile): ret=%s err=%s", yesno(r), leif(!r));

    if (tok != NULL) {
        p_close_handle(tok);
    }
}

/* One no-token directory query, A: the shape on a full buffer, the refusals. */
static void probe_dir_a(const char *label, get_dir_a_fn f)
{
    char buf[MAX_PATH];
    DWORD n;
    BOOL r;

    n = MAX_PATH;
    arm();
    r = f(buf, &n);
    line("%s(buf=%d): ret=%s err=%s shape=%s", label, MAX_PATH, yesno(r), leif(!r), r ? pshape_a(buf) : "-");
    n = 0;
    arm();
    r = f(buf, &n);
    line("%s(size=0): ret=%s err=%s need-set=%s", label, yesno(r), leif(!r), yesno(n != 0));
    n = 1;
    arm();
    r = f(buf, &n);
    line("%s(size=1): ret=%s err=%s", label, yesno(r), leif(!r));
    arm();
    r = f(NULL, &n);
    line("%s(NULL buf): ret=%s err=%s", label, yesno(r), leif(!r));
    arm();
    r = f(buf, NULL);
    line("%s(NULL size): ret=%s err=%s", label, yesno(r), leif(!r));
}

static void probe_dir_w(const char *label, get_dir_w_fn f)
{
    WCHAR buf[MAX_PATH];
    DWORD n;
    BOOL r;

    n = MAX_PATH;
    arm();
    r = f(buf, &n);
    line("%s(buf=%d): ret=%s err=%s shape=%s", label, MAX_PATH, yesno(r), leif(!r), r ? pshape_w(buf) : "-");
    n = 0;
    arm();
    r = f(buf, &n);
    line("%s(size=0): ret=%s err=%s need-set=%s", label, yesno(r), leif(!r), yesno(n != 0));
    n = 1;
    arm();
    r = f(buf, &n);
    line("%s(size=1): ret=%s err=%s", label, yesno(r), leif(!r));
    arm();
    r = f(NULL, &n);
    line("%s(NULL buf): ret=%s err=%s", label, yesno(r), leif(!r));
    arm();
    r = f(buf, NULL);
    line("%s(NULL size): ret=%s err=%s", label, yesno(r), leif(!r));
}

/* One token-taking directory query, W, under each token. */
static void probe_user_dir_w(HANDLE tok, const char *label)
{
    WCHAR buf[MAX_PATH];
    DWORD n;
    BOOL r;

    n = MAX_PATH;
    arm();
    r = p_get_user_w(tok, buf, &n);
    line("GetUserProfileDirectoryW(%s): ret=%s err=%s shape=%s", label, yesno(r), leif(!r), r ? pshape_w(buf) : "-");
    n = 0;
    arm();
    r = p_get_user_w(tok, buf, &n);
    line("GetUserProfileDirectoryW(%s, size=0): ret=%s err=%s need-set=%s", label, yesno(r), leif(!r), yesno(n != 0));
    arm();
    r = p_get_user_w(tok, NULL, &n);
    line("GetUserProfileDirectoryW(%s, NULL buf): ret=%s err=%s", label, yesno(r), leif(!r));
    arm();
    r = p_get_user_w(tok, buf, NULL);
    line("GetUserProfileDirectoryW(%s, NULL size): ret=%s err=%s", label, yesno(r), leif(!r));
}

static void probe_user_dir_a(HANDLE tok, const char *label)
{
    char buf[MAX_PATH];
    DWORD n;
    BOOL r;

    n = MAX_PATH;
    arm();
    r = p_get_user_a(tok, buf, &n);
    line("GetUserProfileDirectoryA(%s): ret=%s err=%s shape=%s", label, yesno(r), leif(!r), r ? pshape_a(buf) : "-");
    n = 0;
    arm();
    r = p_get_user_a(tok, buf, &n);
    line("GetUserProfileDirectoryA(%s, size=0): ret=%s err=%s need-set=%s", label, yesno(r), leif(!r), yesno(n != 0));
    arm();
    r = p_get_user_a(tok, NULL, &n);
    line("GetUserProfileDirectoryA(%s, NULL buf): ret=%s err=%s", label, yesno(r), leif(!r));
    arm();
    r = p_get_user_a(tok, buf, NULL);
    line("GetUserProfileDirectoryA(%s, NULL size): ret=%s err=%s", label, yesno(r), leif(!r));
}

static void sec_profiledirs(void)
{
    HANDLE tok;

    if (!have("GetProfilesDirectoryA", (void *)p_get_profiles_a) || !have("GetProfilesDirectoryW", (void *)p_get_profiles_w)
        || !have("GetDefaultUserProfileDirectoryA", (void *)p_get_default_a)
        || !have("GetDefaultUserProfileDirectoryW", (void *)p_get_default_w)
        || !have("GetAllUsersProfileDirectoryA", (void *)p_get_allusers_a)
        || !have("GetAllUsersProfileDirectoryW", (void *)p_get_allusers_w)
        || !have("GetUserProfileDirectoryA", (void *)p_get_user_a)
        || !have("GetUserProfileDirectoryW", (void *)p_get_user_w)) {
        return;
    }

    probe_dir_a("GetProfilesDirectoryA", p_get_profiles_a);
    probe_dir_w("GetProfilesDirectoryW", p_get_profiles_w);
    probe_dir_a("GetDefaultUserProfileDirectoryA", p_get_default_a);
    probe_dir_w("GetDefaultUserProfileDirectoryW", p_get_default_w);
    probe_dir_a("GetAllUsersProfileDirectoryA", p_get_allusers_a);
    probe_dir_w("GetAllUsersProfileDirectoryW", p_get_allusers_w);

    tok = own_token();
    probe_user_dir_w(tok, "own token");
    probe_user_dir_w(NULL, "NULL token");
    probe_user_dir_w((HANDLE)0x1234, "bogus token");
    probe_user_dir_a(tok, "own token");
    probe_user_dir_a(NULL, "NULL token");
    probe_user_dir_a((HANDLE)0x1234, "bogus token");
    if (tok != NULL) {
        p_close_handle(tok);
    }
}

static void sec_envblock(void)
{
    LPVOID env;
    HANDLE tok;
    BOOL r;

    if (!have("CreateEnvironmentBlock", (void *)p_create_env) || !have("DestroyEnvironmentBlock", (void *)p_destroy_env)) {
        return;
    }

    tok = own_token();

    env = NULL;
    arm();
    r = p_create_env(&env, tok, FALSE);
    line("CreateEnvironmentBlock(own token, inherit=no): ret=%s err=%s block=%s", yesno(r), leif(!r),
         env != NULL ? "yes" : "no");
    if (r && env != NULL) {
        arm();
        r = p_destroy_env(env);
        line("DestroyEnvironmentBlock(created block): ret=%s err=%s", yesno(r), leif(!r));
    }

    env = NULL;
    arm();
    r = p_create_env(&env, tok, TRUE);
    line("CreateEnvironmentBlock(own token, inherit=yes): ret=%s err=%s block=%s", yesno(r), leif(!r),
         env != NULL ? "yes" : "no");
    if (r && env != NULL) {
        arm();
        r = p_destroy_env(env);
        line("DestroyEnvironmentBlock(created block): ret=%s err=%s", yesno(r), leif(!r));
    }

    env = NULL;
    arm();
    r = p_create_env(&env, NULL, FALSE);
    line("CreateEnvironmentBlock(NULL token): ret=%s err=%s block=%s", yesno(r), leif(!r), env != NULL ? "yes" : "no");
    env = NULL;
    arm();
    r = p_create_env(&env, (HANDLE)0x1234, FALSE);
    line("CreateEnvironmentBlock(bogus token): ret=%s err=%s block=%s", yesno(r), leif(!r), env != NULL ? "yes" : "no");
    GUARD(r = p_create_env(NULL, tok, FALSE));
    if (g_code != 0) {
        line("CreateEnvironmentBlock(NULL out): fault=0x%08lX", g_code);
    } else {
        line("CreateEnvironmentBlock(NULL out): ret=%s err=%s", yesno(r), leif_of(g_err, !r));
    }

    arm();
    r = p_destroy_env(NULL);
    line("DestroyEnvironmentBlock(NULL): ret=%s err=%s", yesno(r), leif(!r));
    GUARD(r = p_destroy_env((LPVOID)0x1234));
    if (g_code != 0) {
        line("DestroyEnvironmentBlock(bogus pointer): fault=0x%08lX", g_code);
    } else {
        line("DestroyEnvironmentBlock(bogus pointer): ret=%s err=%s", yesno(r), leif_of(g_err, !r));
    }

    if (tok != NULL) {
        p_close_handle(tok);
    }
}

static void sec_expanduser(void)
{
    static const WCHAR src_w[] = L"f2k-no-vars-here";
    static const WCHAR var_w[] = L"%F2K_NO_SUCH_VAR%";
    WCHAR dest_w[64];
    char src_a[] = "f2k-no-vars-here";
    char var_a[] = "%F2K_NO_SUCH_VAR%";
    char dest_a[64];
    HANDLE tok;
    DWORD r;

    if (!have("ExpandEnvironmentStringsForUserA", (void *)p_expand_a)
        || !have("ExpandEnvironmentStringsForUserW", (void *)p_expand_w)) {
        return;
    }

    tok = own_token();

    memset(dest_w, 0, sizeof dest_w);
    memset(dest_a, 0, sizeof dest_a);

    /* Fixed text: the return is the length including the terminator, and
     * the destination prints as it is. */
    arm();
    r = p_expand_w(tok, src_w, dest_w, 64);
    line("ExpandEnvironmentStringsForUserW(own token, \"f2k-no-vars-here\"): ret=%lu err=%s dest=%s", r, leif(r == 0), ws(dest_w));
    arm();
    r = p_expand_a(tok, src_a, dest_a, 64);
    line("ExpandEnvironmentStringsForUserA(own token, \"f2k-no-vars-here\"): ret=%lu err=%s dest=%s", r, leif(r == 0), dest_a);
    arm();
    r = p_expand_w(tok, var_w, dest_w, 64);
    line("ExpandEnvironmentStringsForUserW(own token, unknown %%VAR%%): ret=%lu err=%s dest=%s", r, leif(r == 0), ws(dest_w));
    arm();
    r = p_expand_a(tok, var_a, dest_a, 64);
    line("ExpandEnvironmentStringsForUserA(own token, unknown %%VAR%%): ret=%lu err=%s dest=%s", r, leif(r == 0), dest_a);

    /* A short buffer: the return is what it needs. */
    arm();
    r = p_expand_w(tok, src_w, dest_w, 2);
    line("ExpandEnvironmentStringsForUserW(size=2): ret=%lu err=%s", r, leif(r == 0));
    arm();
    r = p_expand_a(tok, src_a, dest_a, 2);
    line("ExpandEnvironmentStringsForUserA(size=2): ret=%lu err=%s", r, leif(r == 0));

    /* The refusals. */
    arm();
    r = p_expand_w(NULL, src_w, dest_w, 64);
    line("ExpandEnvironmentStringsForUserW(NULL token): ret=%lu err=%s", r, leif(r == 0));
    arm();
    r = p_expand_a((HANDLE)0x1234, src_a, dest_a, 64);
    line("ExpandEnvironmentStringsForUserA(bogus token): ret=%lu err=%s", r, leif(r == 0));
    arm();
    r = p_expand_w(tok, src_w, NULL, 64);
    line("ExpandEnvironmentStringsForUserW(NULL dest): ret=%lu err=%s", r, leif(r == 0));
    GUARD(r = p_expand_w(tok, NULL, dest_w, 64));
    if (g_code != 0) {
        line("ExpandEnvironmentStringsForUserW(NULL src): fault=0x%08lX", g_code);
    } else {
        line("ExpandEnvironmentStringsForUserW(NULL src): ret=%lu err=%s", r, leif_of(g_err, r == 0));
    }

    if (tok != NULL) {
        p_close_handle(tok);
    }
}

static void sec_policy(void)
{
    DWORD flags;
    HANDLE h;
    BOOL r;

    if (!have("GetProfileType", (void *)p_profile_type) || !have("RefreshPolicy", (void *)p_refresh)
        || !have("EnterCriticalPolicySection", (void *)p_enter) || !have("LeaveCriticalPolicySection", (void *)p_leave)) {
        return;
    }

    flags = 0xCCCCCCCC;
    arm();
    r = p_profile_type(&flags);
    line("GetProfileType: ret=%s err=%s flags-set=%s", yesno(r), leif(!r), yesno(flags != 0xCCCCCCCC));
    GUARD(r = p_profile_type(NULL));
    if (g_code != 0) {
        line("GetProfileType(NULL): fault=0x%08lX", g_code);
    } else {
        line("GetProfileType(NULL): ret=%s err=%s", yesno(r), leif_of(g_err, !r));
    }

    arm();
    r = p_refresh(TRUE);
    line("RefreshPolicy(machine): ret=%s err=%s", yesno(r), leif(!r));
    arm();
    r = p_refresh(FALSE);
    line("RefreshPolicy(user): ret=%s err=%s", yesno(r), leif(!r));

    arm();
    h = p_enter(FALSE);
    line("EnterCriticalPolicySection(user): handle=%s err=%s", yesno(h != NULL), leif(h == NULL));
    if (h != NULL) {
        arm();
        r = p_leave(h);
        line("LeaveCriticalPolicySection(that handle): ret=%s err=%s", yesno(r), leif(!r));
    }
    arm();
    h = p_enter(TRUE);
    line("EnterCriticalPolicySection(machine): handle=%s err=%s", yesno(h != NULL), leif(h == NULL));
    if (h != NULL) {
        arm();
        r = p_leave(h);
        line("LeaveCriticalPolicySection(that handle): ret=%s err=%s", yesno(r), leif(!r));
    }
    arm();
    r = p_leave(NULL);
    line("LeaveCriticalPolicySection(NULL): ret=%s err=%s", yesno(r), leif(!r));
}

static void sec_gpo(void)
{
    static const WCHAR sid_w[] = L"S-1-5-21-0-0-0-1000";
    void *list;
    HANDLE tok, ev;
    DWORD d;
    BOOL r;

    if (!have("GetGPOListA", (void *)p_gpo_a) || !have("GetGPOListW", (void *)p_gpo_w)
        || !have("FreeGPOListA", (void *)p_free_gpo_a) || !have("FreeGPOListW", (void *)p_free_gpo_w)
        || !have("GetAppliedGPOListA", (void *)p_applied_a) || !have("GetAppliedGPOListW", (void *)p_applied_w)
        || !have("ProcessGroupPolicyCompleted", (void *)p_process_gpo)
        || !have("RegisterGPNotification", (void *)p_reg_gp) || !have("UnregisterGPNotification", (void *)p_unreg_gp)
        || !have("DeleteProfileA", (void *)p_delete_a) || !have("DeleteProfileW", (void *)p_delete_w)) {
        return;
    }

    tok = own_token();

    list = NULL;
    arm();
    r = p_gpo_a(tok, NULL, NULL, NULL, 0, &list);
    line("GetGPOListA(own token, NULLs, flags=0): ret=%s err=%s list=%s", yesno(r), leif(!r), list != NULL ? "yes" : "no");
    if (r && list != NULL) {
        arm();
        r = p_free_gpo_a(list);
        line("FreeGPOListA(that list): ret=%s err=%s", yesno(r), leif(!r));
    }
    list = NULL;
    arm();
    r = p_gpo_w(tok, NULL, NULL, NULL, 0, &list);
    line("GetGPOListW(own token, NULLs, flags=0): ret=%s err=%s list=%s", yesno(r), leif(!r), list != NULL ? "yes" : "no");
    if (r && list != NULL) {
        arm();
        r = p_free_gpo_w(list);
        line("FreeGPOListW(that list): ret=%s err=%s", yesno(r), leif(!r));
    }
    list = NULL;
    arm();
    r = p_gpo_a(NULL, NULL, NULL, NULL, 0, &list);
    line("GetGPOListA(NULL token): ret=%s err=%s", yesno(r), leif(!r));
    GUARD(r = p_gpo_a(tok, NULL, NULL, NULL, 0, NULL));
    if (g_code != 0) {
        line("GetGPOListA(NULL list out): fault=0x%08lX", g_code);
    } else {
        line("GetGPOListA(NULL list out): ret=%s err=%s", yesno(r), leif_of(g_err, !r));
    }
    arm();
    r = p_free_gpo_a(NULL);
    line("FreeGPOListA(NULL): ret=%s err=%s", yesno(r), leif(!r));
    arm();
    r = p_free_gpo_w(NULL);
    line("FreeGPOListW(NULL): ret=%s err=%s", yesno(r), leif(!r));

    list = NULL;
    arm();
    d = p_applied_a(0, NULL, NULL, NULL, &list);
    line("GetAppliedGPOListA(flags=0, NULLs, list out): ret=%lu err=%s", d, leif(d != 0));
    list = NULL;
    arm();
    d = p_applied_w(0, NULL, NULL, NULL, &list);
    line("GetAppliedGPOListW(flags=0, NULLs, list out): ret=%lu err=%s", d, leif(d != 0));

    arm();
    d = p_process_gpo(NULL, NULL, 0);
    line("ProcessGroupPolicyCompleted(NULL, NULL, 0): ret=%lu err=%s", d, leif(d != 0));

    ev = NULL;
    if (have("kernel32.CreateEventA", (void *)p_create_event_a)) {
        ev = p_create_event_a(NULL, FALSE, FALSE, NULL);
    }
    arm();
    r = p_reg_gp(ev, FALSE);
    line("RegisterGPNotification(event, user): ret=%s err=%s", yesno(r), leif(!r));
    if (r && ev != NULL) {
        arm();
        r = p_unreg_gp(ev);
        line("UnregisterGPNotification(event): ret=%s err=%s", yesno(r), leif(!r));
    }
    arm();
    r = p_reg_gp(NULL, FALSE);
    line("RegisterGPNotification(NULL, user): ret=%s err=%s", yesno(r), leif(!r));
    arm();
    r = p_unreg_gp(NULL);
    line("UnregisterGPNotification(NULL): ret=%s err=%s", yesno(r), leif(!r));
    if (ev != NULL) {
        p_close_handle(ev);
    }

    arm();
    r = p_delete_a("S-1-5-21-0-0-0-1000", NULL, NULL);
    line("DeleteProfileA(bogus SID): ret=%s err=%s", yesno(r), leif(!r));
    arm();
    r = p_delete_a(NULL, NULL, NULL);
    line("DeleteProfileA(NULL SID): ret=%s err=%s", yesno(r), leif(!r));
    arm();
    r = p_delete_w(sid_w, NULL, NULL);
    line("DeleteProfileW(bogus SID): ret=%s err=%s", yesno(r), leif(!r));
    arm();
    r = p_delete_w(NULL, NULL, NULL);
    line("DeleteProfileW(NULL SID): ret=%s err=%s", yesno(r), leif(!r));

    if (tok != NULL) {
        p_close_handle(tok);
    }
}

static const section_t sections[] = {
    { "loadprofile", sec_loadprofile, F2KT_ALWAYS },
    { "profiledirs", sec_profiledirs, F2KT_ALWAYS },
    { "envblock", sec_envblock, F2KT_ALWAYS },
    { "expanduser", sec_expanduser, F2KT_ALWAYS },
    { "policy", sec_policy, F2KT_ALWAYS },
    { "gpo", sec_gpo, F2KT_ALWAYS },
    { NULL, NULL, 0 }
};

int main(int argc, char **argv)
{
    SetErrorMode(SEM_NOGPFAULTERRORBOX | SEM_FAILCRITICALERRORS);
    /* No static userenv import in this file, so the linker adds no import
     * entry and the module may not be loaded: take it as it is, loading it
     * only if it is not in yet, so every lookup below misses where F2K
     * lacks the DLL and the sections print only "not found". */
    uenv = GetModuleHandleA("userenv.dll");
    if (uenv == NULL) {
        uenv = LoadLibraryA("userenv.dll");
    }
    /* The kernel32 helpers the probes use, from kernel32 as it is loaded. */
    k32 = GetModuleHandleA("kernel32.dll");
    p_get_current_process = (get_current_process_fn)GetProcAddress(k32, "GetCurrentProcess");
    p_open_process_token = (open_process_token_fn)GetProcAddress(k32, "OpenProcessToken");
    p_close_handle = (close_handle_fn)GetProcAddress(k32, "CloseHandle");
    p_create_event_a = (create_event_a_fn)GetProcAddress(k32, "CreateEventA");
    p_get_env_a = (get_env_a_fn)GetProcAddress(k32, "GetEnvironmentVariableA");
    p_get_env_w = (get_env_w_fn)GetProcAddress(k32, "GetEnvironmentVariableW");
    p_load_a = (load_profile_a_fn)GetProcAddress(uenv, "LoadUserProfileA");
    p_load_w = (load_profile_w_fn)GetProcAddress(uenv, "LoadUserProfileW");
    p_unload = (unload_profile_fn)GetProcAddress(uenv, "UnloadUserProfile");
    p_get_profiles_a = (get_dir_a_fn)GetProcAddress(uenv, "GetProfilesDirectoryA");
    p_get_profiles_w = (get_dir_w_fn)GetProcAddress(uenv, "GetProfilesDirectoryW");
    p_get_default_a = (get_dir_a_fn)GetProcAddress(uenv, "GetDefaultUserProfileDirectoryA");
    p_get_default_w = (get_dir_w_fn)GetProcAddress(uenv, "GetDefaultUserProfileDirectoryW");
    p_get_allusers_a = (get_dir_a_fn)GetProcAddress(uenv, "GetAllUsersProfileDirectoryA");
    p_get_allusers_w = (get_dir_w_fn)GetProcAddress(uenv, "GetAllUsersProfileDirectoryW");
    p_get_user_a = (get_user_dir_a_fn)GetProcAddress(uenv, "GetUserProfileDirectoryA");
    p_get_user_w = (get_user_dir_w_fn)GetProcAddress(uenv, "GetUserProfileDirectoryW");
    p_create_env = (create_env_fn)GetProcAddress(uenv, "CreateEnvironmentBlock");
    p_destroy_env = (destroy_env_fn)GetProcAddress(uenv, "DestroyEnvironmentBlock");
    p_expand_a = (expand_user_a_fn)GetProcAddress(uenv, "ExpandEnvironmentStringsForUserA");
    p_expand_w = (expand_user_w_fn)GetProcAddress(uenv, "ExpandEnvironmentStringsForUserW");
    p_refresh = (refresh_policy_fn)GetProcAddress(uenv, "RefreshPolicy");
    p_enter = (enter_policy_fn)GetProcAddress(uenv, "EnterCriticalPolicySection");
    p_leave = (leave_policy_fn)GetProcAddress(uenv, "LeaveCriticalPolicySection");
    p_profile_type = (get_profile_type_fn)GetProcAddress(uenv, "GetProfileType");
    p_gpo_a = (get_gpo_list_a_fn)GetProcAddress(uenv, "GetGPOListA");
    p_gpo_w = (get_gpo_list_w_fn)GetProcAddress(uenv, "GetGPOListW");
    p_free_gpo_a = (free_gpo_list_a_fn)GetProcAddress(uenv, "FreeGPOListA");
    p_free_gpo_w = (free_gpo_list_w_fn)GetProcAddress(uenv, "FreeGPOListW");
    p_applied_a = (get_applied_gpo_a_fn)GetProcAddress(uenv, "GetAppliedGPOListA");
    p_applied_w = (get_applied_gpo_w_fn)GetProcAddress(uenv, "GetAppliedGPOListW");
    p_process_gpo = (process_gpo_fn)GetProcAddress(uenv, "ProcessGroupPolicyCompleted");
    p_reg_gp = (reg_gp_notif_fn)GetProcAddress(uenv, "RegisterGPNotification");
    p_unreg_gp = (unreg_gp_notif_fn)GetProcAddress(uenv, "UnregisterGPNotification");
    p_delete_a = (delete_profile_a_fn)GetProcAddress(uenv, "DeleteProfileA");
    p_delete_w = (delete_profile_w_fn)GetProcAddress(uenv, "DeleteProfileW");

    return run_sections("userenv", sections, argc, argv);
}
