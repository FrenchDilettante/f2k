@echo off
rem Capture bare: no section table, so this script lists its modes (they
rem must be bare.c's). tests\capture.bat calls this script; run
rem directly, it captures the same. The default block runs twice (the
rem multi-process boot runs it twice, to catch frames reused unzeroed).
rem bare carries no source stamp: it is built without common\f2kt.h.
setlocal
cd /d "%~dp0"

echo === bare
if exist output.txt del output.txt
for /f "delims=" %%V in ('ver') do >> output.txt echo %%V
call :cap bare.exe
call :cap bare.exe
for %%M in (ret exit-code badptr data-exec null-write null-read null-call rdata-write code-write kernel-read kernel-write div-zero ud2 int3 hlt cli io-in into stack-overflow) do call :cap bare.exe %%M
exit /b 0

rem Run one command line, appending its block to output.txt.
:cap
>> output.txt echo ^>^>^> %*
>> output.txt 2>&1 %*
>> output.txt echo ^<^<^< exit code=%ERRORLEVEL%
goto :eof
