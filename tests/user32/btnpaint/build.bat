@echo off
rem Build the btnpaint fixture of the user32 group, tests\user32\btnpaint,
rem with the era toolchain: an MSVC 6 command prompt. tests\build.bat
rem discovers and calls this script; run directly, it builds the same.
rem Every export is resolved at runtime through GetProcAddress (LoadLibraryA
rem first, GetModuleHandleA as the fallback), so no user32/gdi32 import is
rem linked: the fixture still runs where F2K lacks an export.

echo === btnpaint
cd /d "%~dp0"
call ..\..\common\stamp.bat btnpaint.c
cl /nologo /MD /I .. /DF2KT_SOURCE_CRC=0x%F2KT_CRC% btnpaint.c
if errorlevel 1 (echo %~nx0: btnpaint failed ^& exit /b 1)
del btnpaint.obj
goto :eof
