@echo off
rem Set F2KT_CRC to the source stamp of the given sources, from inside a
rem fixture's directory, <dll>\<name>:  call ..\..\common\stamp.bat <src...>
rem The stamp is the CRC-32 of the sources' contents followed by the
rem shared header's, every CR LF read as LF (common\srcsum.c - the same
rem CRC the repository's tests compute); the fixture's build.bat passes
rem it to the compiler as F2KT_SOURCE_CRC (see common\f2kt.h).
rem tests\build.bat builds common\srcsum.exe first; without it there is
rem nothing to stamp with.
set F2KT_CRC=
if not exist ..\..\common\srcsum.exe (
    echo stamp.bat: ..\..\common\srcsum.exe is missing - run tests\build.bat first
    exit /b 1
)
for /f %%H in ('..\..\common\srcsum.exe %* ..\..\common\f2kt.h') do set F2KT_CRC=%%H
if "%F2KT_CRC%"=="" (echo stamp.bat: srcsum failed on %* & exit /b 1)
exit /b 0
