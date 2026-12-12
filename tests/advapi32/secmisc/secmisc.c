/*
 * secmisc - the advapi32 security exports no other advapi32 fixture pins:
 * the LUID and SID queries (AllocateLocallyUniqueId, GetSidLengthRequired,
 * GetSidSubAuthorityCount, GetSidSubAuthority, GetSidIdentifierAuthority),
 * the string SID conversions (ConvertStringSidToSidA/W), the explicit-
 * access builders and queries (BuildExplicitAccessWithNameA/W,
 * GetExplicitEntriesFromAclA/W, SetEntriesInAclA/W), the ACL information
 * calls (GetAclInformation, SetAclInformation), the multiple-trustee
 * queries (GetMultipleTrusteeA/W, GetMultipleTrusteeOperationA/W), the
 * impersonation calls (RevertToSelf, ImpersonateAnonymousToken,
 * ImpersonateLoggedOnUser, ImpersonateNamedPipeClient) and the extended
 * object security calls (GetSecurityInfoExA/W, SetSecurityInfoExA/W, on a
 * temp file the fixture creates in its own directory, secmisc.tmp).
 *
 * Every advapi32 call goes through GetProcAddress on LoadLibraryA
 * ("advapi32.dll"), so the program loads where advapi32 lacks an export and
 * the section prints "not found" instead. The SIDs and ACLs are built by
 * hand where a section needs one (the layouts are public), so every export
 * is pinned by the one section that calls it. Every call under observation
 * is armed with the last-error sentinel first; a call the real machine
 * may fault on is inside __try (GUARD below), so the fault's code prints
 * instead of ending the process.
 *
 * Output is machine-stable: only well-known SIDs (authority {0,0,0,0,0,1}
 * or {0,0,0,0,0,5} with the built-in sub-authorities) are built and printed,
 * in their string form; a LUID prints only as zero/nonzero and as equal to
 * or different from another; a file's owner and group print as present,
 * never as SIDs.
 *
 * Sections (run all with no argument, or one by name):
 *
 *   luid     AllocateLocallyUniqueId (green, two calls compared, NULL red)
 *   sidq     GetSidLengthRequired, GetSidSubAuthorityCount,
 *            GetSidSubAuthority (green over well-known SIDs, a past-the-end
 *            index and NULL inside GUARD), GetSidIdentifierAuthority
 *   strsid   ConvertStringSidToSidA/W (green on well-known SID strings,
 *            red on a malformed string and on NULL)
 *   expacl   BuildExplicitAccessWithNameA/W (green, NULL name red) and
 *            GetExplicitEntriesFromAclA/W over a hand-built two-entry ACL
 *            (green, NULL ACL and NULL list red)
 *   setacl   SetEntriesInAclA/W (green building a new ACL from one entry,
 *            read back through GetAclInformation; NULL new-ACL and NULL
 *            entries red)
 *   aclinfo  GetAclInformation's revision and size classes, an unknown
 *            class red; SetAclInformation setting the revision, an
 *            unknown class and a NULL ACL red
 *   mtrustee GetMultipleTrusteeA/W and GetMultipleTrusteeOperationA/W over
 *            a hand-built multiple trustee and a simple one, NULL red
 *   impers   RevertToSelf, ImpersonateAnonymousToken and
 *            ImpersonateLoggedOnUser on the process token (green, NULL
 *            red), ImpersonateNamedPipeClient on a connected named pipe
 *            (green) and on a file handle (red)
 *   secex    GetSecurityInfoExA/W and SetSecurityInfoExA/W on the temp
 *            file's handle (green owner/group/DACL, bad object type and a
 *            closed handle red)
 *
 * Build (real Windows 2000 machine, MSVC 6; tests\build.bat secmisc):
 *   cl /nologo /MD /I .. /DF2KT_SOURCE_CRC=0x%F2KT_CRC% secmisc.c advapi32.lib
 */

#include "../common/f2kt.h"

/* --- public enum and constant values the sections use ------------------ */

/* ACCESS_MODE (winnt.h's values). */
#define AM_NOT_USED 0
#define AM_GRANT 1
#define AM_SET 2
#define AM_DENY 3
/* Inheritance flags. */
#define INH_NONE 0
#define INH_OBJECTS 3
/* TRUSTEE_FORM and TRUSTEE_TYPE (winnt.h's values). */
#define TF_SID 0
#define TF_NAME 1
#define TT_UNKNOWN 0
#define TT_USER 1
#define TT_WELL_KNOWN_GROUP 5
/* MULTIPLE_TRUSTEE_OPERATION. */
#define MTO_NONE 0
#define MTO_IMPERSONATE 1
/* The ACL information classes (public values) and their structures. */
#define ACL_REV_INFO 1
#define ACL_SIZE_INFO 2
typedef struct {
    ULONG AclRevision;
} acl_rev_info_t;
typedef struct {
    ULONG AceCount;
    ULONG AclBytesInUse;
    ULONG AclBytesFree;
} acl_size_info_t;
/* SECURITY_INFORMATION bits and the object types (public values). */
#define SI_OWNER 0x00000001
#define SI_GROUP 0x00000002
#define SI_DACL 0x00000004
#define SE_FILE_OBJECT_T 1
/* The temp file, created in the fixture's own directory and deleted at
 * each section's end. */
static const char tmp_name[] = "secmisc.tmp";

/* --- the trustee and explicit-access layouts, declared here ------------ */
/* The trustee structure (the layout is public; the union is one pointer
 * here: the name, the SID, or the objects pointer, by the form). */
typedef struct f2kt_trustee {
    struct f2kt_trustee *pMultipleTrustee;
    int MultipleTrusteeOperation;
    int TrusteeForm;
    int TrusteeType;
    void *ptstrName;
} f2kt_trustee_t;

/* An explicit access entry (the layout is public). */
typedef struct {
    DWORD grfAccessPermissions;
    int grfAccessMode;
    DWORD grfInheritance;
    f2kt_trustee_t Trustee;
} f2kt_explicit_access_t;

/* --- the advapi32 calls, through GetProcAddress -------------------------- */

typedef BOOL (WINAPI *alloc_luid_fn)(PLUID);
typedef DWORD (WINAPI *sid_len_req_fn)(DWORD);
typedef PUCHAR (WINAPI *sid_sub_count_fn)(PSID);
typedef PULONG (WINAPI *sid_sub_fn)(PSID, DWORD);
typedef void *(WINAPI *sid_id_auth_fn)(PSID);
typedef BOOL (WINAPI *cs2s_a_fn)(LPCSTR, PSID *);
typedef BOOL (WINAPI *cs2s_w_fn)(LPCWSTR, PSID *);
typedef DWORD (WINAPI *bea_a_fn)(f2kt_explicit_access_t *, LPSTR, DWORD, int, DWORD);
typedef DWORD (WINAPI *bea_w_fn)(f2kt_explicit_access_t *, LPWSTR, DWORD, int, DWORD);
typedef DWORD (WINAPI *geea_a_fn)(PACL, PULONG, f2kt_explicit_access_t *);
typedef DWORD (WINAPI *geea_w_fn)(PACL, PULONG, f2kt_explicit_access_t *);
typedef DWORD (WINAPI *seia_a_fn)(ULONG, f2kt_explicit_access_t *, PACL, PACL *);
typedef DWORD (WINAPI *seia_w_fn)(ULONG, f2kt_explicit_access_t *, PACL, PACL *);
typedef BOOL (WINAPI *acl_info_fn)(PACL, void *, DWORD, DWORD);
typedef f2kt_trustee_t *(WINAPI *gmt_a_fn)(f2kt_trustee_t *);
typedef f2kt_trustee_t *(WINAPI *gmt_w_fn)(f2kt_trustee_t *);
typedef int (WINAPI *gmto_a_fn)(f2kt_trustee_t *);
typedef int (WINAPI *gmto_w_fn)(f2kt_trustee_t *);
typedef BOOL (WINAPI *revert_fn)(void);
typedef BOOL (WINAPI *imp_handle_fn)(HANDLE);
typedef BOOL (WINAPI *open_tok_fn)(HANDLE, DWORD, PHANDLE);
typedef DWORD (WINAPI *gsie_a_fn)(HANDLE, DWORD, DWORD, LPSTR *, LPSTR *, void **, void **, PSID *, PSID *);
typedef DWORD (WINAPI *gsie_w_fn)(HANDLE, DWORD, DWORD, LPWSTR *, LPWSTR *, void **, void **, PSID *, PSID *);
typedef DWORD (WINAPI *ssie_a_fn)(HANDLE, DWORD, DWORD, LPSTR *, LPSTR *, f2kt_explicit_access_t *,
                                  f2kt_explicit_access_t *, PSID, PSID);
typedef DWORD (WINAPI *ssie_w_fn)(HANDLE, DWORD, DWORD, LPWSTR *, LPWSTR *, f2kt_explicit_access_t *,
                                  f2kt_explicit_access_t *, PSID, PSID);

static alloc_luid_fn p_alloc_luid;
static sid_len_req_fn p_len_req;
static sid_sub_count_fn p_sub_count;
static sid_sub_fn p_sub;
static sid_id_auth_fn p_id_auth;
static cs2s_a_fn p_cs2s_a;
static cs2s_w_fn p_cs2s_w;
static bea_a_fn p_bea_a;
static bea_w_fn p_bea_w;
static geea_a_fn p_geea_a;
static geea_w_fn p_geea_w;
static seia_a_fn p_seia_a;
static seia_w_fn p_seia_w;
static acl_info_fn p_get_acl_info, p_set_acl_info;
static gmt_a_fn p_gmt_a;
static gmt_w_fn p_gmt_w;
static gmto_a_fn p_gmto_a;
static gmto_w_fn p_gmto_w;
static revert_fn p_revert;
static imp_handle_fn p_imp_anon, p_imp_logon, p_imp_pipe;
static open_tok_fn p_open_tok;
static gsie_a_fn p_gsie_a;
static gsie_w_fn p_gsie_w;
static ssie_a_fn p_ssie_a;
static ssie_w_fn p_ssie_w;

static HMODULE adv;

/* --- buffers and helpers ---------------------------------------------- */

static ULONG acl_buf[256];              /* 1 KiB, a hand-built ACL */
static ULONG new_acl_buf[256];         /* 1 KiB, SetEntriesInAcl's result */
static ULONG sid_buf[64];               /* one SID */
static f2kt_explicit_access_t ea_buf[4]; /* explicit access entries */

/* The well-known SIDs this program builds by hand (the layout is public):
 * S-1-1-0, S-1-5-18, S-1-5-32-544. */
typedef struct {
    BYTE revision;
    BYTE count;
    BYTE authority[6];
    DWORD sub[5];
} sid5_t;

static const sid5_t sid_everyone = { 1, 1, { 0, 0, 0, 0, 0, 1 }, { 0 } };
static const sid5_t sid_system = { 1, 1, { 0, 0, 0, 0, 0, 5 }, { 18 } };
static const sid5_t sid_admins = { 1, 2, { 0, 0, 0, 0, 0, 5 }, { 32, 544 } };

/* One ACE as the hand-built ACLs take it. */
typedef struct {
    int type;                           /* the ACE type byte */
    DWORD mask;
    const void *sid;
} ace_spec_t;

static const ace_spec_t allow_two[] = {
    { ACCESS_ALLOWED_ACE_TYPE, 0x000F01FF, &sid_everyone },
    { ACCESS_ALLOWED_ACE_TYPE, 0x001F01FF, &sid_system }
};

static DWORD sid_size(const void *sid)
{
    return 8 + 4 * (DWORD)((const BYTE *)sid)[1];
}

/* A SID as printed: its string form, every SID here being one this
 * program built. */
static const char *sid_text(const void *sid)
{
    static char bufs[4][96];
    static int next;
    char *b = bufs[next++ & 3];
    const BYTE *p = (const BYTE *)sid;
    DWORD auth, v;
    int n, i, count;

    if (sid == NULL) {
        return "NULL";
    }
    count = p[1];
    if (p[0] != 1 || count > 15) {
        return "not a SID";
    }
    auth = ((DWORD)p[4] << 24) | ((DWORD)p[5] << 16) | ((DWORD)p[6] << 8) | p[7];
    n = sprintf(b, "S-1-%lu", auth);
    for (i = 0; i < count && n < (int)sizeof bufs[0] - 12; i++) {
        memcpy(&v, p + 8 + 4 * i, sizeof v);
        n += sprintf(b + n, "-%lu", v);
    }
    return b;
}

/* Builds an ACL in buf by hand (the layout is public): no advapi32 call,
 * so a section that pins only the query calls can still give them an ACL. */
static void hand_acl(BYTE *buf, ULONG size, const ace_spec_t *aces, int count)
{
    PACL acl = (PACL)buf;
    BYTE *q = buf + 8;
    int i;

    memset(buf, 0, size);
    acl->AclRevision = ACL_REVISION;
    acl->AclSize = 8;
    acl->AceCount = (unsigned short)count;
    for (i = 0; i < count; i++) {
        ACE_HEADER *h = (ACE_HEADER *)q;
        DWORD ssize = sid_size(aces[i].sid);

        h->AceType = (BYTE)aces[i].type;
        h->AceFlags = 0;
        h->AceSize = (unsigned short)(8 + ssize);
        *(DWORD *)(q + 4) = aces[i].mask;
        memcpy(q + 8, aces[i].sid, ssize);
        q += h->AceSize;
    }
    acl->AclSize = (unsigned short)(q - buf);
}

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

static int have_all(int n, ...)
{
    va_list ap;
    int i, ok = 1;

    va_start(ap, n);
    for (i = 0; i < n; i++) {
        const char *name = va_arg(ap, const char *);
        void *p = va_arg(ap, void *);
        if (p == NULL) {
            line("%s not found", name);
            ok = 0;
        }
    }
    va_end(ap);
    return ok;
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

/* --- sections ----------------------------------------------------------- */

static void sec_luid(void)
{
    LUID l1, l2;
    BOOL r;

    if (!have("AllocateLocallyUniqueId", (void *)p_alloc_luid)) {
        return;
    }
    memset(&l1, 0, sizeof l1);
    arm();
    r = p_alloc_luid(&l1);
    line("AllocateLocallyUniqueId: ret=%d err=%s luid=%s", r, leif(r == 0),
         (l1.HighPart == 0 && l1.LowPart == 0) ? "zero" : "nonzero");
    memset(&l2, 0, sizeof l2);
    arm();
    r = p_alloc_luid(&l2);
    line("AllocateLocallyUniqueId again: ret=%d err=%s same=%s", r, leif(r == 0),
         (l1.HighPart == l2.HighPart && l1.LowPart == l2.LowPart) ? "yes" : "no");
    arm();
    r = p_alloc_luid(NULL);
    line("AllocateLocallyUniqueId(NULL): ret=%d err=%s", r, leif(r == 0));
}

static void sec_sidq(void)
{
    PUCHAR cnt;
    PULONG sub;
    void *auth;
    const BYTE *ab;
    DWORD r;

    if (!have_all(4, "GetSidLengthRequired", (void *)p_len_req, "GetSidSubAuthorityCount", (void *)p_sub_count,
                  "GetSidSubAuthority", (void *)p_sub, "GetSidIdentifierAuthority", (void *)p_id_auth)) {
        return;
    }
    r = p_len_req(0);
    line("GetSidLengthRequired(0): ret=%lu", r);
    r = p_len_req(1);
    line("GetSidLengthRequired(1): ret=%lu", r);
    r = p_len_req(2);
    line("GetSidLengthRequired(2): ret=%lu", r);

    arm();
    cnt = p_sub_count((PSID)&sid_admins);
    line("GetSidSubAuthorityCount(S-1-5-32-544): ret=%lu err=%s", cnt != NULL ? *cnt : 0, leif(cnt == NULL));
    arm();
    cnt = p_sub_count((PSID)&sid_everyone);
    line("GetSidSubAuthorityCount(S-1-1-0): ret=%lu err=%s", cnt != NULL ? *cnt : 0, leif(cnt == NULL));

    arm();
    sub = p_sub((PSID)&sid_admins, 0);
    line("GetSidSubAuthority(S-1-5-32-544, 0): ret=%lu err=%s", sub != NULL ? *sub : 0, leif(sub == NULL));
    arm();
    sub = p_sub((PSID)&sid_admins, 1);
    line("GetSidSubAuthority(S-1-5-32-544, 1): ret=%lu err=%s", sub != NULL ? *sub : 0, leif(sub == NULL));
    /* Past-the-end and NULL inputs: the call itself may only take a
     * pointer (no fault, the result is a wild pointer), so the non-fault
     * branch prints the pointer's shape only, never dereferences it. */
    GUARD(sub = p_sub((PSID)&sid_admins, 5));
    if (g_code != 0) {
        line("GetSidSubAuthority(S-1-5-32-544, 5) past the end: fault=0x%08lX", g_code);
    } else {
        line("GetSidSubAuthority(S-1-5-32-544, 5) past the end: ret=%s err=%s", sub != NULL ? "a pointer" : "NULL",
             leif_of(g_err, 0));
    }
    GUARD(cnt = p_sub_count(NULL));
    if (g_code != 0) {
        line("GetSidSubAuthorityCount(NULL): fault=0x%08lX", g_code);
    } else {
        line("GetSidSubAuthorityCount(NULL): ret=%s err=%s", cnt != NULL ? "a pointer" : "NULL", leif_of(g_err, 0));
    }

    arm();
    auth = p_id_auth((PSID)&sid_admins);
    ab = (const BYTE *)auth;
    line("GetSidIdentifierAuthority(S-1-5-32-544): authority=%lu err=%s",
         auth != NULL ? (((DWORD)ab[5]) | ((DWORD)ab[4] << 8) | ((DWORD)ab[3] << 16) | ((DWORD)ab[2] << 24)) : 0,
         leif(auth == NULL));
    GUARD(auth = p_id_auth(NULL));
    if (g_code != 0) {
        line("GetSidIdentifierAuthority(NULL): fault=0x%08lX", g_code);
    } else {
        line("GetSidIdentifierAuthority(NULL): err=%s", leif_of(g_err, auth == NULL));
    }
}

static void sec_strsid(void)
{
    PSID sid;
    BOOL r;

    if (!have_all(2, "ConvertStringSidToSidA", (void *)p_cs2s_a, "ConvertStringSidToSidW", (void *)p_cs2s_w)) {
        return;
    }
    arm();
    r = p_cs2s_a("S-1-1-0", &sid);
    line("ConvertStringSidToSidA(\"S-1-1-0\"): ret=%d err=%s sid=%s", r, leif(r == 0), r ? sid_text(sid) : "-");
    if (r) {
        LocalFree(sid);
    }
    arm();
    r = p_cs2s_w(L"S-1-5-32-544", &sid);
    line("ConvertStringSidToSidW(L\"S-1-5-32-544\"): ret=%d err=%s sid=%s", r, leif(r == 0), r ? sid_text(sid) : "-");
    if (r) {
        LocalFree(sid);
    }
    arm();
    r = p_cs2s_a("bogus", &sid);
    line("ConvertStringSidToSidA(\"bogus\"): ret=%d err=%s", r, leif(r == 0));
    arm();
    r = p_cs2s_w(L"bogus", &sid);
    line("ConvertStringSidToSidW(L\"bogus\"): ret=%d err=%s", r, leif(r == 0));
    arm();
    r = p_cs2s_a(NULL, &sid);
    line("ConvertStringSidToSidA(NULL): ret=%d err=%s", r, leif(r == 0));
}

/* One explicit access entry as printed. */
static void show_ea(const char *label, const f2kt_explicit_access_t *ea)
{
    line("%s: perms=0x%08lX mode=%d inh=0x%lX form=%d type=%d name=%s", label, ea->grfAccessPermissions,
         ea->grfAccessMode, ea->grfInheritance, ea->Trustee.TrusteeForm, ea->Trustee.TrusteeType,
         ea->Trustee.TrusteeForm == TF_NAME ? (const char *)ea->Trustee.ptstrName
                                            : sid_text(ea->Trustee.ptstrName));
}

static void sec_expacl(void)
{
    DWORD r, count;
    f2kt_explicit_access_t *ea = ea_buf;

    if (!have_all(4, "BuildExplicitAccessWithNameA", (void *)p_bea_a, "BuildExplicitAccessWithNameW", (void *)p_bea_w,
                  "GetExplicitEntriesFromAclA", (void *)p_geea_a, "GetExplicitEntriesFromAclW", (void *)p_geea_w)) {
        return;
    }
    memset(ea, 0xCC, sizeof ea_buf);
    arm();
    r = p_bea_a(ea, "Everyone", 0x000F01FF, AM_GRANT, INH_OBJECTS);
    line("BuildExplicitAccessWithNameA(Everyone, 0x000F01FF, GRANT, objects): ret=%lu err=%s", r, leif(r != 0));
    GUARD(show_ea("  the entry", ea));
    if (g_code != 0) {
        line("  the entry (A): fault=0x%08lX", g_code);
    }
    memset(ea, 0xCC, sizeof ea_buf);
    arm();
    r = p_bea_w(ea, L"Everyone", 0x000F01FF, AM_GRANT, INH_OBJECTS);
    line("BuildExplicitAccessWithNameW(L\"Everyone\", ...): ret=%lu err=%s", r, leif(r != 0));
    GUARD(line("  the entry: perms=0x%08lX mode=%d inh=0x%lX form=%d type=%d name=%s", ea->grfAccessPermissions,
               ea->grfAccessMode, ea->grfInheritance, ea->Trustee.TrusteeForm, ea->Trustee.TrusteeType,
               ws((const WCHAR *)ea->Trustee.ptstrName)));
    if (g_code != 0) {
        line("  the entry (W): fault=0x%08lX", g_code);
    }
    memset(ea, 0xCC, sizeof ea_buf);
    GUARD(r = p_bea_a(ea, NULL, 0x000F01FF, AM_GRANT, INH_NONE));
    if (g_code != 0) {
        line("BuildExplicitAccessWithNameA(NULL name): fault=0x%08lX", g_code);
    } else {
        line("BuildExplicitAccessWithNameA(NULL name): ret=%lu err=%s", r, leif_of(g_err, r != 0));
    }

    hand_acl((BYTE *)acl_buf, sizeof acl_buf, allow_two, 2);
    count = 0;
    memset(ea_buf, 0xCC, sizeof ea_buf);
    GUARD(r = p_geea_a((PACL)acl_buf, &count, ea));
    if (g_code != 0) {
        line("GetExplicitEntriesFromAclA(two entries): fault=0x%08lX", g_code);
    } else {
        line("GetExplicitEntriesFromAclA(two entries): ret=%lu err=%s count=%lu", r, leif_of(g_err, r != 0), count);
        if (r == 0 && count <= 4) {
            GUARD(show_ea("  entry 0", ea));
            if (g_code != 0) {
                line("  entry 0: fault=0x%08lX", g_code);
            }
            if (count > 1) {
                GUARD(show_ea("  entry 1", ea + 1));
                if (g_code != 0) {
                    line("  entry 1: fault=0x%08lX", g_code);
                }
            }
        }
    }
    count = 0;
    memset(ea_buf, 0xCC, sizeof ea_buf);
    GUARD(r = p_geea_w((PACL)acl_buf, &count, ea));
    if (g_code != 0) {
        line("GetExplicitEntriesFromAclW(two entries): fault=0x%08lX", g_code);
    } else {
        line("GetExplicitEntriesFromAclW(two entries): ret=%lu err=%s count=%lu", r, leif_of(g_err, r != 0), count);
    }
    count = 0;
    GUARD(r = p_geea_a(NULL, &count, NULL));
    if (g_code != 0) {
        line("GetExplicitEntriesFromAclA(NULL acl, NULL list): fault=0x%08lX", g_code);
    } else {
        line("GetExplicitEntriesFromAclA(NULL acl, NULL list): ret=%lu err=%s count=%lu", r, leif_of(g_err, r != 0),
             count);
    }
    count = 0;
    GUARD(r = p_geea_a((PACL)acl_buf, &count, NULL));
    if (g_code != 0) {
        line("GetExplicitEntriesFromAclA(two entries, NULL list): fault=0x%08lX", g_code);
    } else {
        line("GetExplicitEntriesFromAclA(two entries, NULL list): ret=%lu err=%s count=%lu", r, leif_of(g_err, r != 0),
             count);
    }
}

static void sec_setacl(void)
{
    DWORD r;
    PACL new_acl;
    acl_size_info_t size;
    f2kt_explicit_access_t *ea = ea_buf;

    if (!have_all(4, "SetEntriesInAclA", (void *)p_seia_a, "SetEntriesInAclW", (void *)p_seia_w,
                  "BuildExplicitAccessWithNameA", (void *)p_bea_a, "GetAclInformation", (void *)p_get_acl_info)) {
        return;
    }
    hand_acl((BYTE *)acl_buf, sizeof acl_buf, allow_two, 2);
    r = p_bea_a(ea, "Everyone", 0x001F01FF, AM_GRANT, INH_OBJECTS);
    line("BuildExplicitAccessWithNameA(Everyone, 0x001F01FF, GRANT, objects): ret=%lu err=%s", r, leif(r != 0));

    new_acl = NULL;
    arm();
    r = p_seia_a(1, ea, (PACL)acl_buf, &new_acl);
    line("SetEntriesInAclA(1 entry, two-entry ACL): ret=%lu err=%s newacl=%s", r, leif(r != 0),
         new_acl != NULL ? "yes" : "no");
    if (r == 0 && new_acl != NULL) {
        memset(&size, 0, sizeof size);
        arm();
        r = p_get_acl_info(new_acl, &size, sizeof size, ACL_SIZE_INFO);
        line("GetAclInformation(new ACL, size): ret=%d err=%s aces=%lu inuse=%lu free=%lu", r, leif(r == 0),
             size.AceCount, size.AclBytesInUse, size.AclBytesFree);
    }
    new_acl = NULL;
    arm();
    r = p_seia_w(1, ea, (PACL)acl_buf, &new_acl);
    line("SetEntriesInAclW(1 entry, two-entry ACL): ret=%lu err=%s newacl=%s", r, leif(r != 0),
         new_acl != NULL ? "yes" : "no");
    GUARD(r = p_seia_a(1, ea, (PACL)acl_buf, NULL));
    if (g_code != 0) {
        line("SetEntriesInAclA(1 entry, NULL new-ACL): fault=0x%08lX", g_code);
    } else {
        line("SetEntriesInAclA(1 entry, NULL new-ACL): ret=%lu err=%s", r, leif_of(g_err, r != 0));
    }
    GUARD(r = p_seia_a(1, NULL, (PACL)acl_buf, &new_acl));
    if (g_code != 0) {
        line("SetEntriesInAclA(NULL entries): fault=0x%08lX", g_code);
    } else {
        line("SetEntriesInAclA(NULL entries): ret=%lu err=%s", r, leif_of(g_err, r != 0));
    }
    new_acl = NULL;
    GUARD(r = p_seia_a(0, NULL, (PACL)acl_buf, &new_acl));
    if (g_code != 0) {
        line("SetEntriesInAclA(0 entries, NULL entries): fault=0x%08lX", g_code);
    } else {
        line("SetEntriesInAclA(0 entries, NULL entries): ret=%lu err=%s newacl=%s", r, leif_of(g_err, r != 0),
             new_acl != NULL ? "yes" : "no");
    }
}

static void sec_aclinfo(void)
{
    BOOL r;
    acl_rev_info_t rev;
    acl_size_info_t size;

    if (!have_all(2, "GetAclInformation", (void *)p_get_acl_info, "SetAclInformation", (void *)p_set_acl_info)) {
        return;
    }
    hand_acl((BYTE *)acl_buf, sizeof acl_buf, allow_two, 2);

    memset(&rev, 0xCC, sizeof rev);
    arm();
    r = p_get_acl_info((PACL)acl_buf, &rev, sizeof rev, ACL_REV_INFO);
    line("GetAclInformation(revision): ret=%d err=%s revision=%lu", r, leif(r == 0), rev.AclRevision);
    memset(&size, 0xCC, sizeof size);
    arm();
    r = p_get_acl_info((PACL)acl_buf, &size, sizeof size, ACL_SIZE_INFO);
    line("GetAclInformation(size): ret=%d err=%s aces=%lu inuse=%lu free=%lu", r, leif(r == 0), size.AceCount,
         size.AclBytesInUse, size.AclBytesFree);
    memset(&rev, 0xCC, sizeof rev);
    arm();
    r = p_get_acl_info((PACL)acl_buf, &rev, sizeof rev, 99);
    line("GetAclInformation(class 99): ret=%d err=%s", r, leif(r == 0));
    GUARD(r = p_get_acl_info(NULL, &rev, sizeof rev, ACL_REV_INFO));
    if (g_code != 0) {
        line("GetAclInformation(NULL ACL): fault=0x%08lX", g_code);
    } else {
        line("GetAclInformation(NULL ACL): ret=%d err=%s", r, leif_of(g_err, r == 0));
    }

    rev.AclRevision = ACL_REVISION;
    arm();
    r = p_set_acl_info((PACL)acl_buf, &rev, sizeof rev, ACL_REV_INFO);
    line("SetAclInformation(revision=ACL_REVISION): ret=%d err=%s", r, leif(r == 0));
    rev.AclRevision = ACL_REVISION;
    arm();
    r = p_set_acl_info((PACL)acl_buf, &rev, sizeof rev, 99);
    line("SetAclInformation(class 99): ret=%d err=%s", r, leif(r == 0));
    GUARD(r = p_set_acl_info(NULL, &rev, sizeof rev, ACL_REV_INFO));
    if (g_code != 0) {
        line("SetAclInformation(NULL ACL): fault=0x%08lX", g_code);
    } else {
        line("SetAclInformation(NULL ACL): ret=%d err=%s", r, leif_of(g_err, r == 0));
    }
}

static void sec_mtrustee(void)
{
    f2kt_trustee_t multi, sub, simple;
    f2kt_trustee_t *mt;
    int op;

    if (!have_all(4, "GetMultipleTrusteeA", (void *)p_gmt_a, "GetMultipleTrusteeW", (void *)p_gmt_w,
                  "GetMultipleTrusteeOperationA", (void *)p_gmto_a, "GetMultipleTrusteeOperationW",
                  (void *)p_gmto_w)) {
        return;
    }
    /* A multiple trustee: the first entry chains to the second. */
    memset(&sub, 0, sizeof sub);
    sub.pMultipleTrustee = NULL;
    sub.MultipleTrusteeOperation = MTO_NONE;
    sub.TrusteeForm = TF_SID;
    sub.TrusteeType = TT_USER;
    sub.ptstrName = (void *)&sid_system;
    memset(&multi, 0, sizeof multi);
    multi.pMultipleTrustee = &sub;
    multi.MultipleTrusteeOperation = MTO_NONE;
    multi.TrusteeForm = TF_NAME;
    multi.TrusteeType = TT_WELL_KNOWN_GROUP;
    multi.ptstrName = (void *)"Everyone";
    memset(&simple, 0, sizeof simple);
    simple.pMultipleTrustee = NULL;
    simple.MultipleTrusteeOperation = MTO_NONE;
    simple.TrusteeForm = TF_NAME;
    simple.TrusteeType = TT_WELL_KNOWN_GROUP;
    simple.ptstrName = (void *)"Everyone";

    arm();
    mt = p_gmt_a(&multi);
    line("GetMultipleTrusteeA(multiple): ret=%s", mt != NULL ? "the chained trustee" : "NULL");
    if (mt != NULL) {
        line("  the chained trustee: form=%d type=%d sid=%s", mt->TrusteeForm, mt->TrusteeType,
             sid_text(mt->ptstrName));
    }
    arm();
    op = p_gmto_a(&multi);
    line("GetMultipleTrusteeOperationA(multiple): ret=%d err=%s", op, leif(0));
    arm();
    mt = p_gmt_w(&multi);
    line("GetMultipleTrusteeW(multiple): ret=%s", mt != NULL ? "the chained trustee" : "NULL");
    arm();
    op = p_gmto_w(&multi);
    line("GetMultipleTrusteeOperationW(multiple): ret=%d err=%s", op, leif(0));
    arm();
    mt = p_gmt_a(&simple);
    line("GetMultipleTrusteeA(simple): ret=%s err=%s", mt != NULL ? "a trustee" : "NULL", leif(mt != NULL));
    arm();
    op = p_gmto_a(&simple);
    line("GetMultipleTrusteeOperationA(simple): ret=%d err=%s", op, leif(0));
    GUARD(mt = p_gmt_a(NULL));
    if (g_code != 0) {
        line("GetMultipleTrusteeA(NULL): fault=0x%08lX", g_code);
    } else {
        line("GetMultipleTrusteeA(NULL): ret=%s err=%s", mt != NULL ? "a trustee" : "NULL", leif_of(g_err, 0));
    }
    GUARD(op = p_gmto_a(NULL));
    if (g_code != 0) {
        line("GetMultipleTrusteeOperationA(NULL): fault=0x%08lX", g_code);
    } else {
        line("GetMultipleTrusteeOperationA(NULL): ret=%d err=%s", op, leif_of(g_err, 0));
    }
}

/* The named pipe's client side: CreateFileA the pipe as a client. */
static const char pipe_name[] = "\\\\.\\pipe\\f2ksecmisc";
static DWORD WINAPI pipe_client(LPVOID unused)
{
    HANDLE h;

    (void)unused;
    h = CreateFileA(pipe_name, GENERIC_READ | GENERIC_WRITE, 0, NULL, OPEN_EXISTING, 0, NULL);
    if (h != INVALID_HANDLE_VALUE) {
        CloseHandle(h);
    }
    return 0;
}

static void sec_impers(void)
{
    BOOL r;
    HANDLE tok, pipe, thread, file;

    if (!have_all(5, "RevertToSelf", (void *)p_revert, "ImpersonateAnonymousToken", (void *)p_imp_anon,
                  "ImpersonateLoggedOnUser", (void *)p_imp_logon, "ImpersonateNamedPipeClient", (void *)p_imp_pipe,
                  "OpenProcessToken", (void *)p_open_tok)) {
        return;
    }
    arm();
    r = p_revert();
    line("RevertToSelf (no impersonation): ret=%d err=%s", r, leif(r == 0));

    arm();
    r = p_imp_anon(GetCurrentProcess());
    line("ImpersonateAnonymousToken(process): ret=%d err=%s", r, leif(r == 0));
    arm();
    r = p_revert();
    line("RevertToSelf after it: ret=%d err=%s", r, leif(r == 0));
    arm();
    r = p_imp_anon(NULL);
    line("ImpersonateAnonymousToken(NULL): ret=%d err=%s", r, leif(r == 0));

    tok = NULL;
    arm();
    r = p_open_tok(GetCurrentProcess(), TOKEN_IMPERSONATE, &tok);
    line("OpenProcessToken(process, TOKEN_IMPERSONATE): ret=%d err=%s", r, leif(r == 0));
    if (r) {
        arm();
        r = p_imp_logon(tok);
        line("ImpersonateLoggedOnUser(process token): ret=%d err=%s", r, leif(r == 0));
        arm();
        r = p_revert();
        line("RevertToSelf after it: ret=%d err=%s", r, leif(r == 0));
        CloseHandle(tok);
    }
    arm();
    r = p_imp_logon(NULL);
    line("ImpersonateLoggedOnUser(NULL): ret=%d err=%s", r, leif(r == 0));

    /* The named-pipe green path: a server end, a client thread connecting,
     * ConnectNamedPipe, then the impersonation on the server handle. */
    pipe = CreateNamedPipeA(pipe_name, PIPE_ACCESS_DUPLEX, PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT, 1, 0, 0,
                            0, NULL);
    line("CreateNamedPipeA(%s): %s", pipe_name, pipe != INVALID_HANDLE_VALUE ? "a handle" : "no handle");
    if (pipe != INVALID_HANDLE_VALUE) {
        thread = CreateThread(NULL, 0, pipe_client, NULL, 0, NULL);
        arm();
        r = ConnectNamedPipe(pipe, NULL);
        line("ConnectNamedPipe: ret=%d err=%s", r, leif(r == 0));
        WaitForSingleObject(thread, WAIT_MS);
        CloseHandle(thread);
        arm();
        r = p_imp_pipe(pipe);
        line("ImpersonateNamedPipeClient(connected pipe): ret=%d err=%s", r, leif(r == 0));
        arm();
        r = p_revert();
        line("RevertToSelf after it: ret=%d err=%s", r, leif(r == 0));
        CloseHandle(pipe);
    }
    arm();
    file = CreateFileA(tmp_name, GENERIC_READ, FILE_SHARE_READ | FILE_SHARE_WRITE, NULL, CREATE_ALWAYS,
                       FILE_ATTRIBUTE_NORMAL, NULL);
    if (file != INVALID_HANDLE_VALUE) {
        arm();
        r = p_imp_pipe(file);
        line("ImpersonateNamedPipeClient(a file handle): ret=%d err=%s", r, leif(r == 0));
        CloseHandle(file);
        DeleteFileA(tmp_name);
    }
}

/* CreateFileA the temp file; NULL when it fails. */
static HANDLE make_file(DWORD access)
{
    HANDLE h;

    arm();
    h = CreateFileA(tmp_name, access, FILE_SHARE_READ | FILE_SHARE_WRITE, NULL, CREATE_ALWAYS,
                    FILE_ATTRIBUTE_NORMAL, NULL);
    line("CreateFileA(%s, access 0x%08lX, CREATE_ALWAYS): %s err=%s", tmp_name, access,
         h != INVALID_HANDLE_VALUE && h != NULL ? "a handle" : "no handle", leif(h == INVALID_HANDLE_VALUE));
    return (h == INVALID_HANDLE_VALUE) ? NULL : h;
}

static void sec_secex(void)
{
    DWORD r;
    HANDLE h, bad;
    PSID owner, group;
    f2kt_explicit_access_t *ea = ea_buf;

    if (!have_all(5, "GetSecurityInfoExA", (void *)p_gsie_a, "GetSecurityInfoExW", (void *)p_gsie_w,
                  "SetSecurityInfoExA", (void *)p_ssie_a, "SetSecurityInfoExW", (void *)p_ssie_w,
                  "BuildExplicitAccessWithNameA", (void *)p_bea_a)) {
        return;
    }
    h = make_file(GENERIC_READ | GENERIC_WRITE | WRITE_DAC);
    if (h == NULL) {
        return;
    }

    owner = NULL;
    group = NULL;
    arm();
    r = p_gsie_a(h, SE_FILE_OBJECT_T, SI_OWNER | SI_GROUP | SI_DACL, NULL, NULL, NULL, NULL, &owner, &group);
    line("GetSecurityInfoExA(file, OWNER|GROUP|DACL): ret=%lu err=%s owner=%s group=%s", r, leif(r != 0),
         owner != NULL ? "present" : "NULL", group != NULL ? "present" : "NULL");
    owner = NULL;
    group = NULL;
    arm();
    r = p_gsie_w(h, SE_FILE_OBJECT_T, SI_OWNER | SI_GROUP | SI_DACL, NULL, NULL, NULL, NULL, &owner, &group);
    line("GetSecurityInfoExW(file, OWNER|GROUP|DACL): ret=%lu err=%s owner=%s group=%s", r, leif(r != 0),
         owner != NULL ? "present" : "NULL", group != NULL ? "present" : "NULL");
    arm();
    r = p_gsie_a(h, 99, SI_DACL, NULL, NULL, NULL, NULL, NULL, NULL);
    line("GetSecurityInfoExA(file, object type 99): ret=%lu err=%s", r, leif(r != 0));
    bad = CreateFileA(tmp_name, GENERIC_READ, FILE_SHARE_READ | FILE_SHARE_WRITE, NULL, OPEN_EXISTING,
                      FILE_ATTRIBUTE_NORMAL, NULL);
    if (bad != INVALID_HANDLE_VALUE) {
        CloseHandle(bad);
    }
    arm();
    r = p_gsie_a(bad, SE_FILE_OBJECT_T, SI_DACL, NULL, NULL, NULL, NULL, NULL, NULL);
    line("GetSecurityInfoExA(closed handle): ret=%lu err=%s", r, leif(r != 0));

    r = p_bea_a(ea, "Everyone", 0x001F01FF, AM_GRANT, INH_OBJECTS);
    line("BuildExplicitAccessWithNameA(Everyone, 0x001F01FF, GRANT, objects): ret=%lu err=%s", r, leif(r != 0));
    arm();
    r = p_ssie_a(h, SE_FILE_OBJECT_T, SI_DACL, NULL, NULL, ea, NULL, NULL, NULL);
    line("SetSecurityInfoExA(file, DACL, Everyone full): ret=%lu err=%s", r, leif(r != 0));
    arm();
    r = p_ssie_w(h, SE_FILE_OBJECT_T, SI_DACL, NULL, NULL, ea, NULL, NULL, NULL);
    line("SetSecurityInfoExW(file, DACL, Everyone full): ret=%lu err=%s", r, leif(r != 0));
    arm();
    r = p_ssie_a(h, 99, SI_DACL, NULL, NULL, ea, NULL, NULL, NULL);
    line("SetSecurityInfoExA(file, object type 99): ret=%lu err=%s", r, leif(r != 0));
    arm();
    r = p_ssie_a(bad, SE_FILE_OBJECT_T, SI_DACL, NULL, NULL, ea, NULL, NULL, NULL);
    line("SetSecurityInfoExA(closed handle): ret=%lu err=%s", r, leif(r != 0));

    CloseHandle(h);
    arm();
    r = DeleteFileA(tmp_name);
    line("DeleteFileA(%s): ret=%lu err=%s", tmp_name, r, leif(r == 0));
}

static const section_t sections[] = {
    { "luid", sec_luid, F2KT_ALWAYS },
    { "sidq", sec_sidq, F2KT_ALWAYS },
    { "strsid", sec_strsid, F2KT_ALWAYS },
    { "expacl", sec_expacl, F2KT_ALWAYS },
    { "setacl", sec_setacl, F2KT_ALWAYS },
    { "aclinfo", sec_aclinfo, F2KT_ALWAYS },
    { "mtrustee", sec_mtrustee, F2KT_ALWAYS },
    { "impers", sec_impers, F2KT_ALWAYS },
    { "secex", sec_secex, F2KT_ALWAYS },
    { NULL, NULL, 0 }
};

int main(int argc, char **argv)
{
    SetErrorMode(SEM_NOGPFAULTERRORBOX | SEM_FAILCRITICALERRORS);
    /* No static advapi32 import in this file, so the linker adds no import
     * entry and the module may not be loaded: force it in, or every lookup
     * below misses and the section prints only "not found". */
    adv = LoadLibraryA("advapi32.dll");
    p_alloc_luid = (alloc_luid_fn)GetProcAddress(adv, "AllocateLocallyUniqueId");
    p_len_req = (sid_len_req_fn)GetProcAddress(adv, "GetSidLengthRequired");
    p_sub_count = (sid_sub_count_fn)GetProcAddress(adv, "GetSidSubAuthorityCount");
    p_sub = (sid_sub_fn)GetProcAddress(adv, "GetSidSubAuthority");
    p_id_auth = (sid_id_auth_fn)GetProcAddress(adv, "GetSidIdentifierAuthority");
    p_cs2s_a = (cs2s_a_fn)GetProcAddress(adv, "ConvertStringSidToSidA");
    p_cs2s_w = (cs2s_w_fn)GetProcAddress(adv, "ConvertStringSidToSidW");
    p_bea_a = (bea_a_fn)GetProcAddress(adv, "BuildExplicitAccessWithNameA");
    p_bea_w = (bea_w_fn)GetProcAddress(adv, "BuildExplicitAccessWithNameW");
    p_geea_a = (geea_a_fn)GetProcAddress(adv, "GetExplicitEntriesFromAclA");
    p_geea_w = (geea_w_fn)GetProcAddress(adv, "GetExplicitEntriesFromAclW");
    p_seia_a = (seia_a_fn)GetProcAddress(adv, "SetEntriesInAclA");
    p_seia_w = (seia_w_fn)GetProcAddress(adv, "SetEntriesInAclW");
    p_get_acl_info = (acl_info_fn)GetProcAddress(adv, "GetAclInformation");
    p_set_acl_info = (acl_info_fn)GetProcAddress(adv, "SetAclInformation");
    p_gmt_a = (gmt_a_fn)GetProcAddress(adv, "GetMultipleTrusteeA");
    p_gmt_w = (gmt_w_fn)GetProcAddress(adv, "GetMultipleTrusteeW");
    p_gmto_a = (gmto_a_fn)GetProcAddress(adv, "GetMultipleTrusteeOperationA");
    p_gmto_w = (gmto_w_fn)GetProcAddress(adv, "GetMultipleTrusteeOperationW");
    p_revert = (revert_fn)GetProcAddress(adv, "RevertToSelf");
    p_imp_anon = (imp_handle_fn)GetProcAddress(adv, "ImpersonateAnonymousToken");
    p_imp_logon = (imp_handle_fn)GetProcAddress(adv, "ImpersonateLoggedOnUser");
    p_imp_pipe = (imp_handle_fn)GetProcAddress(adv, "ImpersonateNamedPipeClient");
    p_open_tok = (open_tok_fn)GetProcAddress(adv, "OpenProcessToken");
    p_gsie_a = (gsie_a_fn)GetProcAddress(adv, "GetSecurityInfoExA");
    p_gsie_w = (gsie_w_fn)GetProcAddress(adv, "GetSecurityInfoExW");
    p_ssie_a = (ssie_a_fn)GetProcAddress(adv, "SetSecurityInfoExA");
    p_ssie_w = (ssie_w_fn)GetProcAddress(adv, "SetSecurityInfoExW");

    return run_sections("secmisc", sections, argc, argv);
}
