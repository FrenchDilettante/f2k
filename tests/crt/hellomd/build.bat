@echo off
rem Build the hellomd fixture of the crt group, tests\crt\hellomd,
rem with the era toolchain: an MSVC 6 command prompt. tests\build.bat
rem discovers and calls this script; run directly, it builds the same.

rem The crt fixtures build with /MD: their C runtime is msvcrt.dll's,
rem as cmd.exe's is. hellomd is core\hello\hello.c (hellomd.c includes
rem it), with no source stamp, as hello has none.

echo === hellomd
cd /d "%~dp0"
cl /nologo /MD hellomd.c
if errorlevel 1 (echo %~nx0: hellomd failed & exit /b 1)
del hellomd.obj
goto :eof

