"""Checks on the repository's own files (no QEMU)."""
import re
import shutil
import subprocess
import zlib
from pathlib import Path

import pytest

import f2kboot
import pe  # scripts/pe.py: the conftest puts scripts/ on the path

BATCH_FILES = sorted([*f2kboot.TESTS.rglob("*.bat"), *f2kboot.TESTS.rglob("*.cmd")])


@pytest.mark.parametrize("path", BATCH_FILES, ids=lambda p: str(p.relative_to(f2kboot.REPO_ROOT)))
def test_batch_files_keep_crlf_line_endings(path: Path):
    """cmd.exe misreads LF-only batch files (it can resume mid-line between its reads), which mangles
    commands: the Windows 2000 scripts, and the script fixtures, must keep CRLF on every line."""
    data = path.read_bytes()
    bare_lf = data.count(b"\n") - data.count(b"\r\n")
    assert bare_lf == 0, f"{bare_lf} line(s) end in a bare LF"


# --- The corpus fixtures' declarations, sources, captures and binaries ---------------------------

TESTS = f2kboot.TESTS
# Every fixture, by name, in its DLL's directory (tests/<dll>/<name>/); f2kboot refuses a name two
# groups declare, so a duplicate fails here, at collection.
DECLARED = sorted(f2kboot.fixture_directories())


def fixture_source(fixture: str) -> Path:
    """A fixture's source: <name>.c, or <name>.cpp for a C++ fixture (crt/cxxeh)."""
    directory = f2kboot.fixture_directory(fixture)
    cpp = directory / f"{fixture}.cpp"
    return cpp if cpp.is_file() else directory / f"{fixture}.c"


# The shared headers a kernel-mode fixture's binaries are stamped with besides f2kt.h, in its
# build.bat's order (its kernel-mode build): the companion's, the driver's, the protocol both include.
KERNEL_MODE_HEADERS = ("f2kdhost.h", "f2kd.h", "f2kdproto.h")


def driver_source(fixture: str) -> Path:
    """A kernel-mode fixture's driver source, <name>sys.c beside its companion program's <name>.c
    (common/f2kd.h): the driver, <name>.sys, its program loads."""
    return f2kboot.fixture_directory(fixture) / f"{fixture}sys.c"


def fixture_sources(fixture: str) -> list[Path]:
    """Every source a fixture's binary is built from, in the order its build.bat stamps them: its own,
    then a C++ fixture's other translation units by name (crt/cxxeh's cxxehopt.cpp), or a
    kernel-mode fixture's driver source and the headers it shares with its driver. A C fixture's
    other sources are its companion programs', stamped by none."""
    source = fixture_source(fixture)
    if driver_source(fixture).is_file():
        return [source, driver_source(fixture), *(TESTS / "common" / name for name in KERNEL_MODE_HEADERS)]
    if source.suffix != ".cpp":
        return [source]
    return [source, *sorted(path for path in source.parent.glob("*.cpp") if path != source)]


# The sectioned fixtures declared ahead of their real-machine files (f2kboot.awaited) are left out
# of the checks on those files.
SECTIONED = [name for name in DECLARED
             if f2kboot.declaration(name)["kind"] == "sectioned" and not f2kboot.awaited(name)]
# The fixtures built on common/f2kt.h: their section table lists them (and --list prints it).
LISTED = [name for name in SECTIONED if '"../common/f2kt.h"' in fixture_source(name).read_text()]
# Set once tests/build.bat has rebuilt every fixture: a binary without its source stamp then fails
# instead of skipping, and the binaries' --list (their section tables) is the checked-in source's.
REQUIRE_SOURCE_STAMPS = False
DECLARATION_KEYS = {"description", "kind", "gate", "timeout", "masks", "retake", "pending", "unstable", "skip",
                    "pins",
                    "keys", "system_programs", "boot_under", "data_files", "system_fonts", "storage",
                    "memory", "section_memory", "separate", "needs", "mouse"}
# A script fixture's declaration: one block, so no per-section fields: its masks a list, its pending
# a string (the block's reason).
SCRIPT_DECLARATION_KEYS = {"description", "kind", "gate", "timeout", "masks", "retake", "pending", "storage",
                           "needs"}
# The script fixtures (tests/cmd/<name>/), and those whose capture is checked in.
SCRIPTS = [name for name in DECLARED if f2kboot.declaration(name)["kind"] == "script"]
CAPTURED_SCRIPTS = [name for name in SCRIPTS if not f2kboot.awaited(name)]


def section_table(source: str) -> set[str]:
    """The sections an f2kt.h fixture's source lists in its section table."""
    table = re.search(r"section_t sections\[\] = \{(.*?)\n\};", source, re.S).group(1)
    return set(re.findall(r'\{\s*"([\w-]+)",', table))


def declared_sections(fixture: str) -> set[str]:
    """The sections a fixture's source declares: its f2kt.h section table, or bare's modes."""
    source = fixture_source(fixture).read_text(encoding="latin-1")
    if fixture in LISTED:
        return section_table(source)
    return {"(default)"} | set(re.findall(r'str_eq\(mode, "([\w-]+)"\)', source))


@pytest.mark.parametrize("fixture", DECLARED)
def test_fixture_declarations_read(fixture: str):
    """A declaration holds only the fields the reader knows (f2kboot), and a sectioned fixture has
    a capture while a smoke one has none."""
    declared = f2kboot.declaration(fixture)
    assert declared["kind"] in ("sectioned", "smoke", "script")
    if declared["kind"] == "script":
        assert set(declared) <= SCRIPT_DECLARATION_KEYS, set(declared) - SCRIPT_DECLARATION_KEYS
        assert isinstance(declared.get("masks", []), list), "a script's masks are a list"
        assert isinstance(declared.get("pending", "-"), str), "a script's pending is its block's reason"
        assert "pending" not in declared or declared.get("gate"), "a script is pending once gated"
        return  # test_script_fixtures_hold_their_script checks the rest
    assert set(declared) <= DECLARATION_KEYS, set(declared) - DECLARATION_KEYS
    if declared["kind"] == "sectioned" and f2kboot.awaited(fixture):
        return  # declared ahead of its program and capture: none of them is there
    if declared["kind"] == "sectioned":
        missing = [path.name for path in f2kboot.real_machine_files(fixture) if not path.is_file()]
        assert not missing, f"the real-machine files come together: {missing} missing"
    directory = f2kboot.fixture_directory(fixture)
    assert (directory / f"{fixture}.exe").is_file()
    assert (directory / "output.txt").is_file() == (declared["kind"] == "sectioned")


@pytest.mark.parametrize("fixture", SECTIONED)
def test_captures_match_their_sources(fixture: str):
    """Every section the source declares has a captured block (output.txt, or overrides.txt for the
    ones the capture script cannot take), every block names a declared section, every pending
    block exists, every mask still matches a line of its own section's block, and every key step's
    marker is a line of its own section's block."""
    blocks = f2kboot.read_capture(fixture)
    captured = {block.section.split(" ")[0] for block in blocks}
    declared = declared_sections(fixture)
    assert declared - captured == set(), "declared sections without a block"
    assert captured - declared == set(), "blocks naming no declared section"
    declaration = f2kboot.declaration(fixture)
    assert set(declaration.get("pending", {})) <= {block.section for block in blocks}, (
        "pending blocks that do not exist"
    )
    assert set(declaration.get("skip", {})) <= {block.section for block in blocks}, (
        "skipped blocks that do not exist"
    )
    by_section = {block.section: block for block in blocks}
    for section, masks in declaration.get("masks", {}).items():
        assert section in by_section, f"masks for a section with no block: {section!r}"
        for mask in masks:
            pattern = f2kboot.mask_pattern(mask)
            assert any(pattern.fullmatch(line) for line in by_section[section].lines), (
                f"the mask matches no line of {section!r}: {mask!r}"
            )
    for section, steps in declaration.get("keys", {}).items():
        assert section in by_section, f"keys for a section with no block: {section!r}"
        for step in f2kboot.key_steps(section, steps):
            assert step.after is None or step.after in by_section[section].lines, (
                f"a key step waits for a line {section!r} never prints: {step.after!r}"
            )


def makefile_programs(variable: str) -> list[str]:
    """The program names a Makefile variable lists (`SYSTEM_PROGRAMS = pwd ps fish`)."""
    text = (f2kboot.REPO_ROOT / "Makefile").read_text()
    return re.search(rf"^{variable} = (.*)$", text, re.M).group(1).split()


# The fixtures declaring `system_programs`.
ADDING_PROGRAMS = [name for name in DECLARED if "system_programs" in f2kboot.declaration(name)]


@pytest.mark.parametrize("fixture", ADDING_PROGRAMS)
def test_system_programs_name_built_programs_the_disk_leaves_out(fixture: str):
    """A sectioned fixture's `system_programs` names programs the userland workspace builds and
    `make userland` copies to their .exe names (userland/<name>, or tests/screens/<name> for a screen
    test's), which the disk the tests boot leaves out of \\WINNT\\system32 (the ones it carries need
    no declaration): cmd.exe, and the test programs (keyshow.exe)."""
    assert f2kboot.declaration(fixture)["kind"] == "sectioned", "only a sectioned fixture adds programs"
    names = [path.stem for path in f2kboot.system_programs(fixture)]
    assert names, "an empty system_programs: leave it out"
    on_disk = makefile_programs("SYSTEM_PROGRAMS")
    built = on_disk + makefile_programs("CMD_PROGRAM") + makefile_programs("TEST_PROGRAMS")
    for name in names:
        crates = [f2kboot.REPO_ROOT / place / name / "Cargo.toml" for place in ("userland", "tests/screens")]
        assert any(crate.is_file() for crate in crates), f"no userland/{name} or tests/screens/{name}"
        assert name in built, f"{name}: not a program `make userland` copies to its .exe name"
        assert name not in on_disk, f"{name}: the disk the tests boot carries it already"


@pytest.mark.parametrize("fixture", [name for name in DECLARED if not f2kboot.awaited(name)])
def test_fixture_programs_are_found(fixture: str):
    """Each program a fixture's boot runs is one the harness reads the imports of, so its needs
    default to them (`f2kboot.fixture_needs`) rather than to every subsystem; its declared `needs`
    name subsystems a boot can leave out."""
    declared = f2kboot.declaration(fixture)
    if "needs" in declared:
        f2kboot.subsystem_names(declared["needs"], fixture)
    programs = f2kboot.fixture_programs(fixture)
    if any(program.is_relative_to(f2kboot.BUILT_PROGRAMS) for program in programs) \
            and not f2kboot.BUILT_PROGRAMS.is_dir():
        pytest.skip(f"{f2kboot.BUILT_PROGRAMS} is not built: `make userland`")
    missing = [str(program) for program in programs if not program.is_file()]
    assert not missing, f"programs the harness cannot find: {missing}"


# The fixtures declaring `system_fonts`.
ADDING_FONTS = [name for name in DECLARED if "system_fonts" in f2kboot.declaration(name)]


@pytest.mark.parametrize("fixture", ADDING_FONTS)
def test_system_fonts_are_declared_true(fixture: str):
    """A sectioned fixture's `system_fonts` is `true`, its boot's disk carrying the system's fonts
    (a fixture that needs none leaves the field out); only a sectioned fixture declares it."""
    assert f2kboot.declaration(fixture)["kind"] == "sectioned", "only a sectioned fixture adds the fonts"
    assert f2kboot.system_fonts(fixture) is True, "system_fonts = false: leave it out"


# The fixtures declaring `boot_under`.
BOOTING_UNDER = [name for name in DECLARED if "boot_under" in f2kboot.declaration(name)]


@pytest.mark.parametrize("fixture", BOOTING_UNDER)
def test_boot_under_is_one_program_path_with_no_arguments(fixture: str):
    """A sectioned fixture's `boot_under` wraps each of its blocks' command lines under one program
    the boot runs first (WINNT\\system32\\fish.exe sets the graphics mode before the block's program
    runs, and ends with its exit code): only a sectioned fixture declares it, and its value is one
    program path on the boot volume, with no arguments."""
    assert f2kboot.declaration(fixture)["kind"] == "sectioned", "only a sectioned fixture boots under a program"
    under = f2kboot.boot_under(fixture)
    assert under, "an empty boot_under: leave it out"
    assert not any(character.isspace() for character in under), f"{under!r}: boot_under names no arguments"


# The fixtures declaring `data_files`.
ADDING_FILES = [name for name in DECLARED if "data_files" in f2kboot.declaration(name)]


@pytest.mark.parametrize("fixture", ADDING_FILES)
def test_data_files_are_the_fixtures_own(fixture: str):
    """A sectioned fixture's `data_files` names files in its own directory (beside its program, as
    on the real machine), neither programs nor DLLs (the disk build places those already)."""
    assert f2kboot.declaration(fixture)["kind"] == "sectioned", "only a sectioned fixture adds files"
    files = f2kboot.data_files(fixture)
    assert files, "an empty data_files: leave it out"
    for path in files:
        assert path.parent == f2kboot.fixture_directory(fixture), f"{path.name}: not a file of its own directory"
        assert path.is_file(), f"{path.name} is missing"
        assert path.suffix.lower() not in (".exe", ".dll"), f"{path.name}: the disk build places it already"


@pytest.mark.parametrize("fixture", SCRIPTS)
def test_script_fixtures_hold_their_script(fixture: str):
    """A script fixture sits in the scripts' group (tests/cmd/<name>/) and holds its script,
    <name>.cmd, and its test module; nothing built (no program, no DLL)."""
    directory = f2kboot.fixture_directory(fixture)
    assert directory.parent.name == f2kboot.SCRIPT_GROUP, f"not under tests/{f2kboot.SCRIPT_GROUP}/"
    assert f2kboot.script_path(fixture).is_file(), f"{fixture}.cmd is missing"
    assert (directory / f"test_{fixture}.py").is_file(), f"test_{fixture}.py is missing"
    built = sorted(path.name for pattern in ("*.exe", "*.dll") for path in directory.glob(pattern))
    assert not built, f"a script fixture holds no binaries: {built}"


def test_script_captures_are_their_scripts_one_block():
    """A captured script fixture's capture is one block, its script run by `cmd /c`, and each of
    its masks matches a line of that block."""
    for fixture in CAPTURED_SCRIPTS:
        blocks = f2kboot.read_capture(fixture)
        f2kboot.script_masks(fixture, f2kboot.declaration(fixture), blocks)
        for mask in f2kboot.declaration(fixture).get("masks", []):
            pattern = f2kboot.mask_pattern(mask)
            assert any(pattern.fullmatch(line) for line in blocks[0].lines), (
                f"{fixture}: the mask matches no line of its block: {mask!r}"
            )


@pytest.mark.parametrize("fixture", SECTIONED)
def test_pending_blocks_give_their_reason(fixture: str):
    """Every pending block says why it is still on the work list ("not yet implemented")."""
    for section, reason in f2kboot.declaration(fixture).get("pending", {}).items():
        assert reason.strip(), f"{section!r}: no reason given"


# Every sectioned fixture, an awaited one included: its skipped sections are declared before its
# capture, so that its first capture never runs them on F2K.
ALL_SECTIONED = [name for name in DECLARED if f2kboot.declaration(name)["kind"] == "sectioned"]


@pytest.mark.parametrize("fixture", ALL_SECTIONED)
def test_skipped_blocks_give_their_reason_and_are_not_pending(fixture: str):
    """`skip` is a table of the sections that must never run on F2K, each with why; none of them is
    also pending, and each is a section of the fixture's source (its f2kt.h section table)."""
    declared = f2kboot.declaration(fixture)
    skip = declared.get("skip", {})
    assert isinstance(skip, dict), "skip is a table: section = reason"
    for section, reason in skip.items():
        assert isinstance(reason, str) and reason.strip(), f"{section!r}: no reason given"
    both = set(skip) & set(declared.get("pending", {}))
    assert not both, f"sections both pending and skipped: {sorted(both)}"
    source = fixture_source(fixture).read_text(encoding="latin-1")
    if skip and '"../common/f2kt.h"' in source:
        unknown = set(skip) - section_table(source)
        assert not unknown, f"skipped sections the source does not declare: {sorted(unknown)}"


# The kernel-mode fixtures: a driver source beside the companion program's (common/f2kd.h).
KERNEL_MODE = [name for name in DECLARED if driver_source(name).is_file()]


def driver_section_table(source: str) -> set[str]:
    """The sections a kernel-mode fixture's driver source lists (common/f2kd.h's f2kd_section_t)."""
    table = re.search(r"f2kd_section_t sections\[\] = \{(.*?)\n\};", source, re.S).group(1)
    return set(re.findall(r'\{\s*"([\w-]+)",', table))


@pytest.mark.parametrize("fixture", KERNEL_MODE)
def test_kernel_mode_fixtures_agree_with_their_drivers(fixture: str):
    """A kernel-mode fixture is a sectioned fixture on f2kt.h whose program hands its driver's
    sections to the driver (F2KD_SECTION, or a section of its own calling f2kd_call): every section
    the driver lists is one of the program's and handed over by it, every section the program hands
    over is the driver's, and both name the fixture (F2KD_NAME). Its group is hal/ or ntoskrnl/,
    the module whose exports it observes."""
    program = fixture_source(fixture).read_text(encoding="latin-1")
    driver = driver_source(fixture).read_text(encoding="latin-1")
    assert '"../common/f2kt.h"' in program and '"../common/f2kdhost.h"' in program
    assert '"../common/f2kd.h"' in driver
    for source in (program, driver):
        assert f'#define F2KD_NAME "{fixture}"' in source, "F2KD_NAME is not the fixture's name"
    handed = (set(re.findall(r"^F2KD_SECTION\((\w+)\)$", program, re.M))
              | set(re.findall(r'f2kd_call\(\w+, "([\w-]+)"\)', program)))
    drivers = driver_section_table(driver)
    assert drivers <= section_table(program), "driver sections the program does not list"
    assert handed == drivers, "the program hands over other sections than the driver lists"
    assert f2kboot.fixture_directory(fixture).parent.name in ("hal", "ntoskrnl")


def test_the_capture_script_lists_bares_modes():
    """bare has no section table: its capture.bat lists its modes, which must be bare.c's."""
    script = (TESTS / "core" / "bare" / "capture.bat").read_text(encoding="latin-1")
    listed = set(re.search(r"for %%M in \(([^)]*)\) do call :cap bare\.exe", script).group(1).split())
    assert listed | {"(default)"} == declared_sections("bare")


def stamp_header() -> Path:
    """The shared header tests/common/stamp.bat appends after the sources it is given (the last
    argument of its srcsum.exe call), so the stamp covers the sources and common/f2kt.h."""
    script = (TESTS / "common" / "stamp.bat").read_text(encoding="latin-1")
    invoked = re.search(r"srcsum\.exe\s+([^\r\n']*)'", script).group(1).split()
    assert invoked[-1] == r"..\..\common\f2kt.h", "stamp.bat must end the source list with the shared header"
    return TESTS / "common" / "f2kt.h"


def source_stamp(fixture: str) -> str:
    """The stamp the fixture's build.bat computes by calling common/stamp.bat (common/srcsum.c):
    the CRC-32 of the sources and f2kt.h, LF."""
    data = b"".join(
        path.read_bytes().replace(b"\r\n", b"\n")
        for path in (*fixture_sources(fixture), stamp_header())
    )
    return f"0x{zlib.crc32(data):08X}"


@pytest.mark.parametrize("fixture", LISTED)
def test_binaries_are_built_from_the_checked_in_source(fixture: str):
    """A binary carries the stamp of the sources it was built from (F2KT-SOURCE-CRC, common/f2kt.h):
    it must be the checked-in sources', so its section table (--list), and its behavior, are the
    sources'. The capture records the stamp of the binary it ran."""
    binary = (f2kboot.fixture_directory(fixture) / f"{fixture}.exe").read_bytes()
    found = re.search(rb"F2KT-SOURCE-CRC=(0x[0-9A-F]{8}|unknown)", binary)
    if found is None or found.group(1) == b"unknown":
        if REQUIRE_SOURCE_STAMPS:
            pytest.fail(f"{fixture}.exe carries no source stamp: rebuild it with tests/build.bat")
        pytest.skip(f"{fixture}.exe predates the source stamp (rebuild with tests/build.bat)")
    assert found.group(1).decode() == source_stamp(fixture), "the binary is stale: rebuild it"
    capture = f2kboot.fixture_directory(fixture) / "output.txt"
    header = capture.read_text(encoding="latin-1").split(">>> ", 1)[0]
    recorded = re.search(r"F2KT-SOURCE-CRC=(0x[0-9A-F]{8})", header)
    assert recorded is None or recorded.group(1) == found.group(1).decode(), (
        "the capture was taken with another binary: recapture it"
    )


def test_the_corpus_names_are_8_3_and_distinct():
    """The disk build puts every sectioned fixture's program and its companions (the other programs,
    the DLLs and the drivers beside it, and the DLLs in its subdirectories) in \\CORPUS, by their upper-cased
    names (the Makefile's corpus loop): each must be an 8.3 name, and no two may meet, or one would
    replace another. An awaited fixture's program counts by its name already. A script fixture's
    boot puts its script there, and cmd.exe beside it (`f2kboot.script_disk`), and a sectioned
    fixture's boot its `data_files` (`f2kboot.corpus_disk`)."""
    def is_8_3(part: str) -> bool:
        stem, dot, extension = part.partition(".")
        return 1 <= len(stem) <= 8 and len(extension) <= 3 and "." not in extension and " " not in part

    seen: dict[str, str] = {"CMD.EXE": "the script fixtures' boots"}
    for fixture in DECLARED:
        kind = f2kboot.declaration(fixture)["kind"]
        if kind == "script":
            names = {f"{fixture}.cmd"}
        elif kind == "sectioned":
            directory = f2kboot.fixture_directory(fixture)
            names = {f"{fixture}.exe"} | {
                path.relative_to(directory).as_posix()
                for pattern in ("*.exe", "*.dll", "*.sys", "*/*.dll") for path in directory.glob(pattern)
            } | {path.name for path in f2kboot.data_files(fixture)}
        else:
            continue
        for name in sorted(names):
            placed = name.upper()
            assert all(is_8_3(part) for part in placed.split("/")), f"{fixture}: {name} is not 8.3"
            assert placed not in seen, f"{fixture}'s {name} meets {seen[placed]}'s in \\CORPUS"
            seen[placed] = fixture


def test_the_pins_check_out():
    """The tests' pins agree with the export specs and the captures (scripts/compat.py --check):
    every pin names an export of a spec, every pinned section has a captured block, every
    scenario pins something, every gap's reason leads with its id."""
    import sys

    result = subprocess.run(
        [sys.executable, str(f2kboot.REPO_ROOT / "scripts" / "compat.py"), "--check"],
        capture_output=True,
        text=True,
    )
    assert result.returncode == 0, result.stderr


def test_check_all_runs_the_test_systems():
    """`make check-all` is the one command a change is verified with: the host unit tests, the
    pins' check and the host scenarios, and the on-target suite, in that order (fastest first)."""
    plan = subprocess.run(["make", "-n", "check-all"], cwd=f2kboot.REPO_ROOT, capture_output=True,
                          text=True, check=True).stdout
    steps = ["cargo test --lib", "scripts/compat.py --check --run", "pytest tests"]
    at = [plan.find(step) for step in steps]
    assert all(index >= 0 for index in at), dict(zip(steps, at))
    assert at == sorted(at), "the steps run fastest first"


def test_userland_replaces_each_program_whole(tmp_path: Path):
    """`make userland`'s copy of each <name>.dll to its <name>.exe (run here alone, over a build
    directory of our own) leaves an unchanged program's file alone and replaces a changed one by a
    new file, never rewriting it in place: a test copying the program onto its disk while another
    worker builds a kernel variant (`disk_with_programs` holds no build lock) must read the old
    file or the new one whole. A `cp` over it truncated it first, and a script fixture booted a
    \\WINNT\\system32\\cmd.exe copied empty: its pipe's `cmd /c` stage could not be run (error
    193)."""
    plan = subprocess.run(["make", "-n", "userland", f"BUILD_DIR={tmp_path}"],
                          cwd=f2kboot.REPO_ROOT, capture_output=True, text=True, check=True).stdout
    # The loop's command, its continued lines with it.
    copy = re.findall(r"^for exe in .*?\bdone$", plan, re.M | re.S)
    assert len(copy) == 1, plan
    release = tmp_path / "userland" / "i686-f2k-pe" / "release"
    release.mkdir(parents=True)
    programs = (makefile_programs("SYSTEM_PROGRAMS") + makefile_programs("CMD_PROGRAM")
                + makefile_programs("TEST_PROGRAMS"))
    for name in programs:
        (release / f"{name}.dll").write_bytes(f"{name} v1".encode())
    subprocess.run(["sh", "-c", copy[0]], check=True)
    first = {name: (release / f"{name}.exe").stat().st_ino for name in programs}
    assert all((release / f"{name}.exe").read_bytes() == f"{name} v1".encode() for name in programs)
    changed = programs[0]
    (release / f"{changed}.dll").write_bytes(b"v2")
    subprocess.run(["sh", "-c", copy[0]], check=True)
    assert (release / f"{changed}.exe").read_bytes() == b"v2"
    assert (release / f"{changed}.exe").stat().st_ino != first[changed], "rewritten in place"
    for name in programs[1:]:
        assert (release / f"{name}.exe").stat().st_ino == first[name], f"{name}.exe replaced"
    assert not list(release.glob("*.tmp")), "a temporary file left behind"


# --- Kernel memory safety ------------------------------------------------------------------------

# The kernel's raw memory forms: volatile reads and writes, and slices built from raw parts. Once a
# process runs, the kernel touches user memory only through the fault-tolerant copy
# (`user::syscall::read_user` / `write_user`): a program owns every page of its own, the TEB and the
# parameters page included, and a raw access to such a page would reach it outside the copy's
# containment. The files below use the raw forms on memory that is not the program's, or before
# any program runs; a new file needs its reason here (or the copy instead).
RAW_ACCESS_ALLOWED = {
    "kernel/src/cm/storage.rs": "the registry's storage, pages of the nonpaged pool: its names, classes"
    " and value data, and a service's staged name",
    "kernel/src/cpu/gdt.rs": "the kernel's own descriptor table",
    "kernel/src/cpu/mod.rs": "the processor's task state segment (its ring-0 stack pointer)",
    "kernel/src/dev/io/manager.rs": "the I/O manager's arena (its DRIVER_OBJECTs, DEVICE_OBJECTs, FILE_OBJECTs"
    " and IRPs) and the loaded drivers' own strings and buffers, kernel memory: a program's buffers"
    " reach a driver only as a system buffer the copy fills and empties",
    "kernel/src/dev/loader.rs": "the kernel image's own export directory, read through the kernel"
    " image window",
    "kernel/src/dev/ntoskrnl.rs": "the ntoskrnl.exe entry points' arguments, a kernel-mode driver's"
    " own memory (its strings, its va_list, its buffers): no system service reaches them",
    "kernel/src/hal/acpi/target.rs": "the firmware's ACPI tables and BIOS area, mapped through the"
    " MMIO region for one read each: no program's memory",
    "kernel/src/hal/exports.rs": "the hal.dll entry points' device registers and buffers, named by"
    " kernel-mode drivers through their resolved imports: no system service reaches them, so no"
    " program's pointer does",
    "kernel/src/hal/exports/io.rs": "the device registers a kernel-mode driver names to hal.dll's"
    " READ_REGISTER_*/WRITE_REGISTER_* entry points: no system service reaches them",
    "kernel/src/hw/ide/disk.rs": "the bus master's descriptor table, a common buffer of the"
    " nonpaged pool the disk alone writes",
    "kernel/src/hw/ioapic.rs": "an I/O APIC's IOREGSEL/IOWIN register window, device memory mapped"
    " uncached through the MMIO region: no program's memory",
    "kernel/src/hw/lapic/target.rs": "the local APIC's xAPIC register page, device memory mapped"
    " uncached through the MMIO region: no program's memory",
    "kernel/src/hw/usb/uhci/qh.rs": "the UHCI schedule's frame list, queue heads and TDs, a common"
    " buffer the controller reads and writes",
    "kernel/src/hw/vbe/screen.rs": "the framebuffer (VBE's or the GOP's), device memory mapped"
    " uncached into the framebuffer region: no program's memory",
    "kernel/src/hw/vbe/trampoline.rs": "the trampoline's run of conventional memory, taken out of"
    " the free lists at boot (no program's page is ever there), and the BIOS's mode list, through"
    " the kernel window",
    "kernel/src/hw/vga.rs": "the text screen's cells, device memory through the kernel window",
    "kernel/src/mem/bootmem.rs": "the boot memory map and the frame database, before any process",
    "kernel/src/mem/kstacks.rs": "(test-hooks builds only) a fresh kernel stack's words, read"
    " through a directory made before its table",
    "kernel/src/mem/paging/boot.rs": "the boot loader's directory and the boot tables, through the"
    " kernel image window, before any process",
    "kernel/src/mem/paging/self_map.rs": "the current directory's entries and page tables, through"
    " its self-map",
    "kernel/src/mem/pool.rs": "the nonpaged pool's blocks, kernel memory mapped in the shared"
    " tables",
    "kernel/src/mem/vm/vads.rs": "an address space's region records (its VADs), a run of pages of the"
    " nonpaged pool (the host tests' heap): no program's memory",
    "kernel/src/ob/sdcache.rs": "the security-descriptor cache's entries, the kernel's slot pages:"
    " a program's descriptor reaches them only as a captured copy",
    "kernel/src/perf.rs": "(perf-trace builds only) the frame-pointer walk of a sampled stack, each"
    " frame checked against the kernel window or the live page tables first",
    "kernel/src/user/syscall.rs": "the copy primitives themselves and the attribution flag",
    "kernel/src/win32k/accel/table.rs": "a long accelerator table's entries, in its block of"
    " the nonpaged pool: a program's entries reach them only through the copy",
    "kernel/src/win32k/posted.rs": "the posted messages' pool: its directory and chunks, pages of the"
    " nonpaged pool, viewed as slices; a program's messages reach them only through the copy",
    "kernel/src/win32k/region.rs": "a large region's rectangles and the algebra's growing lists, in"
    " blocks of the nonpaged pool (the host tests' heap): a program's points and RGNDATA reach"
    " them only through the copy",
    "kernel/src/win32k/text.rs": "the window manager's texts, in its segments of the nonpaged pool,"
    " and the pool blocks a caller's text is staged in: a program's string reaches them only"
    " through the copy",
}
RAW_FORMS = ("read_volatile", "write_volatile", "from_raw_parts")


def kernel_code_lines():
    """Each kernel source file's path (repository-relative) and its lines outside line comments."""
    for path in sorted((f2kboot.REPO_ROOT / "kernel" / "src").rglob("*.rs")):
        relative = str(path.relative_to(f2kboot.REPO_ROOT))
        lines = path.read_text().splitlines()
        yield relative, [(number, line) for number, line in enumerate(lines, start=1)
                         if not line.lstrip().startswith("//")]


def test_raw_memory_access_stays_off_user_memory():
    """Raw memory forms appear only in the files that touch memory no program owns: everything else
    reaches user memory through the fault-tolerant copy."""
    found = {relative for relative, lines in kernel_code_lines()
             if any(form in line for _, line in lines for form in RAW_FORMS)}
    unexpected = sorted(found - set(RAW_ACCESS_ALLOWED))
    assert not unexpected, (
        f"raw memory forms in {unexpected}: reach user memory through read_user/write_user, "
        "or add the file to RAW_ACCESS_ALLOWED with the reason its memory is not a program's"
    )
    stale = sorted(set(RAW_ACCESS_ALLOWED) - found)
    assert not stale, f"RAW_ACCESS_ALLOWED names files without raw forms any more: {stale}"


# The user page-table entries' writers: the address-space manager alone. Everything else maps,
# commits, guards and releases user pages through `mem::vm` (`map_prepared`, `map_zeroed`,
# `commit`, `plant_guard`, `decommit`, `release`), so every user page lies in a region and every
# frame's release goes through the one place that knows which entries own one.
PTE_WRITERS = ("kernel/src/mem/vm.rs", "kernel/src/mem/vm/", "kernel/src/mem/paging.rs")
PTE_FORMS = ("set_user_pte(", "user_pte(", ".set_entry(", "map_user_page(")


def test_only_the_address_space_writes_user_entries():
    """The raw user-entry access appears only in `mem::vm` and the `paging` primitives under it."""
    found = [f"{relative}:{number}" for relative, lines in kernel_code_lines()
             if not relative.startswith(PTE_WRITERS)
             for number, line in lines if any(form in line for form in PTE_FORMS)]
    assert not found, f"user page-table entries written outside mem::vm: {found}"


# --- The process record ---------------------------------------------------------------------------

# The `current_mut()` call sites in the kernel: each handed out an aliasable `&'static mut Process`.
# The records are shared now, each part behind its own lock, so none is left. The count may only go
# down.
CURRENT_MUT_SITES = 0


def test_current_mut_call_sites_only_go_down():
    """New code takes the process part it needs as a parameter instead of reaching for the
    `&'static mut` singleton; the recorded count is the ceiling, lowered as sites go."""
    call = re.compile(r"(?<!fn )\bcurrent_mut\(\)")
    sites = sum(
        len(call.findall(path.read_text()))
        for path in (f2kboot.REPO_ROOT / "kernel" / "src").rglob("*.rs")
    )
    assert sites <= CURRENT_MUT_SITES, (
        f"{sites} current_mut() call sites, above the ceiling of {CURRENT_MUT_SITES}: pass the "
        "process part the code needs as a parameter instead"
    )
    assert sites == CURRENT_MUT_SITES, (
        f"{sites} current_mut() call sites, below the recorded {CURRENT_MUT_SITES}: lower "
        f"CURRENT_MUT_SITES in tests/harness/test_repository.py to {sites} so the ratchet holds"
    )


# --- The system DLLs as Windows 2000 builds them --------------------------------------------------

import tomllib


def dll_exports(dll: str) -> list[dict]:
    """A DLL's implemented and stubbed exports (its spec's catalogued records, without an impl,
    left out)."""
    spec = tomllib.loads((f2kboot.REPO_ROOT / "userland" / dll / "exports.toml").read_text())
    return [export for export in spec["export"] if "impl" in export]


# The DLLs F2K builds: the userland workspace's crates with an export spec (ntdll, kernel32, msvcrt,
# advapi32, user32, gdi32, shell32), by module name.
BUILT_DLLS = sorted(path.parent.name for path in (f2kboot.REPO_ROOT / "userland").glob("*/exports.toml")
                    if (path.parent / "Cargo.toml").is_file())


def test_no_export_is_a_kernel_served_win32_service():
    """Every kernel32 export is kernel32's own code over ntdll: the kernel serves no Win32 service
    and has no Win32 layer (kernel/src/compat), and the specs' transitional kinds (impl service,
    legacy and floor, served from 0x2000, and the unimplemented stubs) are gone: exportgen no longer
    reads them. Only Windows 2000's system services (impl syscall) enter the kernel: ntdll's, and
    user32's and gdi32's win32k calls."""
    transitional = [
        f"{spec.parent.name}/{export['name']}"
        for spec in sorted((f2kboot.REPO_ROOT / "userland").glob("*/exports.toml"))
        for export in tomllib.loads(spec.read_text())["export"]
        if {"service", "legacy", "floor", "unimplemented"} & set(export.get("impl", {}))
    ]
    assert not transitional, (
        f"exports served by the kernel as Win32 services, or stubs: {transitional}: write them in "
        "the DLL's user-mode code over ntdll's system services"
    )
    assert not (f2kboot.REPO_ROOT / "kernel" / "src" / "compat").exists(), (
        "kernel/src/compat is back: the kernel speaks NT; Win32 is kernel32's user-mode code"
    )


def test_the_spec_lists_every_fixture_import():
    """Every import of every corpus fixture, a delay-loaded one too, names a DLL F2K builds and an
    export its spec implements or stubs, so every fixture loads, its blocks failing one by one as
    they wait: the loader stops at the first missing import. A fixture's own companion DLLs (beside it, as dllmain's) are its
    own."""
    exported = {dll: {e["name"] for e in dll_exports(dll)} for dll in BUILT_DLLS}
    for exe in sorted(TESTS.glob("*/*/*.exe")):
        companions = {path.name.lower() for path in exe.parent.rglob("*.dll")}
        for module, names in pe_imports(exe).items():
            if module in companions:
                continue
            dll = module.removesuffix(".dll")
            assert dll in exported, f"{exe.name} imports from {module}, which F2K does not build"
            missing = sorted(set(names) - exported[dll])
            assert not missing, f"{exe.name} imports {missing} from {module}"


def pe_imports(path: Path) -> dict[str, list[str]]:
    """A PE image's imports (scripts/pe.py's reading): module (lower case) -> imported names (`#n`
    for an ordinal), the load-time table's and the delay-load table's alike: a delay-loaded import
    F2K lacks fails on its first call rather than at the load."""
    found: dict[str, list[str]] = {}
    for module, _, names in pe.imports(pe.Image(path.read_bytes())):
        found.setdefault(module.lower(), []).extend(names)
    return found


def built_dll(builder, dll: str) -> Path:
    builder([])
    return f2kboot.REPO_ROOT / "target" / "userland" / "i686-f2k-pe" / "release" / f"{dll}.dll"


def test_kernel32_imports_nothing_but_ntdll(builder):
    """kernel32.dll's imports name ntdll.dll at most: Windows 2000's kernel32 imports ntdll alone."""
    modules = set(pe_imports(built_dll(builder, "kernel32")))
    assert modules <= {"ntdll.dll"}, modules


# The DLLs that enter the kernel through win32k's services, as Windows 2000's do: their own stubs,
# on win32k's numbers (table 1: 0x1000 to 0x1FFF).
WIN32K_CLIENTS = {"user32", "gdi32"}

# A disassembled line (llvm-objdump's and GNU objdump's alike): its address and its bytes in hex,
# then, for an instruction, a tab and its mnemonic. A GNU line carrying only the rest of a long
# instruction's bytes has no mnemonic, and is no instruction of its own.
DISASSEMBLED = re.compile(r"^\s*[0-9a-f]+:\s*((?:[0-9a-f]{2} ?)+)(\s*\t\s*\S)?")

# A win32k service stub, as exportgen lays it out: `mov eax, <0x1000-0x1FFF>`, `lea edx, [esp+4]`,
# `int 2Eh`.
STUB = re.compile(rb"\xB8[\x00-\xFF][\x10-\x1F]\x00\x00\x8D\x54\x24\x04\xCD\x2E", re.DOTALL)


def int2eh_gates(path: Path) -> tuple[int, int]:
    """A DLL's `int 2Eh` instructions, decoded (objdump's disassembly of its executable sections:
    only an instruction counts, not a CD 2E byte pair inside another one, a call's displacement
    say): how many are win32k service stubs and how many are not.

    The stubs are found in the disassembled bytes rather than in the instructions: the disassembly
    is a linear sweep, and a jump table the compiler left in the code just before a stub can take
    the stub's first bytes into its last bogus instruction."""
    tool = shutil.which("llvm-objdump") or shutil.which("objdump")
    assert tool, "no objdump to disassemble the DLLs with (llvm-objdump or binutils' objdump)"
    listing = subprocess.run([tool, "-d", str(path)], capture_output=True, text=True, check=True)
    code = bytearray()
    gates = []
    for line in listing.stdout.splitlines():
        if not (found := DISASSEMBLED.match(line)):
            continue
        instruction = bytes.fromhex(found.group(1))
        if found.group(2) and instruction == b"\xCD\x2E":
            gates.append(len(code))
        code += instruction
    stubs = {found.end() - 2 for found in STUB.finditer(code)}
    return len(stubs), sum(gate not in stubs for gate in gates)


@pytest.mark.parametrize("dll", [dll for dll in BUILT_DLLS if dll != "ntdll"])
def test_the_dlls_enter_the_kernel_as_windows_2000s_do(builder, dll: str):
    """Windows 2000's DLLs above ntdll enter the kernel only as theirs do: user32 and gdi32 through
    win32k's services alone (every `int 2Eh` in their code is one of their stubs on a win32k
    number, one stub for each service their spec declares), every other DLL never (no `int 2Eh`:
    its exports are user-mode code over ntdll)."""
    path = built_dll(builder, dll)
    stubs, others = int2eh_gates(path)
    assert others == 0, f"{others} of {dll}'s int 2Eh instructions are no win32k stub's"
    spec = tomllib.loads((f2kboot.REPO_ROOT / "userland" / dll / "exports.toml").read_text())
    services = sum("syscall" in export.get("impl", {}) for export in spec["export"])
    assert stubs == (services if dll in WIN32K_CLIENTS else 0), (
        f"{dll} holds {stubs} win32k stubs; its spec declares {services} services"
    )
