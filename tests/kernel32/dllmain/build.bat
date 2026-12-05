@echo off
rem Build the dllmain fixture of the kernel32 group, tests\kernel32\dllmain,
rem with the era toolchain: an MSVC 6 command prompt. tests\build.bat
rem discovers and calls this script; run directly, it builds the same.

rem dllmain's companion DLLs build first, each with no C runtime and
rem DllMain its entry point, at the base its .def names (F2K never
rem relocates an image), f2kbase.dll first (the others import it), then
rem f2kdep.dll (f2kdyn.dll imports it); f2ksub.dll goes into dllsub\.
rem The program links against f2kbase.lib and f2kmid.lib.

echo === dllmain
cd /d "%~dp0"
cl /nologo /LD f2kbase.c /link /NODEFAULTLIB /ENTRY:DllMain /DEF:f2kbase.def kernel32.lib
if errorlevel 1 (echo %~nx0: f2kbase failed & exit /b 1)
cl /nologo /LD f2kdep.c /link /NODEFAULTLIB /ENTRY:DllMain /DEF:f2kdep.def kernel32.lib f2kbase.lib
if errorlevel 1 (echo %~nx0: f2kdep failed & exit /b 1)
cl /nologo /LD f2kmid.c /link /NODEFAULTLIB /ENTRY:DllMain /DEF:f2kmid.def kernel32.lib f2kbase.lib
if errorlevel 1 (echo %~nx0: f2kmid failed & exit /b 1)
cl /nologo /LD f2kdyn.c /link /NODEFAULTLIB /ENTRY:DllMain /DEF:f2kdyn.def kernel32.lib f2kbase.lib f2kdep.lib
if errorlevel 1 (echo %~nx0: f2kdyn failed & exit /b 1)
cl /nologo /LD f2kfail.c /link /NODEFAULTLIB /ENTRY:DllMain /DEF:f2kfail.def kernel32.lib f2kbase.lib
if errorlevel 1 (echo %~nx0: f2kfail failed & exit /b 1)
cl /nologo /LD f2ksub.c /link /NODEFAULTLIB /ENTRY:DllMain /DEF:f2ksub.def kernel32.lib f2kbase.lib
if errorlevel 1 (echo %~nx0: f2ksub failed & exit /b 1)
if not exist dllsub mkdir dllsub
move /y f2ksub.dll dllsub\ > nul
call ..\..\common\stamp.bat dllmain.c
cl /nologo /I .. /DF2KT_SOURCE_CRC=0x%F2KT_CRC% dllmain.c f2kbase.lib f2kmid.lib
if errorlevel 1 (echo %~nx0: dllmain failed & exit /b 1)
del *.obj *.lib *.exp
goto :eof

