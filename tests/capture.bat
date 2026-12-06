@echo off
rem Capture the real-machine output of the sectioned corpus fixtures.
rem
rem Run from a command prompt after build.bat, from a FAT32 volume where
rem possible (see kernel32\files\files.c). Every section runs as its own
rem process, as the F2K suite runs it; each fixture's output.txt collects
rem blocks of
rem
rem   >>> <command line>
rem   <the program's output>
rem   <<< exit code=<ERRORLEVEL>
rem
rem ERRORLEVEL is signed: an NTSTATUS exit code such as 0xC0000005 shows as
rem -1073741819. Each output.txt starts with a header - the OS build (ver)
rem and the source stamp the binary carries (<fixture>.exe --source, see
rem common\f2kt.h) - which the parser skips; nothing machine- or
rem date-specific is written, so recapturing gives the same file.
rem
rem The fixtures built on common\f2kt.h list their own sections
rem (<fixture>.exe --list): every one is captured but the interactive ones
rem (runtime console, ctrl keys), whose output needs a console or keys
rem pressed: capture those by hand into the fixture's overrides.txt. Run
rem after build.bat: the binaries it builds list their sections; older
rem ones do not.
rem
rem Each fixture runs in its own directory, <dll>\<name> (the fixtures are
rem grouped by the DLL they exercise), and owns its capture: a fixture
rem with a capture.bat beside its program is captured by that script (the
rem special ones - bare's modes, runtime's and crt's args block, spawn's
rem overlay block, hellomd, files' data-tree setup, the kernel-mode
rem drvload); every other fixture is captured by this script's default:
rem its sections if its program lists them (<name>.exe built on
rem common\f2kt.h), or its one script block if it is a cmd fixture
rem (<name>.cmd, run by a cmd.exe of its own). The smoke fixtures
rem (exit0, ret0, hello) and the hand-captured hellogui are not captured.
rem
rem With no arguments the full capture runs, the groups in a fixed order
rem with the kernel-mode groups (ntoskrnl and hal: their drivers need
rem an administrator's account, SeLoadDriverPrivilege, and a driver's
rem mistake stops the machine) last. With arguments only those named are
rem recaptured - a fixture's name (found in any group) or a group's name
rem (all its fixtures), in the order given; an unknown name fails with
rem "no such fixture or group".
rem
rem This file keeps CRLF line endings: cmd's label search misreads
rem LF-only batch files. Every redirection leads its command: cmd reads
rem a digit after "=" and before ">>" as a handle number, so a trailing
rem "exit code=0>> output.txt" would lose the line.

setlocal
cd /d "%~dp0"

if not "%~1"=="" goto some

rem The full capture: each group's fixture directories in turn, the
rem kernel-mode groups (ntoskrnl, hal) last.
for %%G in (core kernel32 user32 gdi32 advapi32 ntdll crt cmd ntoskrnl hal) do (
    for /d %%F in (%%G\*) do (
        call :dir %%F
        if errorlevel 1 exit /b 1
        cd /d "%~dp0"
    )
)

echo Captured. Run "kernel32\runtime\runtime.exe console" in an interactive console
echo by hand, into kernel32\runtime\overrides.txt, and "kernel32\ctrl\ctrl.exe keys"
echo with its keys pressed, into kernel32\ctrl\overrides.txt.
exit /b 0

rem Arguments (capture.bat dll, capture.bat threads files, capture.bat
rem cmd): every name resolved first, then each recaptured in turn.
:some
for %%A in (%*) do (
    call :resolve %%A
    if errorlevel 1 exit /b 1
)
for %%A in (%*) do (
    call :one %%A
    if errorlevel 1 exit /b 1
    echo Captured %%A.
)
exit /b 0

rem Resolve %1 like build.bat does: a fixture's directory - one holding
rem its capture.bat, its <name>.cmd, or its <name>.exe built on
rem common\f2kt.h - into F2KT_DIR, or a group's name (a directory holding
rem captured fixtures) into F2KT_GROUP. An unknown name fails, saying so.
:resolve
set F2KT_DIR=
set F2KT_GROUP=
for /d %%G in (*) do if exist "%%G\%~1\capture.bat" set F2KT_DIR=%%G\%~1
if not defined F2KT_DIR for /d %%G in (*) do if exist "%%G\%~1\%~1.cmd" set F2KT_DIR=%%G\%~1
if not defined F2KT_DIR for /d %%G in (*) do if exist "%%G\%~1\%~1.exe" (
    findstr /m /l /c:"../common/f2kt.h" "%%G\%~1\%~1.c" "%%G\%~1\%~1.cpp" > nul 2>&1
    if not errorlevel 1 set F2KT_DIR=%%G\%~1
)
if not defined F2KT_DIR for /d %%G in (*) do if /I "%%~nxG"=="%~1" (
    if exist "%%G\*\capture.bat" set F2KT_GROUP=%%G
    if exist "%%G\*\*.cmd" set F2KT_GROUP=%%G
    if exist "%%G\*\*.exe" set F2KT_GROUP=%%G
)
if not defined F2KT_DIR if not defined F2KT_GROUP (
    echo capture.bat: no such fixture or group %~1
    exit /b 1
)
exit /b 0

rem Recapture one resolved argument: a group's every fixture, or the one
rem fixture's directory.
:one
call :resolve %1
if errorlevel 1 exit /b 1
if defined F2KT_GROUP (
    for /d %%F in (%F2KT_GROUP%\*) do (
        call :dir %%F
        if errorlevel 1 exit /b 1
        cd /d "%~dp0"
    )
) else (
    call :dir %F2KT_DIR%
    if errorlevel 1 exit /b 1
)
cd /d "%~dp0"
exit /b 0

rem Capture one fixture directory, %1 = <group>\<name>: its own
rem capture.bat if it has one, else the default below. A directory
rem without a fixture.toml is not a fixture.
:dir
if not exist "%1\fixture.toml" exit /b 0
if exist "%1\capture.bat" (
    call "%1\capture.bat"
    if errorlevel 1 exit /b 1
    exit /b 0
)
if exist "%1\%~nx1.exe" (
    findstr /m /l /c:"../common/f2kt.h" "%1\%~nx1.c" "%1\%~nx1.cpp" > nul 2>&1
    if not errorlevel 1 (
        call :listed %1
        if errorlevel 1 exit /b 1
    )
    rem every path exits with an explicit code: cmd keeps a failed
    rem findstr's errorlevel, which the caller would read as a failure
    exit /b 0
)
if exist "%1\%~nx1.cmd" (
    call :script %1
    if errorlevel 1 exit /b 1
)
exit /b 0

rem The default capture of a fixture built on common\f2kt.h, %1 =
rem <group>\<name>: every section its program lists.
:listed
echo === %~nx1
cd /d %1
call :header %~nx1
call :sections %~nx1.exe
cd /d "%~dp0"
goto :eof

rem Start the fixture's output.txt afresh with its header: the OS build
rem (ver) and the source stamp the binary carries (%1.exe --source;
rem "nostamp" as %2: the binary has none). Run from the fixture's
rem directory. Nothing machine- or date-specific is written, so a
rem recapture gives the same file. ver itself prints a leading
rem blank line; for /f skips empty lines, so only its one line lands.
:header
if exist output.txt del output.txt
for /f "delims=" %%V in ('ver') do >> output.txt echo %%V
if not "%~2"=="nostamp" >> output.txt %~1.exe --source
goto :eof

rem Capture a script fixture, %1 = cmd\<name>: one block, the script run
rem by a cmd.exe of its own (cmd /c, as F2K's harness runs it) from its
rem directory, its standard output and error into output.txt in order.
rem spawnkid.exe and pipekid.exe, the spawn and pipe fixtures' companions,
rem are copied beside it for the run and deleted after: on F2K the
rem scripts run from \\CORPUS, where they sit. Nothing is captured unless
rem command extensions are on.
:script
call :extensions
if errorlevel 1 exit /b 1
cd /d %1
call :header %~nx1 nostamp
copy ..\..\kernel32\spawn\spawnkid.exe . > nul
copy ..\..\kernel32\pipe\pipekid.exe . > nul
call :cap cmd /c %~nx1.cmd
del spawnkid.exe
del pipekid.exe
cd /d "%~dp0"
goto :eof

rem Whether a cmd.exe started afresh, as each script's is, runs with
rem command extensions on, Windows 2000's default (no EnableExtensions of
rem 0 under HKLM's or HKCU's Software\Microsoft\Command Processor): only
rem then does it expand CMDEXTVERSION. for /f runs its command by such a
rem cmd.exe. The scripts also expect no AutoRun command there.
:extensions
set F2KT_EXT=
for /f %%V in ('echo %%CMDEXTVERSION%%') do set F2KT_EXT=%%V
if not "%F2KT_EXT%"=="%%CMDEXTVERSION%%" if not "%F2KT_EXT%"=="" exit /b 0
echo capture.bat: cmd.exe starts with command extensions off (EnableExtensions
echo under Software\Microsoft\Command Processor): the scripts are captured
echo with them on, Windows 2000's default.
exit /b 1

rem Capture every section %1 lists (%1 --list), but the interactive ones
rem and the one named %2 (captured by the caller with its own arguments).
:sections
set F2KT_SKIP=%2
for /f "tokens=1,2" %%S in ('%1 --list') do if "%%T"=="" if not "%%S"=="%F2KT_SKIP%" call :cap %1 %%S
goto :eof

rem Run one command line, appending its block to output.txt.
:cap
>> output.txt echo ^>^>^> %*
>> output.txt 2>&1 %*
>> output.txt echo ^<^<^< exit code=%ERRORLEVEL%
goto :eof
