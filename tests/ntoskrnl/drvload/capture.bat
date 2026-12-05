@echo off
rem Capture the kernel-mode fixture drvload: each section's program loads
rem its driver (drvload.sys, beside it), runs the section in it and
rem unloads it, so this needs an administrator's account
rem (SeLoadDriverPrivilege); a driver's mistake stops the machine.
rem tests\capture.bat runs the ntoskrnl group last in the full capture.
setlocal
cd /d "%~dp0"

echo === drvload
if exist output.txt del output.txt
for /f "delims=" %%V in ('ver') do >> output.txt echo %%V
>> output.txt drvload.exe --source
call :sections drvload.exe
exit /b 0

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
