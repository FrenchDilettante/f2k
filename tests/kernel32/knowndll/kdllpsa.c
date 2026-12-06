/*
 * kdllpsa - the knowndll fixture's local psapi.dll (see knowndll.c):
 * built as psapi.dll into its kdll subdirectory, named like a system DLL
 * that is no known DLL. F2kKnownDllMarker says a module is this copy.
 *
 * No C runtime and no header: DllMain is the entry point, the export's
 * name comes from kdllpsa.def, at a base no other module of the fixture
 * takes (F2K never relocates an image).
 *
 * Build (tests\build.bat knowndll):
 *   cl /nologo /LD /Fepsapi.dll kdllpsa.c /link /NODEFAULTLIB /ENTRY:DllMain /DEF:kdllpsa.def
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
