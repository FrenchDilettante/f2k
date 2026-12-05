@echo off
rem Build the hellogui fixture of the user32 group, tests\user32\hellogui,
rem with the era toolchain: an MSVC 6 command prompt. tests\build.bat
rem discovers and calls this script; run directly, it builds the same.

echo === hellogui
cd /d "%~dp0"
cl /nologo hellogui.c user32.lib gdi32.lib /link /SUBSYSTEM:WINDOWS /ENTRY:WinMainCRTStartup
if errorlevel 1 (echo %~nx0: hellogui failed & exit /b 1)
del hellogui.obj
goto :eof

