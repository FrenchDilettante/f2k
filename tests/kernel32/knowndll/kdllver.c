/*
 * kdllver - the knowndll fixture's local version.dll (see knowndll.c):
 * built as version.dll into its kdll subdirectory, named like the known
 * DLL. F2kKnownDllMarker says a module is this copy; GetFileVersionInfoSizeA
 * is there for kdllstat.exe's import to bind to, and answers 0.
 *
 * No C runtime and no header: DllMain is the entry point, the exports'
 * names come from kdllver.def, at a base no other module of the fixture
 * takes (F2K never relocates an image).
 *
 * Build (tests\build.bat knowndll):
 *   cl /nologo /LD /Feversion.dll kdllver.c /link /NODEFAULTLIB /ENTRY:DllMain /DEF:kdllver.def
 */

int __stdcall DllMain(void *instance, unsigned long reason, void *reserved)
{
    (void)instance;
    (void)reason;
    (void)reserved;
    return 1;
}

unsigned long __stdcall F2kKnownDllMarker(void)
{
    return 0x4B444C4CUL;
}

unsigned long __stdcall GetFileVersionInfoSizeA(const char *name, unsigned long *handle)
{
    (void)name;
    if (handle != 0) {
        *handle = 0;
    }
    return 0;
}
