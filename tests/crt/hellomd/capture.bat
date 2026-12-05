@echo off
rem Capture hellomd: hello built with /MD, no sections and no stamp.
rem tests\capture.bat calls this script; run directly, it captures the
rem same.
setlocal
cd /d "%~dp0"

echo === hellomd
if exist output.txt del output.txt
for /f "delims=" %%V in ('ver') do >> output.txt echo %%V
call :cap hellomd.exe
exit /b 0

rem Run one command line, appending its block to output.txt.
:cap
>> output.txt echo ^>^>^> %*
>> output.txt 2>&1 %*
>> output.txt echo ^<^<^< exit code=%ERRORLEVEL%
goto :eof
