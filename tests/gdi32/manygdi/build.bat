@echo off
rem Build the manygdi fixture of the gdi32 group, tests\gdi32\manygdi,
rem with the era toolchain: an MSVC 6 command prompt. tests\build.bat
rem discovers and calls this script; run directly, it builds the same.

echo === manygdi
cd /d "%~dp0"
call ..\..\common\stamp.bat manygdi.c
cl /nologo /I .. /DF2KT_SOURCE_CRC=0x%F2KT_CRC% manygdi.c user32.lib gdi32.lib
if errorlevel 1 (echo %~nx0: manygdi failed & exit /b 1)
del manygdi.obj
goto :eof

