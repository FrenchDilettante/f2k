@echo off
rem Build the knowndll fixture of the kernel32 group, tests\kernel32\knowndll,
rem with the era toolchain: an MSVC 6 command prompt. tests\build.bat
rem discovers and calls this script; run directly, it builds the same.

rem knowndll's local DLLs build first, each with no C runtime and its
rem own .def (kdllver.c to version.dll, kdllpsa.c to psapi.dll), then the
rem companion program kdllstat.exe (no C runtime, its own entry point);
rem the DLLs move into the kdll subdirectory beside it, where the
rem sections' copies of programs find them.

echo === knowndll
cd /d "%~dp0"
cl /nologo /LD /Feversion.dll kdllver.c /link /NODEFAULTLIB /ENTRY:DllMain /DEF:kdllver.def
if errorlevel 1 (echo %~nx0: kdllver failed & exit /b 1)
cl /nologo /LD /Fepsapi.dll kdllpsa.c /link /NODEFAULTLIB /ENTRY:DllMain /DEF:kdllpsa.def
if errorlevel 1 (echo %~nx0: kdllpsa failed & exit /b 1)
cl /nologo kdllstat.c /link /NODEFAULTLIB /ENTRY:KidMain /SUBSYSTEM:CONSOLE kernel32.lib version.lib
if errorlevel 1 (echo %~nx0: kdllstat failed & exit /b 1)
if not exist kdll mkdir kdll
move /y version.dll kdll\ > nul
move /y psapi.dll kdll\ > nul
call ..\..\common\stamp.bat knowndll.c
cl /nologo /I .. /DF2KT_SOURCE_CRC=0x%F2KT_CRC% knowndll.c
if errorlevel 1 (echo %~nx0: knowndll failed & exit /b 1)
del *.obj *.lib *.exp
goto :eof
