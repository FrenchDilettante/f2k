@echo off
rem Capture spawn: its overlay block replaces the program with a child,
rem which still runs once the program has ended; wait for it (ping as a
rem two-second sleep: Windows 2000 has no timeout command) before the
rem block's last line, so the child's output lands inside the block.
rem tests\capture.bat calls this script; run directly, it captures the
rem same.
setlocal
cd /d "%~dp0"

echo === spawn
if exist output.txt del output.txt
for /f "delims=" %%V in ('ver') do >> output.txt echo %%V
>> output.txt spawn.exe --source
call :sections spawn.exe overlay
>> output.txt echo ^>^>^> spawn.exe overlay
>> output.txt 2>&1 spawn.exe overlay
set F2KT_RC=%ERRORLEVEL%
ping -n 3 127.0.0.1 > nul
>> output.txt echo ^<^<^< exit code=%F2KT_RC%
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
