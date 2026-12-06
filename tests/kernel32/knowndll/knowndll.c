/*
 * knowndll - which copy of a DLL loads when the program's own directory
 * holds a DLL named like a known DLL (one the session manager listed
 * under HKLM\...\Session Manager\KnownDLLs and mapped into \KnownDlls at
 * boot): Windows 2000's loader takes a known DLL's section, so the
 * system's copy wins over the program's directory, where any other DLL
 * is found first in the program's directory.
 *
 * The fixture's kdll subdirectory holds two DLLs built beside it with no
 * C runtime: version.dll (named like the known DLL version.dll; from
 * kdllver.c) and psapi.dll (named like a system DLL that is no known
 * DLL; from kdllpsa.c). Both export F2kKnownDllMarker, which the
 * system's copies do not, so a module's exports say whose it is; the
 * local version.dll also exports GetFileVersionInfoSizeA, the one import
 * of kdllstat.exe.
 *
 * Each section copies a program into kdll (this one as KDLLRUN.EXE, or
 * kdllstat.exe as KDLLSTAT.EXE), runs it there, so that kdll is its
 * program's directory, and deletes the copy once it has ended. The child
 * prints nothing: its exit code says what it loaded, a mask of
 *   1  loaded
 *   2  from the system directory
 *   4  from the program's own directory (kdll)
 *   8  the module exports F2kKnownDllMarker (the local copy)
 * and, for fullpath's second load, the same mask shifted left by 4, and
 * 0x100 when both loads gave the same module. A path never prints, only
 * those relations.
 *
 * Sections (run all with no argument, or one by name):
 *
 *   byname    LoadLibraryA("version.dll")
 *   noext     LoadLibraryA("VERSION"): no extension, another case
 *   wide      LoadLibraryW(L"version.dll")
 *   static    kdllstat.exe, which imports version.dll: the module its
 *             import bound to
 *   notknown  LoadLibraryA("psapi.dll"), a system DLL that is no known DLL
 *   fullpath  LoadLibraryA of the local version.dll by its full path, then
 *             LoadLibraryA("version.dll") by name in the same process
 *
 * The child is this program, `knowndll kid <section>`: not a section.
 *
 * Build (real Windows 2000 machine, MSVC 6; tests\build.bat knowndll):
 *   cl /nologo /LD /Feversion.dll kdllver.c /link /NODEFAULTLIB /ENTRY:DllMain /DEF:kdllver.def
 *   cl /nologo /LD /Fepsapi.dll kdllpsa.c /link /NODEFAULTLIB /ENTRY:DllMain /DEF:kdllpsa.def
 *   cl /nologo kdllstat.c /link /NODEFAULTLIB /ENTRY:KidMain /SUBSYSTEM:CONSOLE kernel32.lib version.lib
 *   cl /nologo /I .. /DF2KT_SOURCE_CRC=0x%F2KT_CRC% knowndll.c
 *   (version.dll and psapi.dll then go into kdll\)
 */

#include "../common/f2kt.h"

#define KD_LOADED 0x01
#define KD_SYSTEM 0x02
#define KD_OWN 0x04
#define KD_MARKER 0x08
#define KD_SECOND 4                 /* the second load's mask, shifted */
#define KD_SAME 0x100

#define MARKER "F2kKnownDllMarker"

static char own_dir[MAX_PATH];      /* this program's directory */
static char sys_dir[MAX_PATH];      /* GetSystemDirectoryA's */

/* The directory part of `path` (no final backslash) into `out`. */
static void dir_of(const char *path, char *out)
{
    int i;
    int cut = 0;

    lstrcpynA(out, path, MAX_PATH);
    for (i = 0; out[i] != '\0'; i++) {
        if (out[i] == '\\') {
            cut = i;
        }
    }
    out[cut] = '\0';
}

static void find_dirs(void)
{
    char self[MAX_PATH];

    GetModuleFileNameA(NULL, self, MAX_PATH);
    dir_of(self, own_dir);
    GetSystemDirectoryA(sys_dir, MAX_PATH);
}

/* --- the child ----------------------------------------------------- */

/* What a loaded module is, as the exit code's mask. */
static DWORD describe(HMODULE h)
{
    char path[MAX_PATH];
    char dir[MAX_PATH];
    DWORD bits;

    if (h == NULL) {
        return 0;
    }
    bits = KD_LOADED;
    if (GetModuleFileNameA(h, path, MAX_PATH) > 0) {
        dir_of(path, dir);
        if (lstrcmpiA(dir, sys_dir) == 0) {
            bits |= KD_SYSTEM;
        }
        if (lstrcmpiA(dir, own_dir) == 0) {
            bits |= KD_OWN;
        }
    }
    if (GetProcAddress(h, MARKER) != NULL) {
        bits |= KD_MARKER;
    }
    return bits;
}

static int kid(const char *what)
{
    char path[MAX_PATH];
    HMODULE first;
    HMODULE second;
    DWORD bits;

    if (strcmp(what, "byname") == 0) {
        return (int)describe(LoadLibraryA("version.dll"));
    }
    if (strcmp(what, "noext") == 0) {
        return (int)describe(LoadLibraryA("VERSION"));
    }
    if (strcmp(what, "wide") == 0) {
        return (int)describe(LoadLibraryW(L"version.dll"));
    }
    if (strcmp(what, "notknown") == 0) {
        return (int)describe(LoadLibraryA("psapi.dll"));
    }
    if (strcmp(what, "fullpath") == 0) {
        _snprintf(path, sizeof path - 1, "%s\\version.dll", own_dir);
        path[sizeof path - 1] = '\0';
        first = LoadLibraryA(path);
        second = LoadLibraryA("version.dll");
        bits = describe(first) | (describe(second) << KD_SECOND);
        if (first != NULL && first == second) {
            bits |= KD_SAME;
        }
        return (int)bits;
    }
    return 0x200;
}

/* --- the program --------------------------------------------------- */

/* The mask as printed. */
static const char *mask_text(DWORD bits)
{
    static char bufs[2][160];
    static int next;
    char *b = bufs[next++ & 1];

    sprintf(b, "loaded %s, the system directory's %s, the program's directory's %s, the local marker %s",
            yesno(bits & KD_LOADED), yesno(bits & KD_SYSTEM), yesno(bits & KD_OWN), yesno(bits & KD_MARKER));
    return b;
}

/* Copy `program` (NULL: this one) into kdll as `copy_name`, run it there
 * with `arguments` and wait for it; delete the copy. Returns whether it
 * ran (printing why not), its exit code in *code. */
static int run_in_kdll(const char *program, const char *copy_name, const char *arguments, DWORD *code)
{
    char source[MAX_PATH];
    char copy[MAX_PATH];
    char command[MAX_PATH + 64];
    STARTUPINFOA si;
    PROCESS_INFORMATION pi;
    int tries;

    if (program == NULL) {
        GetModuleFileNameA(NULL, source, MAX_PATH);
    } else {
        _snprintf(source, sizeof source - 1, "%s\\%s", own_dir, program);
        source[sizeof source - 1] = '\0';
    }
    _snprintf(copy, sizeof copy - 1, "%s\\kdll\\%s", own_dir, copy_name);
    copy[sizeof copy - 1] = '\0';
    arm();
    if (!CopyFileA(source, copy, FALSE)) {
        line("CopyFile into kdll: ret=0 err=%s", leif(1));
        return 0;
    }
    _snprintf(command, sizeof command - 1, "\"%s\" %s", copy, arguments);
    command[sizeof command - 1] = '\0';
    memset(&si, 0, sizeof si);
    si.cb = sizeof si;
    arm();
    if (!CreateProcessA(copy, command, NULL, NULL, FALSE, 0, NULL, NULL, &si, &pi)) {
        line("CreateProcess of the copy in kdll: ret=0 err=%s", leif(1));
        DeleteFileA(copy);
        return 0;
    }
    *code = 0xFFFFFFFFu;
    if (WaitForSingleObject(pi.hProcess, WAIT_MS) == WAIT_OBJECT_0) {
        GetExitCodeProcess(pi.hProcess, code);
    } else {
        TerminateProcess(pi.hProcess, 0xFFFFFFFFu);
        WaitForSingleObject(pi.hProcess, WAIT_MS);
    }
    CloseHandle(pi.hThread);
    CloseHandle(pi.hProcess);
    for (tries = 0; tries < 20 && !DeleteFileA(copy); tries++) {
        Sleep(100);
    }
    return 1;
}

/* Run `knowndll kid <what>` from kdll; print its first mask. */
static void load_case(const char *what, const char *call)
{
    char arguments[64];
    DWORD code;

    _snprintf(arguments, sizeof arguments - 1, "kid %s", what);
    arguments[sizeof arguments - 1] = '\0';
    if (!run_in_kdll(NULL, "kdllrun.exe", arguments, &code)) {
        return;
    }
    if (code > 0xFF) {
        line("%s from kdll: exit code 0x%08lX", call, code);
        return;
    }
    line("%s from kdll: %s", call, mask_text(code));
}

static void sec_byname(void)
{
    load_case("byname", "LoadLibraryA(\"version.dll\")");
}

static void sec_noext(void)
{
    load_case("noext", "LoadLibraryA(\"VERSION\")");
}

static void sec_wide(void)
{
    load_case("wide", "LoadLibraryW(L\"version.dll\")");
}

static void sec_notknown(void)
{
    load_case("notknown", "LoadLibraryA(\"psapi.dll\")");
}

static void sec_static(void)
{
    DWORD code;

    if (!run_in_kdll("kdllstat.exe", "kdllstat.exe", "", &code)) {
        return;
    }
    if (code > 0xFF) {
        line("kdllstat.exe's import of version.dll from kdll: exit code 0x%08lX", code);
        return;
    }
    line("kdllstat.exe's import of version.dll from kdll: %s", mask_text(code));
}

static void sec_fullpath(void)
{
    DWORD code;

    if (!run_in_kdll(NULL, "kdllrun.exe", "kid fullpath", &code)) {
        return;
    }
    if (code > 0x1FF) {
        line("fullpath from kdll: exit code 0x%08lX", code);
        return;
    }
    line("LoadLibraryA(<kdll>\\version.dll): %s", mask_text(code & 0xF));
    line("then LoadLibraryA(\"version.dll\"): %s", mask_text((code >> KD_SECOND) & 0xF));
    line("the same module both times: %s", yesno(code & KD_SAME));
}

/* --- main ---------------------------------------------------------- */

static const section_t sections[] = {
    { "byname", sec_byname, F2KT_ALWAYS },
    { "noext", sec_noext, F2KT_ALWAYS },
    { "wide", sec_wide, F2KT_ALWAYS },
    { "static", sec_static, F2KT_ALWAYS },
    { "notknown", sec_notknown, F2KT_ALWAYS },
    { "fullpath", sec_fullpath, F2KT_ALWAYS },
    { NULL, NULL, 0 }
};

int main(int argc, char **argv)
{
    SetErrorMode(SEM_NOGPFAULTERRORBOX | SEM_FAILCRITICALERRORS);
    find_dirs();
    if (argc >= 3 && strcmp(argv[1], "kid") == 0) {
        return kid(argv[2]);
    }
    return run_sections("knowndll", sections, argc, argv);
}
