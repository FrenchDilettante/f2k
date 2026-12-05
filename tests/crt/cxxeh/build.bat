@echo off
rem Build the cxxeh fixture of the crt group, tests\crt\cxxeh,
rem with the era toolchain: an MSVC 6 command prompt. tests\build.bat
rem discovers and calls this script; run directly, it builds the same.

rem cxxeh is the corpus's one C++ fixture: /GX for C++ exception
rem handling, /GR for the run-time type information typeid needs. Its
rem prolog section, cxxehopt.cpp, is compiled with /O1, where Visual C++
rem calls msvcrt's _EH_prolog for a function's C++ frame; the stamp
rem covers both sources.

echo === cxxeh
cd /d "%~dp0"
call ..\..\common\stamp.bat cxxeh.cpp cxxehopt.cpp
cl /nologo /c /O1 /GX /GR /MD /I .. /DF2KT_SOURCE_CRC=0x%F2KT_CRC% cxxehopt.cpp
if errorlevel 1 (echo %~nx0: cxxeh failed & exit /b 1)
cl /nologo /GX /GR /MD /I .. /DF2KT_SOURCE_CRC=0x%F2KT_CRC% cxxeh.cpp cxxehopt.obj
if errorlevel 1 (echo %~nx0: cxxeh failed & exit /b 1)
del cxxeh.obj cxxehopt.obj
goto :eof

