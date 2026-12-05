@echo off
rem Build the resource fixture of the kernel32 group, tests\kernel32\resource,
rem with the era toolchain: an MSVC 6 command prompt. tests\build.bat
rem discovers and calls this script; run directly, it builds the same.

rem resource's resources: rc compiles resource.rc into resource.res,
rem which links into the program, with user32 for LoadString; /MD.

echo === resource
cd /d "%~dp0"
for %%I in (rc.exe) do if "%%~$PATH:I"=="" (
    echo %~nx0: rc.exe not found on PATH - resource needs the resource compiler
    exit /b 1
)
call ..\..\common\stamp.bat resource.c
rc resource.rc
if errorlevel 1 (echo %~nx0: resource's rc failed & exit /b 1)
cl /nologo /MD /I .. /DF2KT_SOURCE_CRC=0x%F2KT_CRC% resource.c resource.res user32.lib
if errorlevel 1 (echo %~nx0: resource failed & exit /b 1)
del resource.obj resource.res
goto :eof

