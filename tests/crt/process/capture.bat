@echo off
rem Capture process: its spawn and system sections start child processes (the
rem program's own kid section, PATH's cmd.exe), and a child whose standard input
rem is the console can read it and wait for a keystroke, so every section runs
rem with its standard input redirected from NUL: a child then sees EOF and ends.
rem tests\capture.bat calls this script; run directly, it captures the same.
setlocal
cd /d "%~dp0"

echo === process
if exist output.txt del output.txt
for /f "delims=" %%V in ('ver') do >> output.txt echo %%V
>> output.txt process.exe --source
call :sections process.exe
exit /b 0

rem Capture every section %1 lists (%1 --list), each with stdin from NUL.
:sections
for /f "tokens=1,2" %%S in ('%1 --list') do if "%%T"=="" call :cap %1 %%S
goto :eof

rem Run one command line, appending its block to output.txt.
:cap
>> output.txt echo ^>^>^> %*
>> output.txt 2>&1 %* < NUL
>> output.txt echo ^<^<^< exit code=%ERRORLEVEL%
goto :eof
