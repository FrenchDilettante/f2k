"""smssboot - the kernel's hand-off to the session manager (kernel/src/process/smss.rs): with the
kernel option `smss`, the boot starts \\WINNT\\system32\\smss.exe (userland/smss) as its one user
process instead of the command line's programs, as Windows 2000's phase 1 starts
\\SystemRoot\\System32\\smss.exe. smss reports on the debugger's channel (DbgPrint, the debug port's
`F2K: debug:` lines) its command line, then each step of its configuration from the registry's
Session Manager key (smss.md slice SM1), and waits for ever.

- The hand-off: smss's reports show Windows 2000's command line, then its configuration's work in
  order: the object directories (\\Windows, \\RPC Control), the DOS Devices links in \\?? (NUL
  replacing the kernel's own), BootExecute's autochk.exe passed over (the disk has none), no
  pending renames, NtInitializeRegistry's success, and the system environment from the
  Environment key, %SystemRoot% expanded. The boot stays up (no STOP line and no process end for
  a while after the last report), and no leg starts.
- The namespace smss left: F2K's own smcheck.exe (tests/core/smcheck) as system32's autochk.exe,
  which BootExecute's `autocheck autochk *` starts with the command line `autochk *` after the
  links are made: \\'s directories and links, \\??'s link targets, and NtOpenFile through \\??\\NUL
  (the null device) and \\??\\AUX (a link to nothing: \\DosDevices\\COM1).
- NtInitializeRegistry's once rule: in a boot without smss the kernel makes smss's call itself,
  so smcheck's `initreg` (the kernel starting it) is denied the second, and a condition past the
  last is an invalid parameter.
- The tokens (smss.md slice T): smcheck started by smss runs as LocalSystem (S-1-5-18), its
  SeTcbPrivilege and SeCreatePermanentPrivilege enabled by default, a copy of smss's, which is
  the System process's; started by the kernel, it runs as the administrator, as every boot's
  program does, SeTcbPrivilege not held.
- The paging file (smss.md slice SM2): on an smss boot the kernel makes none; smss creates
  \\??\\C:\\pagefile.sys from Memory Management\\PagingFiles (`C:\\pagefile.sys 8 64`), the commit
  limit growing by its 2048 pages, and the kernel's line for the file follows smss's start. In a
  boot without smss (the kernel's file in use), smcheck's `pagefile` reports NtCreatePagingFile's
  answers: the privilege not held, then, enabled, Windows 2000's size checks, the file in use, a
  second file, and a name on no volume.
- The known DLLs (smss.md slice SM3): smss makes \\KnownDlls, its KnownDllPath link to
  C:\\WINNT\\system32, and an image section for each DLL of the KnownDLLs key the disk carries
  (advapi32, gdi32, kernel32, shell32, user32; their imports add none), passing over the rest. In a
  boot without smss, smcheck's `knowndll` makes a \\KnownDlls of its own (gdi32.dll a section of
  shell32.dll's file, smknown.dll one of advapi32.dll's) and its children's loads show ntdll's
  loader taking a known DLL's section before the program's own directory for a name without a path
  (its full name KnownDllPath's), a path's file for a name with one, and the files again once the
  directory is gone.
- smss.exe missing: 0x6F SESSION3_INITIALIZATION_FAILED, with the file's status.
- smss ending: 0x71 SESSION5_INITIALIZATION_FAILED, with its exit status. F2K's own native test
  program nativehello.exe (tests/core/nativehello: it ends with 0x2A) stands in for smss.exe.
- The subsystem start (the plan's SM4/SM5/S6, pinned ahead of the slices): the disk carries the
  csrss.exe and winlogon.exe stand-ins (userland/csrss, userland/winlogon), and smss reports
  starting csrss first and winlogon second; with no csrss.exe on the disk, the required subsystem's
  image is missing and the boot stops with 0xC000021A (STATUS_SYSTEM_PROCESS_TERMINATED), the file's
  status first; with a csrss.exe that ends at once, the stop's first parameter is its exit status.
  smss starts the Required list's entries in start order — the Windows subsystem's csrss.exe
  first, then the Debug one's winlogon.exe — registers each and waits on them (S3/S4/S6). The
  Initial Command (S5, seeded as a stand-in command line) then goes through the started session: smss
  connects to winlogon's LPC port and sends it as a request, reporting the send, and winlogon
  reports receiving it on its port — the command ran through the session, not as a direct child of
  smss; an absent Initial Command would send nothing (pinned in smss's host tests).

Each smss boot runs a copy of the disk with \\WINNT\\system32\\smss.exe as the case needs it (the
disk's own is replaced or removed), and autochk.exe when the case has one. sminfo
(tests/ntdll/sminfo, test_sminfo.py) is the capturable side.

    uv run pytest tests/core/test_smssboot.py
"""
from __future__ import annotations

import re
import struct
import subprocess
import time
from pathlib import Path

import pytest

import f2kboot

SMSS = f2kboot.BUILT_PROGRAMS / "smss.exe"
NATIVEHELLO = f2kboot.BUILT_PROGRAMS / "nativehello.exe"
SMCHECK = f2kboot.BUILT_PROGRAMS / "smcheck.exe"
SMSS_ON_DISK = f"{f2kboot.SYSTEM_DIRECTORY}smss.exe"
AUTOCHK_ON_DISK = f"{f2kboot.SYSTEM_DIRECTORY}autochk.exe"
OPTION = "smss"
# The known DLLs of the KnownDLLs key the disk carries (Makefile's SYSTEM_DLLS): smss maps these and
# passes over the rest of Windows 2000's twenty.
KNOWN_ON_DISK = {"advapi32", "gdi32", "kernel32", "shell32", "user32"}
# The Initial Command the seed carries (kernel/src/cm/session.rs), expanded through smss's
# environment (%SystemRoot% = C:\WINNT); winlogon's stand-in reports receiving it on its port.
INITIAL_COMMAND = r"C:\WINNT\System32\userinit.exe"
WINLOGON_RECEIVED = rf"winlogon: Initial Command received: {INITIAL_COMMAND}"
# smss's reports, in order: its command line (Windows 2000's), then its configuration's steps.
# Each is a whole line; the processors' variables (PROCESSOR_*, which the kernel's processor
# information gives) match a pattern.
REPORTS = [
    re.escape(r"smss: command line: \SystemRoot\System32\smss.exe"),
    re.escape(r"smss: object directory \Windows: created"),
    re.escape(r"smss: object directory \RPC Control: created"),
    re.escape(r"smss: DOS device AUX => \DosDevices\COM1"),
    re.escape(r"smss: DOS device MAILSLOT => \Device\MailSlot"),
    re.escape(r"smss: DOS device NUL => \Device\Null (replaced)"),
    re.escape(r"smss: DOS device PIPE => \Device\NamedPipe"),
    re.escape(r"smss: DOS device PRN => \DosDevices\LPT1"),
    re.escape(r"smss: DOS device UNC => \Device\Mup"),
    re.escape(r"smss: BootExecute autocheck autochk *: \??\C:\WINNT\system32\autochk.exe not found, "
              "passed over"),
    re.escape("smss: PendingFileRenameOperations: none"),
    re.escape(r"smss: KnownDllPath => C:\WINNT\system32"),
    *(re.escape(f"smss: KnownDLL {name}.dll: " +
                ("section created" if name in KNOWN_ON_DISK else "not found, passed over"))
      for name in ["advapi32", "comdlg32", "gdi32", "imagehlp", "kernel32", "lz32", "ole32",
                   "oleaut32", "olecli32", "olecnv32", "olesvr32", "olethk32", "rpcrt4", "shell32",
                   "url", "urlmon", "user32", "version", "wininet", "wldap32"]),
    re.escape(r"smss: paging file \??\C:\pagefile.sys 8 MB to 64 MB: 0x00000000, ") +
    r"commit limit \d+ pages, was \d+",
    re.escape("smss: NtInitializeRegistry: 0x00000000"),
    re.escape(r"smss: environment ComSpec=C:\WINNT\system32\cmd.exe"),
    re.escape(r"smss: environment Os2LibPath=C:\WINNT\system32\os2\dll;"),
    re.escape(r"smss: environment Path=C:\WINNT\system32;C:\WINNT;C:\WINNT\System32\Wbem"),
    re.escape(r"smss: environment windir=C:\WINNT"),
    re.escape("smss: environment OS=Windows_NT"),
    re.escape("smss: environment PATHEXT=.COM;.EXE;.BAT;.CMD;.VBS;.VBE;.JS;.JSE;.WSF;.WSH"),
    re.escape(r"smss: environment TEMP=C:\WINNT\TEMP"),
    re.escape(r"smss: environment TMP=C:\WINNT\TEMP"),
    re.escape("smss: environment PROCESSOR_ARCHITECTURE=x86"),
    r"smss: environment PROCESSOR_IDENTIFIER=x86 Family \d+ Model \d+ Stepping \d+",
    r"smss: environment PROCESSOR_LEVEL=\d+",
    r"smss: environment PROCESSOR_REVISION=[0-9a-f]{4}",
    re.escape("smss: environment NUMBER_OF_PROCESSORS=1"),
    # The Required subsystems, started after step 8 in start order: Windows' csrss.exe and Debug's
    # winlogon.exe are both on the disk, each started and registered; then the Initial Command (S5,
    # seeded) is sent through the started session (a request on winlogon's LPC port); then the wait
    # on the one started first (the wait blocks, so the second's wait line never comes).
    re.escape(r"smss: subsystem Windows: \??\C:\WINNT\System32\csrss.exe started"),
    re.escape("smss: subsystem Windows: registered"),
    re.escape(r"smss: subsystem Debug: \??\C:\WINNT\System32\winlogon.exe started"),
    re.escape("smss: subsystem Debug: registered"),
    re.escape(rf"smss: Initial Command: {INITIAL_COMMAND} sent to the session"),
    re.escape("smss: subsystem Windows: waiting"),
]
# smss's report of BootExecute with smcheck as autochk.exe: it ran and ended with 0.
CHECKED = r"smss: BootExecute autocheck autochk *: ended with 0x00000000"
# smcheck's reports as BootExecute's program, in order (tests/core/smcheck).
CHECK_REPORTS = [
    "smcheck: command line: autochk *",
    # smss's token, inherited: LocalSystem, SeTcbPrivilege and SeCreatePermanentPrivilege enabled
    # by default (SE_PRIVILEGE_ENABLED_BY_DEFAULT | SE_PRIVILEGE_ENABLED).
    "smcheck: token user S-1-5-18",
    "smcheck: SeTcbPrivilege 0x3",
    "smcheck: SeCreatePermanentPrivilege 0x3",
    r"smcheck: \??: Directory",
    r"smcheck: \DosDevices: SymbolicLink",
    r"smcheck: \RPC Control: Directory",
    r"smcheck: \Windows: Directory",
    r"smcheck: \SystemRoot: SymbolicLink",
    r"smcheck: \??\AUX -> \DosDevices\COM1",
    r"smcheck: \??\C: -> \Device\HarddiskVolume1",
    r"smcheck: \??\MAILSLOT -> \Device\MailSlot",
    r"smcheck: \??\NUL -> \Device\Null",
    r"smcheck: \??\PIPE -> \Device\NamedPipe",
    r"smcheck: \??\PRN -> \DosDevices\LPT1",
    r"smcheck: \??\UNC -> \Device\Mup",
    r"smcheck: open \??\NUL: 0x00000000",
    # \DosDevices\COM1 names nothing: STATUS_OBJECT_NAME_NOT_FOUND.
    r"smcheck: open \??\AUX: 0xc0000034",
]
# smcheck's `initreg` reports in a boot without smss: STATUS_ACCESS_DENIED for the second call
# (sminfo's prediction), STATUS_INVALID_PARAMETER past the last condition.
INITREG_COMMAND_LINE = r"WINNT\system32\smcheck.exe initreg"
INITREG_REPORTS = [
    "smcheck: NtInitializeRegistry(REG_INIT_BOOT_SM) a second time: 0xc0000022",
    "smcheck: NtInitializeRegistry(1002): 0xc000000d",
]
# smcheck's token in a boot without smss, the kernel starting it: the administrator's, as every
# boot's program's (no fixture's token output changes), SeTcbPrivilege not held.
ADMINISTRATOR_TOKEN = [
    r"smcheck: token user S-1-5-21-\d+-\d+-\d+-1000",
    re.escape("smcheck: SeTcbPrivilege not held"),
    re.escape("smcheck: SeCreatePermanentPrivilege 0x0"),
]
# smss's paging file report: the commit limit after and before, in pages.
PAGING_FILE = re.compile(r"smss: paging file .*: 0x00000000, commit limit (\d+) pages, was (\d+)")
# The paging file's size, in pages: the seed's 8 MB.
PAGING_FILE_PAGES = 2048
# smcheck's `pagefile` reports in a boot without smss (the kernel's paging file in use):
# STATUS_PRIVILEGE_NOT_HELD before the privilege is enabled; then STATUS_INVALID_PARAMETER_2 (a
# minimum under 1 MiB), STATUS_INVALID_PARAMETER_3 (a maximum under the minimum),
# STATUS_SHARING_VIOLATION (the paging file in use), STATUS_TOO_MANY_PAGING_FILES (F2K holds one),
# STATUS_OBJECT_NAME_INVALID (the null device is no volume).
PAGEFILE_COMMAND_LINE = r"WINNT\system32\smcheck.exe pagefile"
PAGEFILE_REPORTS = [
    r"smcheck: NtCreatePagingFile \??\C:\pagefile.sys 8192 KB to 65536 KB: 0xc0000061",
    "smcheck: create-pagefile privilege enabled: 0x00000000",
    r"smcheck: NtCreatePagingFile \??\C:\pagefile.sys 512 KB to 65536 KB: 0xc00000f0",
    r"smcheck: NtCreatePagingFile \??\C:\pagefile.sys 8192 KB to 4096 KB: 0xc00000f1",
    r"smcheck: NtCreatePagingFile \??\C:\pagefile.sys 8192 KB to 65536 KB: 0xc0000043",
    r"smcheck: NtCreatePagingFile \??\C:\other.sys 8192 KB to 65536 KB: 0xc0000097",
    r"smcheck: NtCreatePagingFile \??\NUL 8192 KB to 65536 KB: 0xc0000033",
]
# smcheck's `knowndll` in a boot without smss (tests/core/smcheck/src/known.rs): its children's
# loads, each its handle (the image's base: the DLL whose file the section maps) or its status.
KNOWNDLL_COMMAND_LINE = r"WINNT\system32\smcheck.exe knowndll"
KNOWN_FULL_NAME = r"C:\WINNT\system32\smknown.dll"


def image_base(dll: str) -> int:
    """The preferred base of the built system DLL `dll` (its optional header's ImageBase)."""
    data = (f2kboot.BUILT_PROGRAMS / f"{dll}.dll").read_bytes()
    nt = struct.unpack_from("<I", data, 0x3C)[0]
    return struct.unpack_from("<I", data, nt + 24 + 28)[0]


def knowndll_reports() -> list[str]:
    """smcheck's `knowndll` lines, in order: with \\KnownDlls, `GDI32` takes the section of
    shell32.dll's file and `smknown.dll` advapi32.dll's, named under KnownDllPath; by its path
    gdi32.dll is its own file, and smknown.dll no file; without \\KnownDlls, the files again."""
    def handle(dll: str) -> str:
        return f"handle {image_base(dll):#010x}"
    not_found = "0xc0000135"
    return [
        f"smcheck: LdrLoadDll(GDI32): {handle('shell32')}",
        f"smcheck: LdrLoadDll(smknown.dll): {handle('advapi32')}",
        f"smcheck: LdrGetDllHandle({KNOWN_FULL_NAME}): {handle('advapi32')}",
        rf"smcheck: LdrLoadDll(C:\WINNT\system32\gdi32.dll): {handle('gdi32')}",
        f"smcheck: LdrLoadDll({KNOWN_FULL_NAME}): {not_found}",
        r"smcheck: \KnownDlls let go",
        f"smcheck: LdrLoadDll(GDI32): {handle('gdi32')}",
        f"smcheck: LdrLoadDll(smknown.dll): {not_found}",
        f"smcheck: LdrGetDllHandle({KNOWN_FULL_NAME}): {not_found}",
    ]


# How long the boot must stay up after smss's report, on the wall clock.
STAYS_UP = 1.0
TIMEOUT = 20.0
STOP = re.compile(r"^STOP: (0x[0-9A-F]{8}) \((0x[0-9A-F]{8}), (?:0x[0-9A-F]{8}, ){2}0x[0-9A-F]{8}\) (\w+)$")
FORBIDS = ["KERNEL PANIC", "CPU EXCEPTION", "STOP: ", "F2K: process 1 of", "exited"]


def disk_with_smss(build: f2kboot.Build, image: Path | None, path: Path,
                   autochk: Path | None = None, extras: dict[str, Path] | None = None,
                   without: list[str] | None = None) -> Path:
    """A copy of `build`'s disk at `path` whose \\WINNT\\system32\\smss.exe is `image` (none: no
    smss.exe at all), with `autochk` as \\WINNT\\system32\\autochk.exe when given, and each
    `extras` entry (a system32 name, its program) copied in beside it, and each `without` entry (a
    system32 name the disk carries) deleted."""
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_bytes(build.disk.read_bytes())
    volume = f"{path}{f2kboot.PARTITION}"
    # The disk's own copy goes first (`make disk SMSS=0` has none: nothing to delete then).
    subprocess.run(["mdel", "-i", volume, SMSS_ON_DISK], stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
    for name in without or []:
        subprocess.run(["mdel", "-i", volume, name], stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
    copies = [(source, target) for source, target in
              [(image, SMSS_ON_DISK), (autochk, AUTOCHK_ON_DISK),
               # An extras entry is (disk name, program): swap the pair to mcopy's (source, target).
               *sorted((program, name) for name, program in (extras or {}).items())]
              if source is not None]
    for source, target in copies:
        # -o: a target the disk already carries (csrss.exe since it joined the system programs)
        # must be overwritten, not prompted for — on a controlling tty the prompt blocks forever.
        subprocess.run(["mcopy", "-o", "-i", volume, str(source), target],
                       check=True, stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
    return path


def boot_smss(builder, log_path: Path, boot_timeout, image: Path | None, done,
              autochk: Path | None = None, extras: dict[str, Path] | None = None,
              without: list[str] | None = None) -> tuple[str, str]:
    """The `smss` boot of the kernel on a copy of the disk with `image` as smss.exe, `autochk` as
    autochk.exe, `extras` beside them and `without` names deleted (see `disk_with_smss`), until
    `done(log)`."""
    build = builder([])
    variant = disk_with_smss(build, image, f2kboot.WORK / "variants" / f"{log_path.stem}.img",
                             autochk, extras, without)
    try:
        return f2kboot.boot(
            f2kboot.Build(build.kernel, variant), image="kernel", memory=f2kboot.RAM_MEMORY,
            log_path=log_path, kernel_options=OPTION, needs=[], done=done,
            timeout=boot_timeout(TIMEOUT),
        )
    finally:
        variant.unlink(missing_ok=True)


def reports(log: str, program: str = "smss") -> list[str]:
    """`program`'s lines on the debugger's channel."""
    return [line.split("debug: ", 1)[1] for line in f2kboot.lines_of(log)
            if f"debug: {program}:" in line]


def reported(lines: list[str], patterns: list[str]) -> bool:
    """Whether `lines` are `patterns`' lines, one each, in order."""
    return len(lines) == len(patterns) and all(
        re.fullmatch(pattern, line) for pattern, line in zip(patterns, lines))


def stop_of(log: str) -> re.Match[str] | None:
    return next((match for line in f2kboot.lines_of(log) if (match := STOP.match(line))), None)


@pytest.mark.kernel
def test_the_kernel_hands_off_to_smss(builder, log_path, boot_timeout):
    """smss's reports: Windows 2000's command line, then its configuration's steps; then the boot
    stays up: no stop, no end."""
    assert SMSS.exists(), f"{SMSS} is missing: `make userland` builds and copies it"
    seen: list[float] = []

    def stayed_up(log: str) -> bool:
        if stop_of(log) is not None:
            return True
        if len(reports(log)) < len(REPORTS):
            return False
        if not seen:
            seen.append(time.monotonic())
        return time.monotonic() - seen[0] >= STAYS_UP

    log, stopped = boot_smss(builder, log_path, boot_timeout, SMSS, stayed_up)
    context = f"(stopped: {stopped})\n{f2kboot.failure_context(log_path, log)}"
    assert reported(reports(log), REPORTS), f"smss's reports: {reports(log)} {context}"
    # The Initial Command went through the started session: winlogon reports receiving the request.
    assert WINLOGON_RECEIVED in reports(log, "winlogon"), (
        f"winlogon's reports: {reports(log, 'winlogon')} {context}")
    after, before = map(int, next(m for line in reports(log) if (m := PAGING_FILE.fullmatch(line))).groups())
    assert after - before == PAGING_FILE_PAGES, f"the commit limit grew {after - before} pages {context}"
    # The kernel made no paging file at boot: its line for the file is smss's, after smss's start.
    lines = f2kboot.lines_of(log)
    started = next(i for i, line in enumerate(lines) if "debug: smss: command line" in line)
    made = [i for i, line in enumerate(lines) if "F2K: paging file: 2048 pages (8 MiB)" in line]
    assert len(made) == 1 and made[0] > started, f"the kernel's paging file lines: {made} {context}"
    status, detail = f2kboot.Expectation(expects=[*f2kboot.BOOT_CHECKS], forbids=FORBIDS).check(log)
    assert status == "pass", f"smss's boot: {detail} {context}"
    assert stopped == "done", context


@pytest.mark.kernel
def test_smss_leaves_its_directories_and_links(builder, log_path, boot_timeout):
    """smcheck, run as BootExecute's autochk.exe: its token LocalSystem's, then \\'s directories,
    \\??'s links and the files they reach, as smss left them; then smss goes on."""
    for program in (SMSS, SMCHECK):
        assert program.exists(), f"{program} is missing: `make userland` builds and copies it"
    log, stopped = boot_smss(builder, log_path, boot_timeout, SMSS,
                             lambda log: stop_of(log) is not None or "smss: NtInitializeRegistry" in log,
                             autochk=SMCHECK)
    context = f"(stopped: {stopped})\n{f2kboot.failure_context(log_path, log)}"
    assert stop_of(log) is None, context
    assert reports(log, "smcheck") == CHECK_REPORTS, f"smcheck's reports: {reports(log, 'smcheck')} {context}"
    assert CHECKED in reports(log), f"smss's reports: {reports(log)} {context}"


@pytest.mark.kernel
def test_the_registry_initializes_once(builder, log_path, boot_timeout):
    """A boot without smss: the kernel made smss's NtInitializeRegistry, so smcheck's is denied;
    smcheck runs as the administrator."""
    assert SMCHECK.exists(), f"{SMCHECK} is missing: `make userland` builds and copies it"
    log, stopped = f2kboot.boot_with_programs(
        builder([]), [SMCHECK], log_path,
        cmdline=INITREG_COMMAND_LINE,
        kernel_options=f2kboot.REDIRECTED_OPTION,
        timeout=boot_timeout(TIMEOUT),
        done=f2kboot.teardown_audited,
    )
    context = f"(stopped: {stopped})\n{f2kboot.failure_context(log_path, log)}"
    lines = [line for line in reports(log, "smcheck") if "NtInitializeRegistry" in line]
    assert lines == INITREG_REPORTS, f"smcheck's reports: {reports(log, 'smcheck')} {context}"
    token = [line for line in reports(log, "smcheck") if "token" in line or "Privilege" in line]
    assert reported(token, ADMINISTRATOR_TOKEN), f"smcheck's token: {token} {context}"
    assert f2kboot.teardown_audited(log), f"no teardown audit {context}"


@pytest.mark.kernel
def test_create_paging_file_answers(builder, log_path, boot_timeout):
    """A boot without smss, its kernel's paging file in use: smcheck's NtCreatePagingFile calls,
    without SeCreatePagefilePrivilege and then with it."""
    assert SMCHECK.exists(), f"{SMCHECK} is missing: `make userland` builds and copies it"
    log, stopped = f2kboot.boot_with_programs(
        builder([]), [SMCHECK], log_path,
        cmdline=PAGEFILE_COMMAND_LINE,
        kernel_options=f2kboot.REDIRECTED_OPTION,
        timeout=boot_timeout(TIMEOUT),
        done=f2kboot.teardown_audited,
    )
    context = f"(stopped: {stopped})\n{f2kboot.failure_context(log_path, log)}"
    lines = [line for line in reports(log, "smcheck")
             if line.startswith(("smcheck: NtCreatePagingFile", "smcheck: create-pagefile"))]
    assert lines == PAGEFILE_REPORTS, f"smcheck's reports: {reports(log, 'smcheck')} {context}"
    assert f2kboot.teardown_audited(log), f"no teardown audit {context}"


@pytest.mark.kernel
def test_the_loader_takes_known_dlls(builder, log_path, boot_timeout):
    """A boot without smss: smcheck's own \\KnownDlls, and its children's loads through it."""
    assert SMCHECK.exists(), f"{SMCHECK} is missing: `make userland` builds and copies it"
    log, stopped = f2kboot.boot_with_programs(
        builder([]), [SMCHECK], log_path,
        cmdline=KNOWNDLL_COMMAND_LINE,
        kernel_options=f2kboot.REDIRECTED_OPTION,
        timeout=boot_timeout(TIMEOUT),
        done=f2kboot.teardown_audited,
    )
    context = f"(stopped: {stopped})\n{f2kboot.failure_context(log_path, log)}"
    lines = [line for line in reports(log, "smcheck")
             if line.startswith(("smcheck: Ldr", "smcheck: \\KnownDlls", "smcheck: knownchild"))]
    assert lines == knowndll_reports(), f"smcheck's reports: {reports(log, 'smcheck')} {context}"
    assert f2kboot.teardown_audited(log), f"no teardown audit {context}"


# The cases that stop: smss.exe as each has it, and the STOP line's code, first parameter and name.
STOPS = {
    # The file is not on the volume: STATUS_OBJECT_NAME_NOT_FOUND.
    "missing": (None, "0x0000006F", "0xC0000034", "SESSION3_INITIALIZATION_FAILED"),
    # nativehello ends at once with 0x2A.
    "ended": (NATIVEHELLO, "0x00000071", "0x0000002A", "SESSION5_INITIALIZATION_FAILED"),
}


@pytest.mark.kernel
@pytest.mark.parametrize("case", list(STOPS))
def test_the_kernel_stops_when_smss_fails(builder, log_path, boot_timeout, case):
    """smss not started, or ended: the stop phase 1 makes, its status first."""
    image, code, status, name = STOPS[case]
    if image is not None:
        assert image.exists(), f"{image} is missing: `make userland` builds and copies it"
    log, stopped = boot_smss(builder, log_path, boot_timeout, image, lambda log: stop_of(log) is not None)
    context = f"(stopped: {stopped})\n{f2kboot.failure_context(log_path, log)}"
    match = stop_of(log)
    assert match is not None, f"no STOP line {context}"
    assert match.groups() == (code, status, name), f"{match.group(0)} {context}"


# --- The subsystem start (SM4/SM5) and the subsystem stop codes (S6) -------------------------
#
# Pinned ahead of the session-manager plan's S3/S4/S6: smss starts the Required list's entries in
# start order (csrss.exe first, winlogon.exe second), registers each and waits on it (S3/S4,
# landed), so the csrss-then-winlogon and csrss-ends cases pass on target; a Required entry whose
# image is missing stops the boot with 0xC000021A (S6). The Initial Command (S5) goes through the
# started session after them (the default boot above: smss's send report, then winlogon's receipt).
# The stand-in images are nativehello.exe (a native image that ends at once with 0x2A) placed as
# csrss.exe / winlogon.exe; the default disk carries the real csrss.exe and winlogon.exe stand-ins
# (userland/csrss, userland/winlogon), so the "subsystems alive, smss waits" case is the default boot
# above.
CSRSS_ON_DISK = f"{f2kboot.SYSTEM_DIRECTORY}csrss.exe"
WINLOGON_ON_DISK = f"{f2kboot.SYSTEM_DIRECTORY}winlogon.exe"
# STATUS_SYSTEM_PROCESS_TERMINATED, the stop a dead required subsystem raises.
SUBSYSTEM_STOP = "0xC000021A"


@pytest.mark.kernel
def test_smss_starts_csrss_then_winlogon(builder, log_path, boot_timeout):
    """csrss.exe and winlogon.exe on the disk: smss's reports name csrss first and winlogon
    second, in that order on the debug channel."""
    for program in (SMSS, NATIVEHELLO):
        assert program.exists(), f"{program} is missing: `make userland` builds and copies it"
    log, stopped = boot_smss(builder, log_path, boot_timeout, SMSS,
                             lambda log: stop_of(log) is not None or len(reports(log)) > len(REPORTS),
                             extras={CSRSS_ON_DISK: NATIVEHELLO, WINLOGON_ON_DISK: NATIVEHELLO})
    context = f"(stopped: {stopped})\n{f2kboot.failure_context(log_path, log)}"
    smss = reports(log)
    csrss_at = next((i for i, line in enumerate(smss) if "csrss" in line), None)
    winlogon_at = next((i for i, line in enumerate(smss) if "winlogon" in line), None)
    assert csrss_at is not None and winlogon_at is not None and csrss_at < winlogon_at, (
        f"smss's reports: {smss} {context}")


@pytest.mark.kernel
def test_smss_stops_when_a_required_subsystem_image_is_missing(builder, log_path, boot_timeout):
    """No csrss.exe on the disk: the required Windows subsystem's image is missing, and the boot
    stops with 0xC000021A, the file's status (STATUS_OBJECT_NAME_NOT_FOUND) as the stop's first
    parameter."""
    assert SMSS.exists(), f"{SMSS} is missing: `make userland` builds and copies it"
    log, stopped = boot_smss(builder, log_path, boot_timeout, SMSS,
                             lambda log: stop_of(log) is not None,
                             without=[CSRSS_ON_DISK])
    context = f"(stopped: {stopped})\n{f2kboot.failure_context(log_path, log)}"
    match = stop_of(log)
    assert match is not None, f"no STOP line {context}"
    assert match.group(1) == SUBSYSTEM_STOP and match.group(2) == "0xC0000034", (
        f"{match.group(0)} {context}")


@pytest.mark.kernel
def test_smss_stops_when_csrss_ends(builder, log_path, boot_timeout):
    """csrss.exe ends at once (nativehello, exit status 0x2A): the stop is 0xC000021A with the
    subsystem's exit status as its first parameter."""
    for program in (SMSS, NATIVEHELLO):
        assert program.exists(), f"{program} is missing: `make userland` builds and copies it"
    log, stopped = boot_smss(builder, log_path, boot_timeout, SMSS,
                             lambda log: stop_of(log) is not None,
                             extras={CSRSS_ON_DISK: NATIVEHELLO})
    context = f"(stopped: {stopped})\n{f2kboot.failure_context(log_path, log)}"
    match = stop_of(log)
    assert match is not None, f"no STOP line {context}"
    assert match.group(1) == SUBSYSTEM_STOP and match.group(2) == "0x0000002A", (
        f"{match.group(0)} {context}")
