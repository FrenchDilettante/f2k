@echo off
rem Rebuild the corpus tests with the era toolchain. Run from a command
rem prompt with the MSVC 6 compiler on PATH (for example the Visual
rem Studio command prompt, or after calling vcvars32.bat).
rem
rem Every fixture owns its build script, tests\<dll>\<name>\build.bat,
rem which builds inside its own directory (the fixtures are grouped by
rem the DLL they exercise); this script only discovers them: with no
rem arguments it builds every fixture that owns one, group by group,
rem stopping at the first failure. With arguments it builds only those
rem named - a fixture's name (found in any group) or a group's name (all
rem its fixtures), in the order given; an unknown name fails with "no
rem such fixture or group".
rem
rem The fixtures built on common\f2kt.h stamp their source with
rem common\srcsum.exe (common\stamp.bat, called by their build.bat; they
rem include the header as "../common/f2kt.h": /I .. finds it), so
rem common\srcsum.exe is built here first if it is missing.
rem
rem The kernel-mode fixtures (ntoskrnl\drvload) need the Windows 2000
rem DDK: run from its build environment (BASEDIR set); a full build
rem outside it skips them, saying so, and naming one there fails.

setlocal
cd /d "%~dp0"

rem The `where` command does not exist on Windows 2000: search PATH
rem the old way instead.

for %%I in (cl.exe) do if "%%~$PATH:I"=="" (
    echo build.bat: cl.exe not found on PATH - run from an MSVC command prompt
    exit /b 1
)

if not exist common\srcsum.exe call :srcsum
if errorlevel 1 exit /b 1

if not "%~1"=="" goto some

rem No arguments: every fixture that owns a build.bat, stopping at the
rem first failure. F2KT_ALL tells the kernel-mode fixtures' scripts that
rem this is a full build, which outside the DDK's environment skips
rem them instead of failing.
set F2KT_ALL=yes
for /d %%G in (*) do for /d %%F in (%%G\*) do if exist %%F\build.bat (
    call %%F\build.bat
    if errorlevel 1 exit /b 1
    cd /d "%~dp0"
)
echo All tests built.
exit /b 0

rem Arguments (build.bat dll, build.bat threads files, build.bat
rem kernel32): every name resolved first, then each built in turn,
rem stopping at the first failure.
:some
for %%A in (%*) do (
    call :resolve %%A
    if errorlevel 1 exit /b 1
)
for %%A in (%*) do (
    call :build %%A
    if errorlevel 1 exit /b 1
    echo %%A built.
)
exit /b 0

rem Resolve %1: a fixture's directory, <group>\<name> (found by scanning
rem the group directories for its build.bat), into F2KT_DIR, or a group's
rem name (a directory holding fixtures with a build.bat) into
rem F2KT_GROUP. An unknown name fails, saying so.
:resolve
set F2KT_DIR=
set F2KT_GROUP=
for /d %%G in (*) do if exist "%%G\%~1\build.bat" set F2KT_DIR=%%G\%~1
if not defined F2KT_DIR for /d %%G in (*) do if /I "%%~nxG"=="%~1" if exist "%%G\*\build.bat" set F2KT_GROUP=%%G
if not defined F2KT_DIR if not defined F2KT_GROUP (
    echo build.bat: no such fixture or group %~1
    exit /b 1
)
exit /b 0

rem Build one resolved argument: a group runs all its fixtures, a
rem fixture its own build.bat.
:build
call :resolve %1
if errorlevel 1 exit /b 1
if defined F2KT_GROUP (
    for /d %%F in (%F2KT_GROUP%\*) do if exist %%F\build.bat (
        call %%F\build.bat
        if errorlevel 1 exit /b 1
    )
) else (
    call %F2KT_DIR%\build.bat
    if errorlevel 1 exit /b 1
)
cd /d "%~dp0"
exit /b 0

rem The source-stamp tool: the fixtures built on common\f2kt.h carry
rem the CRC of their source and the header (F2KT_SOURCE_CRC, see f2kt.h).
:srcsum
echo === srcsum
cd common
cl /nologo srcsum.c
if errorlevel 1 (echo build.bat: srcsum failed & exit /b 1)
del srcsum.obj
cd ..
goto :eof
