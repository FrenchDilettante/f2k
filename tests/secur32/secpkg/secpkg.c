/*
 * secpkg - secur32's security-package surface: EnumerateSecurityPackagesA/W and
 * QuerySecurityPackageInfoA/W (the enumeration, the A and W lists against each other,
 * the first enumerated package's name queried back, the fixed public name NTLM, an
 * unknown name), FreeContextBuffer on the lists, the query result and NULL, and the red
 * paths (NULL arguments under __try).
 *
 * SecPkgInfoA/W are declared here with their public layout (sspi.h's SECPKG_INFOA/W:
 * fCapabilities, wVersion, wRPCID, cbMaxToken, Name, Comment). The SSPI calls return
 * the status as the return value (SEC_E_OK is 0), not through the last error; the last
 * error is still armed and printed through leif() on failure, which pins that these
 * calls leave it alone.
 *
 * Nothing machine-specific prints: the package count and the package names never print.
 * The lists print as relations (the A and W counts equal, the names pairwise equal,
 * every name and comment non-empty); the red paths print the status code, which is
 * deterministic for invalid inputs.
 *
 * Every call goes through GetProcAddress on secur32.dll (got with GetModuleHandleA, or
 * LoadLibraryA where the module is not loaded yet), so the program loads and runs where
 * secur32 or an export is missing: the section prints "not found" and stops.
 *
 * Sections (run all with no argument, or one by name):
 *
 *   enumerate  EnumerateSecurityPackagesA/W (the return, the count as a verdict, the A
 *              and W lists against each other), FreeContextBuffer on both lists and on
 *              NULL, and EnumerateSecurityPackagesA with a NULL count and a NULL list
 *              under __try
 *   query      QuerySecurityPackageInfoA/W on the first enumerated package's name (the
 *              name back) and on the fixed name NTLM (A and W against each other), on
 *              an unknown name (the status), with a NULL name under __try, and
 *              FreeContextBuffer on the query result
 *
 * Build (real Windows 2000 machine, MSVC 6; tests\build.bat secpkg):
 *   cl /nologo /MD /I .. /DF2KT_SOURCE_CRC=0x%F2KT_CRC% secpkg.c
 */

#include "../common/f2kt.h"

/* SecPkgInfoA/W, their public layout (sspi.h). */
typedef struct {
    ULONG fCapabilities;
    USHORT wVersion;
    USHORT wRPCID;
    ULONG cbMaxToken;
    char *Name;
    char *Comment;
} sec_pkg_info_a_t;

typedef struct {
    ULONG fCapabilities;
    USHORT wVersion;
    USHORT wRPCID;
    ULONG cbMaxToken;
    WCHAR *Name;
    WCHAR *Comment;
} sec_pkg_info_w_t;

/* --- the secur32 calls, through GetProcAddress ------------------------------ */

typedef LONG (WINAPI *enum_pkgs_a_fn)(ULONG *, sec_pkg_info_a_t **);
typedef LONG (WINAPI *enum_pkgs_w_fn)(ULONG *, sec_pkg_info_w_t **);
typedef LONG (WINAPI *query_pkg_a_fn)(const char *, sec_pkg_info_a_t **);
typedef LONG (WINAPI *query_pkg_w_fn)(const WCHAR *, sec_pkg_info_w_t **);
typedef LONG (WINAPI *free_ctx_fn)(void *);

static enum_pkgs_a_fn p_enum_a;
static enum_pkgs_w_fn p_enum_w;
static query_pkg_a_fn p_query_a;
static query_pkg_w_fn p_query_w;
static free_ctx_fn p_free_ctx;

/* A status as printed: hex, the SSPI convention. */
static const char *stat_hex(LONG r)
{
    static char bufs[4][16];
    static int next;
    char *b = bufs[next++ & 3];

    sprintf(b, "0x%08lX", (unsigned long)r);
    return b;
}

static int have(const char *name, void *p)
{
    if (p == NULL) {
        line("%s not found", name);
        return 0;
    }
    return 1;
}

/* An A name and a W name equal, compared unit by unit (the package names are ASCII).
 * Calls no API, so the last error stays as the call under observation left it. */
static int names_equal(const char *a, const WCHAR *w)
{
    int i = 0;

    if (a == NULL || w == NULL) {
        return 0;
    }
    while (a[i] != '\0' && w[i] != 0) {
        if ((WCHAR)(unsigned char)a[i] != w[i]) {
            return 0;
        }
        i++;
    }
    return a[i] == '\0' && w[i] == 0;
}

/* --- sections ---------------------------------------------------------------- */

static void sec_enumerate(void)
{
    ULONG count_a = 0, count_w = 0;
    sec_pkg_info_a_t *pkgs_a = NULL;
    sec_pkg_info_w_t *pkgs_w = NULL;
    LONG r, r_w;
    ULONG i;
    int all_names, all_comments, pairwise;

    if (!have("EnumerateSecurityPackagesA", (void *)p_enum_a) ||
        !have("EnumerateSecurityPackagesW", (void *)p_enum_w) ||
        !have("FreeContextBuffer", (void *)p_free_ctx)) {
        return;
    }

    arm();
    r = p_enum_a(&count_a, &pkgs_a);
    line("EnumerateSecurityPackagesA: ret=%s err=%s count>0: %s",
         stat_hex(r), leif(r != 0), yesno(count_a > 0));

    arm();
    r_w = p_enum_w(&count_w, &pkgs_w);
    line("EnumerateSecurityPackagesW: ret=%s err=%s count==A: %s",
         stat_hex(r_w), leif(r_w != 0), yesno(count_w == count_a));

    /* The lists as relations, never as values: every name and comment non-empty, the
     * A and W names pairwise equal. */
    all_names = 0;
    all_comments = 0;
    pairwise = 0;
    if (r == 0 && pkgs_a != NULL && count_a > 0) {
        all_names = 1;
        all_comments = 1;
        for (i = 0; i < count_a; i++) {
            if (pkgs_a[i].Name == NULL || pkgs_a[i].Name[0] == '\0') {
                all_names = 0;
            }
            if (pkgs_a[i].Comment == NULL || pkgs_a[i].Comment[0] == '\0') {
                all_comments = 0;
            }
        }
    }
    line("every entry name non-empty (A): %s", yesno(all_names));
    line("every entry comment non-empty (A): %s", yesno(all_comments));

    if (r == 0 && r_w == 0 && pkgs_a != NULL && pkgs_w != NULL &&
        count_a > 0 && count_a == count_w) {
        pairwise = 1;
        for (i = 0; i < count_a; i++) {
            if (!names_equal(pkgs_a[i].Name, pkgs_w[i].Name)) {
                pairwise = 0;
            }
        }
    }
    line("A and W entry names pairwise equal: %s", yesno(pairwise));

    if (pkgs_a != NULL) {
        arm();
        r = p_free_ctx(pkgs_a);
        line("FreeContextBuffer(A list): ret=%s err=%s", stat_hex(r), leif(r != 0));
    } else {
        line("FreeContextBuffer(A list): skipped (no list)");
    }
    if (pkgs_w != NULL) {
        arm();
        r = p_free_ctx(pkgs_w);
        line("FreeContextBuffer(W list): ret=%s err=%s", stat_hex(r), leif(r != 0));
    } else {
        line("FreeContextBuffer(W list): skipped (no list)");
    }

    arm();
    r = p_free_ctx(NULL);
    line("FreeContextBuffer(NULL): ret=%s err=%s", stat_hex(r), leif(r != 0));

    /* Red paths: NULL arguments, under __try (a fault prints "fault"). */
    pkgs_a = NULL;
    __try {
        arm();
        r = p_enum_a(NULL, &pkgs_a);
        line("EnumerateSecurityPackagesA(NULL count): no fault ret=%s err=%s",
             stat_hex(r), leif(r != 0));
    } __except (EXCEPTION_EXECUTE_HANDLER) {
        line("EnumerateSecurityPackagesA(NULL count): fault");
    }
    count_a = 0;
    __try {
        arm();
        r = p_enum_a(&count_a, NULL);
        line("EnumerateSecurityPackagesA(NULL list): no fault ret=%s err=%s",
             stat_hex(r), leif(r != 0));
    } __except (EXCEPTION_EXECUTE_HANDLER) {
        line("EnumerateSecurityPackagesA(NULL list): fault");
    }
}

static void sec_query(void)
{
    ULONG count = 0;
    sec_pkg_info_a_t *pkgs = NULL;
    sec_pkg_info_a_t *info_a = NULL;
    sec_pkg_info_w_t *info_w = NULL;
    LONG r, r_a, r_w;

    if (!have("EnumerateSecurityPackagesA", (void *)p_enum_a) ||
        !have("QuerySecurityPackageInfoA", (void *)p_query_a) ||
        !have("QuerySecurityPackageInfoW", (void *)p_query_w) ||
        !have("FreeContextBuffer", (void *)p_free_ctx)) {
        return;
    }

    /* The first enumerated package's name, queried back: a relation, not a value. */
    arm();
    r = p_enum_a(&count, &pkgs);
    line("EnumerateSecurityPackagesA (for entry 0): ret=%s err=%s count>0: %s",
         stat_hex(r), leif(r != 0), yesno(count > 0));
    if (r == 0 && count > 0 && pkgs != NULL && pkgs[0].Name != NULL) {
        arm();
        r = p_query_a(pkgs[0].Name, &info_a);
        line("QuerySecurityPackageInfoA(entry 0 name): ret=%s err=%s name==entry 0: %s",
             stat_hex(r), leif(r != 0),
             yesno(r == 0 && info_a != NULL && info_a->Name != NULL &&
                   strcmp(info_a->Name, pkgs[0].Name) == 0));
        if (info_a != NULL) {
            arm();
            r = p_free_ctx(info_a);
            line("FreeContextBuffer(query result): ret=%s err=%s",
                 stat_hex(r), leif(r != 0));
        } else {
            line("FreeContextBuffer(query result): skipped (no result)");
        }
    } else {
        line("QuerySecurityPackageInfoA(entry 0 name): skipped (no entry 0)");
        line("FreeContextBuffer(query result): skipped (no entry 0)");
    }
    if (pkgs != NULL) {
        p_free_ctx(pkgs);
    }

    /* The fixed public name NTLM, A and W against each other. */
    info_a = NULL;
    arm();
    r_a = p_query_a("NTLM", &info_a);
    line("QuerySecurityPackageInfoA(NTLM): ret=%s err=%s ok: %s",
         stat_hex(r_a), leif(r_a != 0), yesno(r_a == 0));
    if (info_a != NULL) {
        p_free_ctx(info_a);
    }
    info_w = NULL;
    arm();
    r_w = p_query_w(L"NTLM", &info_w);
    line("QuerySecurityPackageInfoW(NTLM): ret=%s err=%s ret==A: %s",
         stat_hex(r_w), leif(r_w != 0), yesno(r_w == r_a));
    if (info_w != NULL) {
        p_free_ctx(info_w);
    }

    /* Red path: an unknown package name (the status is deterministic for it). */
    info_a = NULL;
    __try {
        arm();
        r = p_query_a("F2KNoSuchPackage", &info_a);
        line("QuerySecurityPackageInfoA(unknown name): no fault ret=%s err=%s",
             stat_hex(r), leif(r != 0));
    } __except (EXCEPTION_EXECUTE_HANDLER) {
        line("QuerySecurityPackageInfoA(unknown name): fault");
    }

    /* Red path: a NULL name, under __try. */
    info_a = NULL;
    __try {
        arm();
        r = p_query_a(NULL, &info_a);
        line("QuerySecurityPackageInfoA(NULL name): no fault ret=%s err=%s",
             stat_hex(r), leif(r != 0));
    } __except (EXCEPTION_EXECUTE_HANDLER) {
        line("QuerySecurityPackageInfoA(NULL name): fault");
    }
}

/* --- main -------------------------------------------------------------------- */

static const section_t sections[] = {
    { "enumerate", sec_enumerate, F2KT_ALWAYS },
    { "query", sec_query, F2KT_ALWAYS },
    { NULL, NULL, 0 }
};

int main(int argc, char **argv)
{
    HMODULE sec;

    SetErrorMode(SEM_NOGPFAULTERRORBOX | SEM_FAILCRITICALERRORS);
    sec = GetModuleHandleA("secur32.dll");
    if (sec == NULL) {
        sec = LoadLibraryA("secur32.dll");
    }
    if (sec != NULL) {
        p_enum_a = (enum_pkgs_a_fn)GetProcAddress(sec, "EnumerateSecurityPackagesA");
        p_enum_w = (enum_pkgs_w_fn)GetProcAddress(sec, "EnumerateSecurityPackagesW");
        p_query_a = (query_pkg_a_fn)GetProcAddress(sec, "QuerySecurityPackageInfoA");
        p_query_w = (query_pkg_w_fn)GetProcAddress(sec, "QuerySecurityPackageInfoW");
        p_free_ctx = (free_ctx_fn)GetProcAddress(sec, "FreeContextBuffer");
    }
    return run_sections("secpkg", sections, argc, argv);
}
