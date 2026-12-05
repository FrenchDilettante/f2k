@echo off
rem Capture crt: its args block takes its own arguments (__getmainargs'
rem quoting rules), the rest their list. tests\capture.bat calls this
rem script; run directly, it captures the same.
setlocal
cd /d "%~dp0"

echo === crt
if exist output.txt del output.txt
for /f "delims=" %%V in ('ver') do >> output.txt echo %%V
>> output.txt crt.exe --source
>> output.txt echo ^>^>^> crt.exe args one "two words" back\slash "tail\\" a\\\"b "q\"uote" "" x"y z"w
>> output.txt 2>&1 crt.exe args one "two words" back\slash "tail\\" a\\\"b "q\"uote" "" x"y z"w
>> output.txt echo ^<^<^< exit code=%ERRORLEVEL%
call :sections crt.exe args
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
