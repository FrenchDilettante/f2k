/*
 * shexec - shell32's launch path: ShellExecuteA/W and ShellExecuteExA/W
 * (the hInstApp contract: above 32 on success, the SE_ERR_* value 32 or
 * below on failure), FindExecutableA/W and DoEnvironmentSubstA/W.
 *
 * shell32.dll is loaded with LoadLibraryA first (a fresh console process does
 * not have it loaded), then every shell32 export is resolved through GetProcAddress: a missing one
 * prints "<Name>: absent" and its section goes on without it, so the
 * fixture still runs where F2K lacks the export (the red path stays
 * testable).
 *
 * The fixture creates its own state in a SCRATCH directory beside itself:
 * KID.EXE (a copy of this program, launched with the "kid" section), and
 * NOASSOC.F2KZZ, a text file whose extension nothing associates. No
 * absolute path, handle, process id or hInstApp value is printed: paths
 * print as their leaf, hInstApp only as its above-32-or-the-error class
 * (the exact success value is shell-internal, not part of the contract).
 *
 * Sections (run all with no argument, or one by name):
 *
 *   open      ShellExecuteA/W with the default and the "open" verb on
 *             KID.EXE: the return's class and error
 *   missing   the same on a nonexistent file (SE_ERR_FNF)
 *   noassoc   the same on NOASSOC.F2KZZ (SE_ERR_NOASSOC)
 *   verb      the "open", "print" and a bogus verb on KID.EXE
 *   seemask   ShellExecuteExA/W: a failure carries the SE_ERR_* in
 *             hInstApp, a success is above 32, SEE_MASK_NOCLOSEPROCESS's
 *             hProcess, a zero cbSize refused
 *   dir       lpDirectory handling: a relative lpFile against SCRATCH
 *   find      FindExecutableA/W on KID.EXE (result leaf), the missing
 *             file and the noassoc file
 *   envsubst  DoEnvironmentSubstA/W with a variable the fixture sets itself,
 *             an undefined one left as-is, a too-small buffer
 *   kid       named-only: the one line the launched KID.EXE prints
 *
 * Build (real Windows 2000 machine, MSVC 6; tests\build.bat shexec):
 *   cl /nologo /I .. /DF2KT_SOURCE_CRC=0x%F2KT_CRC% shexec.c
 */

#include "../common/f2kt.h"

/* shellapi.h constants, named with a trailing underscore so neither the
 * MSVC 6 headers nor the host syntax check's stub can clash with them. */
#define SE_ERR_FNF_ 2
#define SE_ERR_PNF_ 3
#define SE_ERR_ACCESSDENIED_ 5
#define SE_ERR_OOM_ 8
#define SE_ERR_NOASSOC_ 31
#define SE_ERR_DLLNOTFOUND_ 32
#define SEE_MASK_INVOKEIDLIST_ 0x00000008UL
#define SEE_MASK_NOCLOSEPROCESS_ 0x00000040UL
#define SEE_MASK_NO_UI_ 0x00000400UL
#define SEE_MASK_FORCENOIDLIST_ 0x00002000UL
#define SEE_MASK_FLAG_DDEWAIT_ 0x00010000UL
#define SW_HIDE_ 0

/* SHELLEXECUTEINFOA/W's layout, declared here so no SDK shell header is
 * needed. */
typedef struct {
    DWORD cbSize;
    ULONG fMask;
    HWND hwnd;
    LPCSTR lpVerb;
    LPCSTR lpFile;
    LPCSTR lpParameters;
    LPCSTR lpDirectory;
    int nShow;
    HINSTANCE hInstApp;
    void *lpIDList;
    LPCSTR lpClass;
    void *hkeyClass;
    DWORD dwHotKey;
    HANDLE hMonitor;
    HANDLE hProcess;
} sei_a_t;

typedef struct {
    DWORD cbSize;
    ULONG fMask;
    HWND hwnd;
    LPCWSTR lpVerb;
    LPCWSTR lpFile;
    LPCWSTR lpParameters;
    LPCWSTR lpDirectory;
    int nShow;
    HINSTANCE hInstApp;
    void *lpIDList;
    LPCWSTR lpClass;
    void *hkeyClass;
    DWORD dwHotKey;
    HANDLE hMonitor;
    HANDLE hProcess;
} sei_w_t;

typedef HINSTANCE (WINAPI *shell_execute_a_t)(HWND, LPCSTR, LPCSTR, LPCSTR, LPCSTR, int);
typedef HINSTANCE (WINAPI *shell_execute_w_t)(HWND, LPCWSTR, LPCWSTR, LPCWSTR, LPCWSTR, int);
typedef BOOL (WINAPI *shell_execute_ex_a_t)(sei_a_t *);
typedef BOOL (WINAPI *shell_execute_ex_w_t)(sei_w_t *);
typedef HINSTANCE (WINAPI *find_executable_a_t)(LPCSTR, LPCSTR, LPSTR);
typedef HINSTANCE (WINAPI *find_executable_w_t)(LPCWSTR, LPCWSTR, LPWSTR);
typedef DWORD (WINAPI *env_subst_a_t)(LPSTR, UINT);
typedef DWORD (WINAPI *env_subst_w_t)(LPWSTR, UINT);

static shell_execute_a_t se_a;
static shell_execute_w_t se_w;
static shell_execute_ex_a_t see_a;
static shell_execute_ex_w_t see_w;
static find_executable_a_t fe_a;
static find_executable_w_t fe_w;
static env_subst_a_t es_a;
static env_subst_w_t es_w;

/* The fixture's SCRATCH directory (with trailing backslash) and the files
 * in it, absolute on the machine but printed only as leaves. */
static char base[MAX_PATH];
static WCHAR wbase[MAX_PATH];
static char kid[MAX_PATH];
static WCHAR wkid[MAX_PATH];
static char nope[MAX_PATH];
static char noassoc[MAX_PATH];

/* shell32's export, or NULL (printed as absent). */
/* shell32.dll, loaded once in main: a fresh console process does not have
 * it loaded, so GetModuleHandleA alone can return NULL there. */
static HMODULE shell32_mod;

static FARPROC resolve(const char *name)
{
    FARPROC p = GetProcAddress(shell32_mod, name);

    if (p == NULL) {
        line("%s: absent", name);
    }
    return p;
}

/* char to wide, into a fixed buffer. */
static void wat(const char *s, WCHAR *w)
{
    MultiByteToWideChar(CP_ACP, 0, s, -1, w, MAX_PATH);
}

/* The final path component of `path`, into `out`. */
static const char *leaf(const char *path, char *out, int size)
{
    const char *b = path;
    const char *p;
    int n = 0;

    for (p = path; *p != 0; p++) {
        if (*p == '\\' || *p == '/' || *p == ':') {
            b = p + 1;
        }
    }
    while (*b != 0 && n < size - 1) {
        out[n++] = *b++;
    }
    out[n] = 0;
    return out;
}

/* The final path component of a wide path. */
static const char *wleaf(const WCHAR *path)
{
    static char out[64];
    const WCHAR *b = path;
    const WCHAR *p;
    int n = 0;

    for (p = path; *p != 0; p++) {
        if (*p == L'\\' || *p == L'/' || *p == L':') {
            b = p + 1;
        }
    }
    while (*b != 0 && n < (int)sizeof out - 1) {
        out[n++] = (char)*b++;
    }
    out[n] = 0;
    return out;
}

/* An hInstApp-style return as its contract class: "ok" above 32, the
 * SE_ERR_* number at 32 or below. */
static const char *hinst_class(unsigned long r)
{
    static char buf[16];

    if (r > 32) {
        return "ok";
    }
    sprintf(buf, "%lu", r);
    return buf;
}

static void write_file(const char *path, const char *text)
{
    HANDLE h = CreateFileA(path, GENERIC_WRITE, 0, NULL, CREATE_ALWAYS, FILE_ATTRIBUTE_NORMAL, NULL);
    DWORD put;

    if (h != INVALID_HANDLE_VALUE) {
        WriteFile(h, text, strlen(text), &put, NULL);
        CloseHandle(h);
    }
}

/* The fixture's own state: SCRATCH\KID.EXE (this program), SCRATCH\NOTE.TXT,
 * SCRATCH\NOASSOC.F2KZZ, and the path of a file that does not exist. */
static void init_scratch(void)
{
    char own[MAX_PATH];
    char *p;

    GetModuleFileNameA(NULL, own, sizeof own);
    GetModuleFileNameA(NULL, base, sizeof base);
    p = strrchr(base, '\\');
    if (p != NULL) {
        p[1] = 0;
    } else {
        base[0] = 0;
    }
    strcat(base, "SCRATCH\\");
    CreateDirectoryA(base, NULL);
    wat(base, wbase);

    strcpy(kid, base);
    strcat(kid, "KID.EXE");
    CopyFileA(own, kid, FALSE);
    wat(kid, wkid);

    strcpy(nope, base);
    strcat(nope, "NOPE.EXE");
    strcpy(noassoc, base);
    strcat(noassoc, "NOASSOC.F2KZZ");
    write_file(noassoc, "nothing associates .f2kzz\r\n");
    {
        char note[MAX_PATH];

        strcpy(note, base);
        strcat(note, "NOTE.TXT");
        write_file(note, "a note\r\n");
    }
}

/* --- open ---------------------------------------------------------- */

static void sec_open(void)
{
    unsigned long r;

    if (se_a == NULL || se_w == NULL) {
        return;
    }
    arm();
    r = (unsigned long)se_a(NULL, NULL, kid, "kid", NULL, SW_HIDE_);
    line("ShellExecuteA default verb KID.EXE: class=%s err=%s", hinst_class(r), leif(r <= 32));
    arm();
    r = (unsigned long)se_w(NULL, NULL, wkid, L"kid", NULL, SW_HIDE_);
    line("ShellExecuteW default verb KID.EXE: class=%s err=%s", hinst_class(r), leif(r <= 32));
    arm();
    r = (unsigned long)se_a(NULL, "open", kid, "kid", NULL, SW_HIDE_);
    line("ShellExecuteA open verb KID.EXE: class=%s err=%s", hinst_class(r), leif(r <= 32));
}

/* --- missing -------------------------------------------------------- */

static void sec_missing(void)
{
    unsigned long r;

    if (se_a == NULL || se_w == NULL) {
        return;
    }
    arm();
    r = (unsigned long)se_a(NULL, NULL, nope, NULL, NULL, SW_HIDE_);
    line("ShellExecuteA nonexistent: class=%s err=%s", hinst_class(r), leif(r <= 32));
    {
        WCHAR wnope[MAX_PATH];

        wat(nope, wnope);
        arm();
        r = (unsigned long)se_w(NULL, NULL, wnope, NULL, NULL, SW_HIDE_);
        line("ShellExecuteW nonexistent: class=%s err=%s", hinst_class(r), leif(r <= 32));
    }
}

/* --- noassoc -------------------------------------------------------- */

static void sec_noassoc(void)
{
    unsigned long r;

    if (se_a == NULL || se_w == NULL) {
        return;
    }
    arm();
    r = (unsigned long)se_a(NULL, NULL, noassoc, NULL, NULL, SW_HIDE_);
    line("ShellExecuteA unassociated extension: class=%s err=%s", hinst_class(r), leif(r <= 32));
    {
        WCHAR wnoassoc[MAX_PATH];

        wat(noassoc, wnoassoc);
        arm();
        r = (unsigned long)se_w(NULL, NULL, wnoassoc, NULL, NULL, SW_HIDE_);
        line("ShellExecuteW unassociated extension: class=%s err=%s", hinst_class(r), leif(r <= 32));
    }
}

/* --- verb ----------------------------------------------------------- */

static void sec_verb(void)
{
    static const char *verbs[] = { "open", "print", "bogusverb" };
    unsigned long r;
    int i;

    if (se_a == NULL) {
        return;
    }
    for (i = 0; i < 3; i++) {
        arm();
        r = (unsigned long)se_a(NULL, verbs[i], kid, "kid", NULL, SW_HIDE_);
        line("ShellExecuteA verb=%s: class=%s err=%s", verbs[i], hinst_class(r), leif(r <= 32));
    }
}

/* --- seemask -------------------------------------------------------- */

static void sec_seemask(void)
{
    sei_a_t sei;
    sei_w_t seiw;
    BOOL r;
    unsigned long hr;

    if (see_a == NULL || see_w == NULL) {
        return;
    }

    ZeroMemory(&sei, sizeof sei);
    sei.cbSize = sizeof sei;
    sei.fMask = SEE_MASK_NO_UI_;
    sei.lpFile = nope;
    sei.nShow = SW_HIDE_;
    arm();
    r = see_a(&sei);
    hr = (unsigned long)sei.hInstApp;
    line("ShellExecuteExA missing NO_UI: ret=%s hInstApp=%s err=%s", yesno(r), hinst_class(hr), leif(!r));

    ZeroMemory(&sei, sizeof sei);
    sei.cbSize = sizeof sei;
    sei.fMask = SEE_MASK_NO_UI_ | SEE_MASK_NOCLOSEPROCESS_;
    sei.lpFile = kid;
    sei.lpParameters = "kid";
    sei.nShow = SW_HIDE_;
    arm();
    r = see_a(&sei);
    hr = (unsigned long)sei.hInstApp;
    line("ShellExecuteExA KID.EXE NOCLOSEPROCESS: ret=%s hInstApp=%s hProcess=%s err=%s",
         yesno(r), hinst_class(hr), yesno(sei.hProcess != NULL), leif(!r));
    if (sei.hProcess != NULL) {
        CloseHandle(sei.hProcess);
    }

    ZeroMemory(&sei, sizeof sei);
    sei.cbSize = 0;
    sei.fMask = SEE_MASK_NO_UI_;
    sei.lpFile = kid;
    arm();
    r = see_a(&sei);
    hr = (unsigned long)sei.hInstApp;
    line("ShellExecuteExA cbSize=0: ret=%s hInstApp=%s err=%s", yesno(r), hinst_class(hr), leif(!r));

    {
        WCHAR wnope[MAX_PATH];

        wat(nope, wnope);
        ZeroMemory(&seiw, sizeof seiw);
        seiw.cbSize = sizeof seiw;
        seiw.fMask = SEE_MASK_NO_UI_;
        seiw.lpFile = wnope;
        seiw.nShow = SW_HIDE_;
        arm();
        r = see_w(&seiw);
        hr = (unsigned long)seiw.hInstApp;
        line("ShellExecuteExW missing NO_UI: ret=%s hInstApp=%s err=%s", yesno(r), hinst_class(hr), leif(!r));
    }
}

/* --- dir ------------------------------------------------------------ */

static void sec_dir(void)
{
    sei_a_t sei;
    BOOL r;
    unsigned long hr;

    if (se_a == NULL || see_a == NULL) {
        return;
    }
    arm();
    hr = (unsigned long)se_a(NULL, NULL, "KID.EXE", "kid", base, SW_HIDE_);
    line("ShellExecuteA relative file, lpDirectory=SCRATCH: class=%s err=%s", hinst_class(hr), leif(hr <= 32));

    ZeroMemory(&sei, sizeof sei);
    sei.cbSize = sizeof sei;
    sei.fMask = SEE_MASK_NO_UI_;
    sei.lpFile = "KID.EXE";
    sei.lpParameters = "kid";
    sei.lpDirectory = base;
    sei.nShow = SW_HIDE_;
    arm();
    r = see_a(&sei);
    hr = (unsigned long)sei.hInstApp;
    line("ShellExecuteExA lpDirectory=SCRATCH: ret=%s hInstApp=%s err=%s", yesno(r), hinst_class(hr), leif(!r));
}

/* --- find ----------------------------------------------------------- */

static void sec_find(void)
{
    char res[MAX_PATH];
    WCHAR wres[MAX_PATH];
    char lf[64];
    unsigned long r;

    if (fe_a == NULL || fe_w == NULL) {
        return;
    }
    res[0] = 0;
    arm();
    r = (unsigned long)fe_a(kid, NULL, res);
    line("FindExecutableA KID.EXE: class=%s leaf=%s err=%s", hinst_class(r), leaf(res, lf, sizeof lf), leif(r <= 32));

    res[0] = 0;
    arm();
    r = (unsigned long)fe_a(nope, NULL, res);
    line("FindExecutableA nonexistent: class=%s err=%s", hinst_class(r), leif(r <= 32));

    res[0] = 0;
    arm();
    r = (unsigned long)fe_a(noassoc, NULL, res);
    line("FindExecutableA unassociated extension: class=%s err=%s", hinst_class(r), leif(r <= 32));

    wres[0] = 0;
    arm();
    r = (unsigned long)fe_w(wkid, NULL, wres);
    line("FindExecutableW KID.EXE: class=%s leaf=%s err=%s", hinst_class(r), wleaf(wres), leif(r <= 32));
}

/* --- envsubst ------------------------------------------------------- */

static void sec_envsubst(void)
{
    char buf[256];
    char small[4];
    WCHAR wbuf[256];
    DWORD n;

    if (es_a == NULL || es_w == NULL) {
        return;
    }
    SetEnvironmentVariableA("F2KT_V", "xyz");
    strcpy(buf, "a=%F2KT_V%;b=%F2KT_NOPE%;");
    arm();
    n = es_a(buf, sizeof buf);
    line("DoEnvironmentSubstA defined+undefined: ret=%lu out=%s err=%s", n, buf, leif(n == 0));

    strcpy(small, "%F2KT_V%");
    arm();
    n = es_a(small, sizeof small);
    line("DoEnvironmentSubstA small buffer: ret=%lu err=%s", n, leif(n == 0));

    wat("a=%F2KT_V%;b=%F2KT_NOPE%;", wbuf);
    arm();
    n = es_w(wbuf, sizeof wbuf / sizeof wbuf[0]);
    line("DoEnvironmentSubstW defined+undefined: ret=%lu out=%s err=%s", n, wsn(wbuf, -1), leif(n == 0));
}

/* --- kid ------------------------------------------------------------ */

static void sec_kid(void)
{
    line("kid: launched");
}

static const section_t sections[] = {
    { "open", sec_open, F2KT_ALWAYS },
    { "missing", sec_missing, F2KT_ALWAYS },
    { "noassoc", sec_noassoc, F2KT_ALWAYS },
    { "verb", sec_verb, F2KT_ALWAYS },
    { "seemask", sec_seemask, F2KT_ALWAYS },
    { "dir", sec_dir, F2KT_ALWAYS },
    { "find", sec_find, F2KT_ALWAYS },
    { "envsubst", sec_envsubst, F2KT_ALWAYS },
    { "kid", sec_kid, F2KT_NAMED },
    { NULL, NULL, 0 }
};

int main(int argc, char **argv)
{
    shell32_mod = GetModuleHandleA("shell32.dll");
    if (shell32_mod == NULL) {
        shell32_mod = LoadLibraryA("shell32.dll");
    }
    se_a = (shell_execute_a_t)resolve("ShellExecuteA");
    se_w = (shell_execute_w_t)resolve("ShellExecuteW");
    see_a = (shell_execute_ex_a_t)resolve("ShellExecuteExA");
    see_w = (shell_execute_ex_w_t)resolve("ShellExecuteExW");
    fe_a = (find_executable_a_t)resolve("FindExecutableA");
    fe_w = (find_executable_w_t)resolve("FindExecutableW");
    es_a = (env_subst_a_t)resolve("DoEnvironmentSubstA");
    es_w = (env_subst_w_t)resolve("DoEnvironmentSubstW");
    init_scratch();
    return run_sections("shexec", sections, argc, argv);
}
