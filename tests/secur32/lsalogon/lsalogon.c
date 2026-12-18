/*
 * lsalogon - secur32's logon-family LSA client stubs, on the paths that need no
 * machine state: LsaConnectUntrusted (the untrusted connection, which needs no
 * privilege), LsaLogonUser on that untrusted handle (refused at the trust check,
 * before any credential validation - no account, domain or password of the machine is
 * involved), LsaFreeReturnBuffer on NULL, LsaRegisterLogonProcess (whose status depends
 * on the capture account's SeTcbPrivilege) with LsaDeregisterLogonProcess cleaning up
 * a successful registration at once, and the NULL-argument red paths under __try.
 *
 * The types are declared here with their public layouts (ntsecapi.h / winnt.h):
 * LSA_STRING (Length, MaximumLength, Buffer), LUID (LowPart, HighPart). The LSA calls
 * return the NTSTATUS as the return value, not through the last error; the last error
 * is still armed and printed through leif() on failure (the NTSTATUS success test is
 * r >= 0), which pins that these calls leave it alone. QUOTA_LIMITS's exact layout is
 * not needed: the logon probe is expected to fail at the trust check before writing
 * it, and its storage is over-allocated either way.
 *
 * Captured on a standard administrator account (without SeTcbPrivilege, the Windows
 * 2000 default): the register block's status depends on the account's privileges. The
 * connection handle is this process's own and dies with it; a successful registration
 * is deregistered at once.
 *
 * Nothing machine-specific prints: no account names, domains or SIDs - the logon probe
 * never reaches credential validation - and the statuses print as hex, deterministic
 * for these inputs.
 *
 * Every call goes through GetProcAddress on secur32.dll (got with GetModuleHandleA, or
 * LoadLibraryA where the module is not loaded yet), so the program loads and runs where
 * secur32 or an export is missing: the section prints "not found" and stops.
 *
 * Sections (run all with no argument, or one by name):
 *
 *   connect   LsaConnectUntrusted (the return, the handle as a verdict), LsaLogonUser
 *             on the untrusted handle under __try (the trust-check refusal),
 *             LsaFreeReturnBuffer(NULL), and LsaConnectUntrusted(NULL) under __try
 *   register  LsaRegisterLogonProcess with this fixture's own process name (the
 *             return, the registration as a verdict), LsaDeregisterLogonProcess
 *             cleaning up a successful registration, and
 *             LsaRegisterLogonProcess(NULL) under __try
 *
 * Build (real Windows 2000 machine, MSVC 6; tests\build.bat lsalogon):
 *   cl /nologo /MD /I .. /DF2KT_SOURCE_CRC=0x%F2KT_CRC% lsalogon.c
 */

#include "../common/f2kt.h"

/* SECURITY_LOGON_TYPE's Interactive (ntsecapi.h's public value). */
#ifndef LOGON_INTERACTIVE
#define LOGON_INTERACTIVE 2
#endif

/* LSA_STRING and LUID, their public layouts. */
typedef struct {
    USHORT Length;
    USHORT MaximumLength;
    char *Buffer;
} lsa_string_t;

typedef struct {
    ULONG LowPart;
    LONG HighPart;
} luid_t;

/* --- the secur32 calls, through GetProcAddress ------------------------------ */

typedef LONG (WINAPI *connect_untrusted_fn)(HANDLE *);
typedef LONG (WINAPI *register_logon_fn)(lsa_string_t *, HANDLE *, ULONG *);
typedef LONG (WINAPI *deregister_logon_fn)(HANDLE);
typedef LONG (WINAPI *logon_user_fn)(HANDLE, lsa_string_t *, ULONG, ULONG, void *, ULONG,
                                     luid_t *, HANDLE *, void *, void **, ULONG *, LONG *);
typedef LONG (WINAPI *free_return_buffer_fn)(void *);

static connect_untrusted_fn p_connect_untrusted;
static register_logon_fn p_register;
static deregister_logon_fn p_deregister;
static logon_user_fn p_logon_user;
static free_return_buffer_fn p_free_return_buffer;

/* A status as printed: hex, the NTSTATUS convention. */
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

/* --- sections ---------------------------------------------------------------- */

static void sec_connect(void)
{
    HANDLE handle = NULL;
    lsa_string_t origin;
    luid_t logon_id;
    HANDLE token;
    char quotas[256];
    void *profile;
    ULONG profile_len;
    LONG sub_status;
    LONG r;

    if (!have("LsaConnectUntrusted", (void *)p_connect_untrusted) ||
        !have("LsaLogonUser", (void *)p_logon_user) ||
        !have("LsaFreeReturnBuffer", (void *)p_free_return_buffer)) {
        return;
    }

    arm();
    r = p_connect_untrusted(&handle);
    line("LsaConnectUntrusted: ret=%s err=%s handle: %s",
         stat_hex(r), leif(r < 0), yesno(r >= 0 && handle != NULL));

    if (r >= 0 && handle != NULL) {
        /* LsaLogonUser on the untrusted handle: refused at the trust check, before
         * any credential validation. Every out-parameter is valid storage; the
         * authentication information is empty. */
        origin.Length = 3;
        origin.MaximumLength = 3;
        origin.Buffer = "f2k";
        logon_id.LowPart = 0;
        logon_id.HighPart = 0;
        token = NULL;
        profile = NULL;
        profile_len = 0;
        sub_status = 0;
        __try {
            arm();
            r = p_logon_user(handle, &origin, LOGON_INTERACTIVE, 0, NULL, 0,
                             &logon_id, &token, quotas, &profile, &profile_len,
                             &sub_status);
            line("LsaLogonUser(untrusted handle): no fault ret=%s err=%s",
                 stat_hex(r), leif(r < 0));
        } __except (EXCEPTION_EXECUTE_HANDLER) {
            line("LsaLogonUser(untrusted handle): fault");
        }
    } else {
        line("LsaLogonUser(untrusted handle): skipped (connect failed)");
    }

    arm();
    r = p_free_return_buffer(NULL);
    line("LsaFreeReturnBuffer(NULL): ret=%s err=%s", stat_hex(r), leif(r < 0));

    /* Red path: a NULL argument, under __try. */
    __try {
        arm();
        r = p_connect_untrusted(NULL);
        line("LsaConnectUntrusted(NULL): no fault ret=%s err=%s",
             stat_hex(r), leif(r < 0));
    } __except (EXCEPTION_EXECUTE_HANDLER) {
        line("LsaConnectUntrusted(NULL): fault");
    }
}

static void sec_register(void)
{
    lsa_string_t name;
    HANDLE handle = NULL;
    ULONG mode = 0;
    LONG r;

    if (!have("LsaRegisterLogonProcess", (void *)p_register) ||
        !have("LsaDeregisterLogonProcess", (void *)p_deregister)) {
        return;
    }

    /* This fixture's own process name (11 units, counted, not NUL-terminated). */
    name.Length = 11;
    name.MaximumLength = 11;
    name.Buffer = "f2k-fixture";
    arm();
    r = p_register(&name, &handle, &mode);
    line("LsaRegisterLogonProcess: ret=%s err=%s registered: %s",
         stat_hex(r), leif(r < 0), yesno(r >= 0 && handle != NULL));

    if (r >= 0 && handle != NULL) {
        /* Cleanup at once: the registration is this process's own state. */
        arm();
        r = p_deregister(handle);
        line("LsaDeregisterLogonProcess (cleanup): ret=%s err=%s",
             stat_hex(r), leif(r < 0));
    } else {
        line("LsaDeregisterLogonProcess (cleanup): skipped (not registered)");
    }

    /* Red path: a NULL name, under __try. */
    handle = NULL;
    __try {
        arm();
        r = p_register(NULL, &handle, &mode);
        line("LsaRegisterLogonProcess(NULL name): no fault ret=%s err=%s",
             stat_hex(r), leif(r < 0));
    } __except (EXCEPTION_EXECUTE_HANDLER) {
        line("LsaRegisterLogonProcess(NULL name): fault");
    }
}

/* --- main -------------------------------------------------------------------- */

static const section_t sections[] = {
    { "connect", sec_connect, F2KT_ALWAYS },
    { "register", sec_register, F2KT_ALWAYS },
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
        p_connect_untrusted = (connect_untrusted_fn)GetProcAddress(sec, "LsaConnectUntrusted");
        p_register = (register_logon_fn)GetProcAddress(sec, "LsaRegisterLogonProcess");
        p_deregister = (deregister_logon_fn)GetProcAddress(sec, "LsaDeregisterLogonProcess");
        p_logon_user = (logon_user_fn)GetProcAddress(sec, "LsaLogonUser");
        p_free_return_buffer = (free_return_buffer_fn)GetProcAddress(sec, "LsaFreeReturnBuffer");
    }
    return run_sections("lsalogon", sections, argc, argv);
}
