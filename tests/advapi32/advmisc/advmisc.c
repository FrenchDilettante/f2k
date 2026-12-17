/*
 * advmisc - three advapi32 exports the tracked executables import that F2K
 * does not implement yet (catalogued only, name and ordinal, in
 * userland/advapi32/exports.toml): GetUserNameW (ordinal 252, imported by
 * explorer), IsTextUnicode (270; notepad) and EnumServicesStatusExA (175;
 * tlist). Their real-Windows-2000 behavior is pinned here so the blocks land
 * as strict expected failures until the exports land: every call goes through
 * GetProcAddress on LoadLibraryA("advapi32.dll"), so where F2K lacks the
 * export the section prints "not found" and the block fails, which the
 * [pending] declaration expects.
 *
 * Nothing machine-specific prints. GetUserNameW's account name is never
 * printed, not even its length: a line prints verdicts about the buffer (was
 * it written, is it terminated, did the size come back unchanged) and the
 * error code. EnumServicesStatusExA enumerates the machine's own service
 * list, so its counts print under [masks] in fixture.toml and its red paths
 * print verdicts. IsTextUnicode's probes are fixed buffers, so its flags are
 * deterministic.
 *
 * Sections (run all with no argument, or one by name):
 *
 *   username  GetUserNameW: an adequate buffer (the name present, NUL
 *             terminated within it), a 0-size and a 1-size buffer (refused
 *             with the needed size written back, the buffer untouched), the
 *             size query followed by a call with exactly the reported size,
 *             a NULL buffer with a 0 size (refused without a fault) and with
 *             an adequate size (faults inside __try), a NULL size pointer
 *             (inside __try)
 *   istext    IsTextUnicode over fixed buffers: UTF-16LE text with no result
 *             mask, with all tests, with a single-test mask (the input mask
 *             limits the evidence), ASCII text, an odd-length buffer,
 *             byte-reversed text, a byte-order mark and a reversed one, the
 *             size < 2 cases (which write their result unmasked), the two
 *             size-2 edges, a NULL buffer with size 0 (no fault) and with
 *             size 4 (faults inside __try), a CR/LF pair, a negative size
 *             over a zeroed buffer (inside __try)
 *   svcenum   EnumServicesStatusExA over OpenSCManagerA handles: the green
 *             enumeration at info level 0 and level 1 (refused), a bogus SCM
 *             handle, a handle opened without SC_MANAGER_ENUMERATE_SERVICE
 *             (refused), an invalid info level, service type and state, an
 *             8-byte buffer (ERROR_MORE_DATA with the needed size, nothing
 *             returned) and the call again with the resume handle it left, a
 *             group name no machine has, a NULL buffer with 0 and with an
 *             adequate size (inside __try), a NULL bytes-needed pointer
 *             (inside __try), CloseServiceHandle on the handle and on a
 *             bogus one
 *
 * Build (real Windows 2000 machine, MSVC 6; tests\build.bat advmisc):
 *   cl /nologo /MD /I .. /DF2KT_SOURCE_CRC=0x%F2KT_CRC% advmisc.c advapi32.lib
 */

#include "../common/f2kt.h"

/* --- the advapi32 calls, through GetProcAddress ------------------------- */

typedef BOOL(WINAPI *get_user_name_w_fn)(LPWSTR, LPDWORD);
typedef BOOL(WINAPI *is_text_unicode_fn)(LPVOID, int, LPINT);
typedef SC_HANDLE(WINAPI *open_sc_manager_a_fn)(LPCSTR, LPCSTR, DWORD);
typedef BOOL(WINAPI *close_service_handle_fn)(SC_HANDLE);
typedef BOOL(WINAPI *enum_services_status_ex_a_fn)(SC_HANDLE, DWORD, DWORD, DWORD, BYTE *, DWORD, LPDWORD,
                                                   LPDWORD, LPDWORD, LPCSTR);

static get_user_name_w_fn p_get_user_name_w;
static is_text_unicode_fn p_is_text_unicode;
static open_sc_manager_a_fn p_open_sc_manager_a;
static close_service_handle_fn p_close_service_handle;
static enum_services_status_ex_a_fn p_enum_services_status_ex_a;

static HMODULE adv;

/* The public winsvc.h constants, guarded so the real headers win. */
#ifndef SC_MANAGER_ENUMERATE_SERVICE
#define SC_MANAGER_ENUMERATE_SERVICE 0x0004
#endif
#ifndef SERVICE_WIN32
#define SERVICE_WIN32 0x00000030
#endif
#ifndef SERVICE_STATE_ALL
#define SERVICE_STATE_ALL 0x00000003
#endif
#ifndef SC_ENUM_PROCESS_INFO
#define SC_ENUM_PROCESS_INFO 0
#endif
#ifndef SC_ENUM_SERVICE_INFO
#define SC_ENUM_SERVICE_INFO 1
#endif

/* The public winnt.h IsTextUnicode test flags, guarded likewise. */
#ifndef IS_TEXT_UNICODE_ASCII16
#define IS_TEXT_UNICODE_ASCII16 0x0001
#endif
#ifndef IS_TEXT_UNICODE_STATISTICS
#define IS_TEXT_UNICODE_STATISTICS 0x0002
#endif
#ifndef IS_TEXT_UNICODE_CONTROLS
#define IS_TEXT_UNICODE_CONTROLS 0x0004
#endif
#ifndef IS_TEXT_UNICODE_SIGNATURE
#define IS_TEXT_UNICODE_SIGNATURE 0x0008
#endif
#ifndef IS_TEXT_UNICODE_REVERSE_ASCII16
#define IS_TEXT_UNICODE_REVERSE_ASCII16 0x0010
#endif
#ifndef IS_TEXT_UNICODE_ILLEGAL_CHARS
#define IS_TEXT_UNICODE_ILLEGAL_CHARS 0x0100
#endif
#ifndef IS_TEXT_UNICODE_ODD_LENGTH
#define IS_TEXT_UNICODE_ODD_LENGTH 0x0200
#endif
#ifndef IS_TEXT_UNICODE_NULL_BYTES
#define IS_TEXT_UNICODE_NULL_BYTES 0x1000
#endif

/* A handle value no object has. */
#define BOGUS_SCM ((SC_HANDLE)0x1234)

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

/* --- sections ----------------------------------------------------------- */

static void sec_username(void)
{
    static WCHAR buf[256];
    DWORD size, needed;
    BOOL ret;
    int i;

    if (!have("GetUserNameW", (void *)p_get_user_name_w)) {
        return;
    }

    /* An adequate buffer: the name present, NUL terminated within it. The
     * name itself and its length never print. */
    for (i = 0; i < 256; i++) {
        buf[i] = 0xCCCC;
    }
    size = 256;
    arm();
    ret = p_get_user_name_w(buf, &size);
    line("GetUserNameW(256 units): ret=%d err=%s name=%s terminated=%s", ret, leif(ret == 0),
         (buf[0] != 0xCCCC && buf[0] != 0) ? "present" : "absent",
         (ret && size >= 1 && size <= 256 && buf[size - 1] == 0) ? "yes" : "no");

    /* A 0-size buffer: refused, the needed size written back, the buffer
     * untouched. */
    buf[0] = 0xCCCC;
    size = 0;
    arm();
    ret = p_get_user_name_w(buf, &size);
    line("GetUserNameW(size 0): ret=%d err=%s needed>0=%s untouched=%s", ret, leif(ret == 0),
         yesno(size > 0), yesno(buf[0] == 0xCCCC));
    needed = size;

    /* A 1-size buffer: refused likewise. */
    size = 1;
    arm();
    ret = p_get_user_name_w(buf, &size);
    line("GetUserNameW(size 1): ret=%d err=%s needed>1=%s", ret, leif(ret == 0), yesno(size > 1));

    /* The size query, then a call with exactly the reported size. */
    if (needed > 0 && needed <= 256) {
        size = needed;
        arm();
        ret = p_get_user_name_w(buf, &size);
        line("GetUserNameW(size=needed): ret=%d err=%s size-kept=%s name=%s", ret, leif(ret == 0),
             yesno(size == needed), (buf[0] != 0xCCCC && buf[0] != 0) ? "present" : "absent");
    }

    /* A NULL buffer: with a 0 size the too-small path never writes it, so
     * no fault; with an adequate size the copy faults. */
    size = 0;
    arm();
    ret = p_get_user_name_w(NULL, &size);
    line("GetUserNameW(NULL buffer, size 0): ret=%d err=%s needed>0=%s", ret, leif(ret == 0), yesno(size > 0));
    size = 256;
    GUARD(ret = p_get_user_name_w(NULL, &size));
    if (g_code != 0) {
        line("GetUserNameW(NULL buffer, size 256): fault=0x%08lX", g_code);
    } else {
        line("GetUserNameW(NULL buffer, size 256): ret=%d err=%s", ret, leif_of(g_err, ret == 0));
    }

    /* A NULL size pointer, guarded. */
    GUARD(ret = p_get_user_name_w(buf, NULL));
    if (g_code != 0) {
        line("GetUserNameW(NULL size): fault=0x%08lX", g_code);
    } else {
        line("GetUserNameW(NULL size): ret=%d err=%s", ret, leif_of(g_err, ret == 0));
    }
}

/* One IsTextUnicode probe over a fixed buffer: the return and the result
 * flags it wrote. */
static void istext_line(const char *what, LPVOID buffer, int size, int mask, const char *mask_show)
{
    int result = mask;
    BOOL ret;

    arm();
    ret = p_is_text_unicode(buffer, size, mask_show == NULL ? NULL : &result);
    if (mask_show == NULL) {
        line("IsTextUnicode(%s, result=NULL): ret=%d err=%s", what, ret, leif(ret == 0));
    } else {
        line("IsTextUnicode(%s, result=%s): ret=%d err=%s flags=0x%04X", what, mask_show, ret, leif(ret == 0),
             (unsigned)result & 0xFFFF);
    }
}

static void sec_istext(void)
{
    static WCHAR w_hi[] = { 0x0048, 0x0069 };             /* "Hi" */
    static WCHAR w_bom[] = { 0xFEFF, 0x0048 };            /* BOM + "H" */
    static WCHAR w_rbom[] = { 0xFFFE, 0x0048 };           /* reversed BOM + "H" */
    static WCHAR w_crlf[] = { 0x000D, 0x000A };           /* CR LF */
    static WCHAR w_a0[] = { 0x0041, 0x0000 };             /* "A" + NUL unit */
    static WCHAR w_0a[] = { 0x4100 };                      /* NUL byte + "A" */
    static BYTE a_hi[] = { 0x48, 0x69 };                   /* "Hi" */
    static BYTE a_hello[] = { 0x48, 0x65, 0x6C, 0x6C, 0x6F }; /* "Hello" */
    static BYTE be_hi[] = { 0x00, 0x48, 0x00, 0x69 };      /* "Hi" byte-reversed */
    static BYTE zeros[1024];
    BOOL ret;
    int result;

    if (!have("IsTextUnicode", (void *)p_is_text_unicode)) {
        return;
    }

    /* UTF-16LE text: no mask, all tests, and single-test masks (the input
     * mask limits the evidence the call may use). */
    istext_line("\"Hi\" W, 4 bytes", w_hi, 4, 0, NULL);
    istext_line("\"Hi\" W, 4 bytes", w_hi, 4, 0xFFFF, "0xFFFF");
    istext_line("\"Hi\" W, 4 bytes", w_hi, 4, IS_TEXT_UNICODE_SIGNATURE, "SIGNATURE");
    istext_line("\"Hi\" W, 4 bytes", w_hi, 4, IS_TEXT_UNICODE_NULL_BYTES, "NULL_BYTES");

    /* ASCII text, an odd-length ASCII buffer, byte-reversed text. */
    istext_line("\"Hi\" A, 2 bytes", a_hi, 2, 0xFFFF, "0xFFFF");
    istext_line("\"Hello\" A, 5 bytes", a_hello, 5, 0xFFFF, "0xFFFF");
    istext_line("\"Hi\" byte-reversed, 4 bytes", be_hi, 4, 0xFFFF, "0xFFFF");

    /* A byte-order mark and a reversed one. */
    istext_line("BOM+\"H\" W, 4 bytes", w_bom, 4, 0xFFFF, "0xFFFF");
    istext_line("reversed-BOM+\"H\" W, 4 bytes", w_rbom, 4, 0xFFFF, "0xFFFF");

    /* An odd size on a wide buffer, a CR/LF pair. */
    istext_line("\"Hi\" W, 3 bytes", w_hi, 3, 0xFFFF, "0xFFFF");
    istext_line("CR/LF W, 4 bytes", w_crlf, 4, 0xFFFF, "0xFFFF");

    /* The size < 2 cases: they answer FALSE and write their result
     * unmasked, whatever the input mask was. */
    istext_line("buffer, 0 bytes", w_hi, 0, 0xFFFF, "0xFFFF");
    istext_line("buffer, 1 bytes", w_hi, 1, 0xFFFF, "0xFFFF");

    /* The two size-2 edges: "A" followed by a NUL byte takes the short
     * path; a NUL byte followed by "A" does not. */
    istext_line("\"A\\0\" W, 2 bytes", w_a0, 2, 0xFFFF, "0xFFFF");
    istext_line("\"\\0A\" W, 2 bytes", w_0a, 2, 0xFFFF, "0xFFFF");

    /* A NULL buffer: with size 0 the short path never reads it; with size 4
     * the signature check faults. */
    istext_line("NULL, 0 bytes", NULL, 0, 0xFFFF, "0xFFFF");
    result = 0xFFFF;
    GUARD(ret = p_is_text_unicode(NULL, 4, &result));
    if (g_code != 0) {
        line("IsTextUnicode(NULL, 4 bytes, result=0xFFFF): fault=0x%08lX", g_code);
    } else {
        line("IsTextUnicode(NULL, 4 bytes, result=0xFFFF): ret=%d err=%s flags=0x%04X", ret,
             leif_of(g_err, ret == 0), (unsigned)result & 0xFFFF);
    }

    /* A negative size over a zeroed buffer, guarded. */
    result = 0xFFFF;
    GUARD(ret = p_is_text_unicode(zeros, -1, &result));
    if (g_code != 0) {
        line("IsTextUnicode(zeros, -1 bytes, result=0xFFFF): fault=0x%08lX", g_code);
    } else {
        line("IsTextUnicode(zeros, -1 bytes, result=0xFFFF): ret=%d err=%s flags=0x%04X", ret,
             leif_of(g_err, ret == 0), (unsigned)result & 0xFFFF);
    }
}

/* The marker the count out-parameters start as, so a line shows whether
 * the call wrote them. */
#define UNSET_COUNT 0xF2F2F2F2u

/* One EnumServicesStatusExA probe whose counts print raw: the green
 * enumerations, whose counts are the machine's own service list and print
 * under [masks] in fixture.toml. */
static void enum_line(const char *what, SC_HANDLE scm, DWORD level, DWORD type, DWORD state, LPDWORD resume_in)
{
    static BYTE buf[65536];
    DWORD needed = UNSET_COUNT, returned = UNSET_COUNT, resume;
    BOOL ret;

    resume = resume_in != NULL ? *resume_in : 0;
    arm();
    ret = p_enum_services_status_ex_a(scm, level, type, state, buf, sizeof buf, &needed, &returned, &resume,
                                       NULL);
    line("%s: ret=%d err=%s needed=%lu returned=%lu resume=%lu", what, ret, leif(ret == 0), needed, returned,
         resume);
    if (resume_in != NULL) {
        *resume_in = resume;
    }
}

/* One EnumServicesStatusExA probe on a red path: the return and error, and
 * whether the call wrote the count out-parameters and moved the resume
 * handle (verdicts, so no machine-specific value prints). */
static void enum_red_line(const char *what, SC_HANDLE scm, DWORD level, DWORD type, DWORD state)
{
    static BYTE buf[65536];
    DWORD needed = UNSET_COUNT, returned = UNSET_COUNT, resume = 0;
    BOOL ret;

    arm();
    ret = p_enum_services_status_ex_a(scm, level, type, state, buf, sizeof buf, &needed, &returned, &resume,
                                       NULL);
    line("%s: ret=%d err=%s needed-written=%s returned-written=%s resume-moved=%s", what, ret, leif(ret == 0),
         yesno(needed != UNSET_COUNT), yesno(returned != UNSET_COUNT), yesno(resume != 0));
}

static void sec_svcenum(void)
{
    static BYTE big[65536];
    SC_HANDLE scm, scm_noaccess;
    DWORD resume;
    BOOL ret;

    if (!have("EnumServicesStatusExA", (void *)p_enum_services_status_ex_a)
        || !have("OpenSCManagerA", (void *)p_open_sc_manager_a)
        || !have("CloseServiceHandle", (void *)p_close_service_handle)) {
        return;
    }

    /* The SCM handle, with enumerate access. */
    arm();
    scm = p_open_sc_manager_a(NULL, NULL, SC_MANAGER_ENUMERATE_SERVICE);
    line("OpenSCManagerA(NULL, NULL, ENUMERATE): handle=%s err=%s", scm != NULL ? "yes" : "no",
         leif(scm == NULL));
    if (scm == NULL) {
        return;
    }

    /* The green enumeration at both info levels; the counts are the
     * machine's own service list and print under [masks]. Level 1 is
     * refused on Windows 2000, which the capture pins. */
    resume = 0;
    enum_line("EnumServicesStatusExA(scm, PROCESS_INFO, WIN32, ALL, 64K)", scm, SC_ENUM_PROCESS_INFO,
              SERVICE_WIN32, SERVICE_STATE_ALL, &resume);
    resume = 0;
    enum_line("EnumServicesStatusExA(scm, SERVICE_INFO, WIN32, ALL, 64K)", scm, SC_ENUM_SERVICE_INFO,
              SERVICE_WIN32, SERVICE_STATE_ALL, &resume);

    /* A bogus SCM handle. */
    enum_red_line("EnumServicesStatusExA(bogus scm, PROCESS_INFO, WIN32, ALL, 64K)", BOGUS_SCM,
                  SC_ENUM_PROCESS_INFO, SERVICE_WIN32, SERVICE_STATE_ALL);

    /* A handle opened without SC_MANAGER_ENUMERATE_SERVICE: refused. */
    arm();
    scm_noaccess = p_open_sc_manager_a(NULL, NULL, 0);
    line("OpenSCManagerA(NULL, NULL, 0): handle=%s err=%s", scm_noaccess != NULL ? "yes" : "no",
         leif(scm_noaccess == NULL));
    if (scm_noaccess != NULL) {
        enum_red_line("EnumServicesStatusExA(scm no-access, PROCESS_INFO, WIN32, ALL, 64K)", scm_noaccess,
                      SC_ENUM_PROCESS_INFO, SERVICE_WIN32, SERVICE_STATE_ALL);
        arm();
        ret = p_close_service_handle(scm_noaccess);
        line("CloseServiceHandle(scm no-access): ret=%d err=%s", ret, leif(ret == 0));
    }

    /* An invalid info level, service type and state. */
    enum_red_line("EnumServicesStatusExA(scm, level 2, WIN32, ALL, 64K)", scm, 2, SERVICE_WIN32,
                  SERVICE_STATE_ALL);
    enum_red_line("EnumServicesStatusExA(scm, PROCESS_INFO, type 0x80000000, ALL, 64K)", scm,
                  SC_ENUM_PROCESS_INFO, 0x80000000, SERVICE_STATE_ALL);
    enum_red_line("EnumServicesStatusExA(scm, PROCESS_INFO, WIN32, state 0x10, 64K)", scm, SC_ENUM_PROCESS_INFO,
                  SERVICE_WIN32, 0x10);

    /* An 8-byte buffer: ERROR_MORE_DATA, the needed size, nothing returned,
     * and what it leaves in the resume handle; then the call again with
     * that resume handle. */
    {
        static BYTE tiny[8];
        DWORD needed = 0, returned = UNSET_COUNT;

        resume = 0;
        arm();
        ret = p_enum_services_status_ex_a(scm, SC_ENUM_PROCESS_INFO, SERVICE_WIN32, SERVICE_STATE_ALL, tiny,
                                          sizeof tiny, &needed, &returned, &resume, NULL);
        line("EnumServicesStatusExA(scm, PROCESS_INFO, WIN32, ALL, 8 bytes): ret=%d err=%s needed>8=%s "
             "returned=0=%s resume-moved=%s",
             ret, leif(ret == 0), yesno(needed > 8), yesno(returned == 0), yesno(resume != 0));
        enum_line("EnumServicesStatusExA(scm, PROCESS_INFO, WIN32, ALL, 64K, resumed)", scm,
                  SC_ENUM_PROCESS_INFO, SERVICE_WIN32, SERVICE_STATE_ALL, &resume);
    }

    /* A group name no machine has. */
    {
        DWORD needed = UNSET_COUNT, returned = UNSET_COUNT;

        resume = 0;
        arm();
        ret = p_enum_services_status_ex_a(scm, SC_ENUM_PROCESS_INFO, SERVICE_WIN32, SERVICE_STATE_ALL, big,
                                          sizeof big, &needed, &returned, &resume, "F2KNoSuchGroup");
        line("EnumServicesStatusExA(scm, PROCESS_INFO, WIN32, ALL, 64K, group F2KNoSuchGroup): ret=%d err=%s "
             "returned-written=%s",
             ret, leif(ret == 0), yesno(returned != UNSET_COUNT));
    }

    /* A NULL buffer: with 0 bytes the size check answers first; with an
     * adequate size the write faults. Both guarded. */
    {
        DWORD needed = 0, returned = 0, resume2 = 0;

        GUARD(ret = p_enum_services_status_ex_a(scm, SC_ENUM_PROCESS_INFO, SERVICE_WIN32, SERVICE_STATE_ALL,
                                                NULL, 0, &needed, &returned, &resume2, NULL));
        if (g_code != 0) {
            line("EnumServicesStatusExA(scm, PROCESS_INFO, WIN32, ALL, NULL 0 bytes): fault=0x%08lX", g_code);
        } else {
            line("EnumServicesStatusExA(scm, PROCESS_INFO, WIN32, ALL, NULL 0 bytes): ret=%d err=%s needed>0=%s",
                 ret, leif_of(g_err, ret == 0), yesno(needed > 0));
        }
        resume2 = 0;
        GUARD(ret = p_enum_services_status_ex_a(scm, SC_ENUM_PROCESS_INFO, SERVICE_WIN32, SERVICE_STATE_ALL,
                                                NULL, 65536, &needed, &returned, &resume2, NULL));
        if (g_code != 0) {
            line("EnumServicesStatusExA(scm, PROCESS_INFO, WIN32, ALL, NULL 64K): fault=0x%08lX", g_code);
        } else {
            line("EnumServicesStatusExA(scm, PROCESS_INFO, WIN32, ALL, NULL 64K): ret=%d err=%s", ret,
                 leif_of(g_err, ret == 0));
        }
        /* A NULL bytes-needed pointer over an adequate buffer, guarded. */
        resume2 = 0;
        GUARD(ret = p_enum_services_status_ex_a(scm, SC_ENUM_PROCESS_INFO, SERVICE_WIN32, SERVICE_STATE_ALL,
                                                big, sizeof big, NULL, &returned, &resume2, NULL));
        if (g_code != 0) {
            line("EnumServicesStatusExA(scm, ..., NULL needed): fault=0x%08lX", g_code);
        } else {
            line("EnumServicesStatusExA(scm, ..., NULL needed): ret=%d err=%s", ret, leif_of(g_err, ret == 0));
        }
    }

    /* CloseServiceHandle on the SCM handle and on a bogus one. */
    arm();
    ret = p_close_service_handle(scm);
    line("CloseServiceHandle(scm): ret=%d err=%s", ret, leif(ret == 0));
    arm();
    ret = p_close_service_handle(BOGUS_SCM);
    line("CloseServiceHandle(bogus): ret=%d err=%s", ret, leif(ret == 0));
}

static const section_t sections[] = {
    { "username", sec_username, F2KT_ALWAYS },
    { "istext", sec_istext, F2KT_ALWAYS },
    { "svcenum", sec_svcenum, F2KT_ALWAYS },
    { NULL, NULL, 0 }
};

int main(int argc, char **argv)
{
    SetErrorMode(SEM_NOGPFAULTERRORBOX | SEM_FAILCRITICALERRORS);
    /* No static advapi32 import in this file, so the linker adds no import
     * entry and the module may not be loaded: force it in, or every lookup
     * below misses and the sections print only "not found". */
    adv = LoadLibraryA("advapi32.dll");
    p_get_user_name_w = (get_user_name_w_fn)GetProcAddress(adv, "GetUserNameW");
    p_is_text_unicode = (is_text_unicode_fn)GetProcAddress(adv, "IsTextUnicode");
    p_open_sc_manager_a = (open_sc_manager_a_fn)GetProcAddress(adv, "OpenSCManagerA");
    p_close_service_handle = (close_service_handle_fn)GetProcAddress(adv, "CloseServiceHandle");
    p_enum_services_status_ex_a = (enum_services_status_ex_a_fn)GetProcAddress(adv, "EnumServicesStatusExA");

    return run_sections("advmisc", sections, argc, argv);
}
