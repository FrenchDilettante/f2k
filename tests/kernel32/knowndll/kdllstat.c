/*
 * kdllstat - the knowndll fixture's static-import child (see knowndll.c).
 *
 * It imports version.dll's GetFileVersionInfoSizeA, never calling it, and
 * exits with what the import bound to, as knowndll.c's mask: 1 loaded,
 * 2 from the system directory, 4 from the program's own directory, 8 the
 * module exports F2kKnownDllMarker (the fixture's local copy). knowndll
 * copies it into its kdll subdirectory, beside the local version.dll, and
 * runs it there. No C runtime: KidMain is the entry point.
 *
 * Build (tests\build.bat knowndll, after version.dll, whose version.lib
 * it links against):
 *   cl /nologo kdllstat.c /link /NODEFAULTLIB /ENTRY:KidMain /SUBSYSTEM:CONSOLE kernel32.lib version.lib
 */

#define WIN32_LEAN_AND_MEAN
#include <windows.h>
#include <winver.h>

/* Keeps the import: its address taken, the function never called. */
FARPROC volatile kdll_keep;

/* The directory part of `path`, cut in place at its last backslash. */
static void cut_dir(char *path)
{
    int i;
    int cut = 0;

    for (i = 0; path[i] != '\0'; i++) {
        if (path[i] == '\\') {
            cut = i;
        }
    }
    path[cut] = '\0';
}

void WINAPI KidMain(void)
{
    char own[MAX_PATH];
    char sys[MAX_PATH];
    char path[MAX_PATH];
    HMODULE h;
    DWORD bits = 0;

    kdll_keep = (FARPROC)GetFileVersionInfoSizeA;
    GetModuleFileNameA(NULL, own, MAX_PATH);
    cut_dir(own);
    GetSystemDirectoryA(sys, MAX_PATH);
    h = GetModuleHandleA("version.dll");
    if (h != NULL) {
        bits = 1;
        if (GetModuleFileNameA(h, path, MAX_PATH) > 0) {
            cut_dir(path);
            if (lstrcmpiA(path, sys) == 0) {
                bits |= 2;
            }
            if (lstrcmpiA(path, own) == 0) {
                bits |= 4;
            }
        }
        if (GetProcAddress(h, "F2kKnownDllMarker") != NULL) {
            bits |= 8;
        }
    }
    ExitProcess(bits);
}
