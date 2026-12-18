"""Boot F2K in QEMU for the test suites.

Three pieces the test modules share:

- builds: `make disk`, and `make kernel` with each other set of cargo features, its disk the plain
  one with the kernel swapped in (`swap_kernel`), kept per feature set under target/qemu/builds
  and reused for the rest of the test run, and by later runs while the sources are unchanged
  (`source_fingerprint`; the builds serialize across pytest-xdist workers on a file lock: they
  share cargo's target directory);
- boots: QEMU with COM1 logged to a file, the disk loaded into guest memory as a Multiboot module
  for the kernel's RAM disk (`storage_args`), or attached to the IDE controller as a snapshot (a
  test declaring `storage = "ide"`, a Limine boot, or a run with F2K_STORAGE=ide), or attached
  through a USB controller as a key while the module carries it to the kernel (a run with
  F2K_STORAGE=usb or F2K_STORAGE=xhci, whose kernel enumerates the key's LUN itself and mounts
  the key's partition as the boot volume), so boots run side by side, or a kept copy of it
  attached as it is, for a boot
  whose writes a later boot or the host reads (`kept_disk`, `read_volume`), stopped as soon as the
  caller's check has its answer;
- checks: the kernel cases' expected-string rules (`Expectation`, `matches`; a whole line,
  `matches_whole`), and the corpus's capture blocks
  compared against the program output a boot carries (`Block`, `blocks`); a sectioned fixture's
  tests come from its declaration, tests/<dll>/<fixture>/fixture.toml (`corpus_test`); a
  fixture's blocks run in one boot (but those of its `separate` sections, each in its own:
  `batch_of`), each its own process, and each is compared on its own part of the log
  (`boot_batch`, `Batch`);
- the text screen: a boot that asks for it carries a QMP socket, and the machine's VGA text page is
  read through it while QEMU still runs (`read_text_screen`, `TextScreen`), or drawn as QEMU shows
  it (`screendump`, a PNG; `read_png`, `differing_cells`);
- the screen baselines: a screen test's dumps compared, pixel for pixel, with the PNGs committed
  beside it, tests/screens/<program>/ (`check_screens`); a changed or missing one rewritten there by the
  canonical encoder (`encode_png`) and the test failed, so committing the file accepts it;
- the graphics smoke tests: a program's drawing dumped at its boot's end (`boot_painting`), COM1
  held to the lines every such test needs (`check_painted`), and the dump read (`read_screen`,
  `pixels_not`; the colours `DESKTOP` and `FACE`);
- the keyboard: a fixture declaring `keys` has its interactive blocks' keys pressed through QMP as
  each block asks for them (`KeyPresser`); a core test presses its own chords (`press`), or sends
  the monitor's `sendkey` (`sendkey`); a screen test's program that says it is ready has the screen
  dumped, then its window closed by Alt+F4 (`ShotAndClose`);
- the core tests' boots: a copy of the disk with programs added, booted, then removed
  (`boot_with_programs`), and the lines a failure's message ends with (`failure_context`).
"""
from __future__ import annotations

import contextlib
import ctypes
import ctypes.util
import fcntl
import functools
import hashlib
import json
import os
import re
import shutil
import socket
import struct
import subprocess
import sys
import tempfile
import threading
import time
import tomllib
import zlib
from dataclasses import dataclass, field
from pathlib import Path
from typing import Callable, Iterator

REPO_ROOT = Path(__file__).resolve().parent.parent
TESTS = REPO_ROOT / "tests"
QEMU = os.environ.get("QEMU", "qemu-system-i386")
WORK = REPO_ROOT / "target" / "qemu"
# The kernel's cargo profile the suite builds and boots (the Makefile's TEST_PROFILE, which
# `make test` passes on): checked, the default, or release / dev. Each builds in its own directory.
PROFILE = os.environ.get("F2K_KERNEL_PROFILE") or "checked"
BUILT = REPO_ROOT / "target" / "x86-f2k" / ("debug" if PROFILE == "dev" else PROFILE)
BUILT_KERNEL = BUILT / "f2k-kernel"
BUILT_NTOSKRNL = BUILT / "ntoskrnl.exe"
BUILT_DISK = BUILT / "f2k-disk.img"


# --- Builds -----------------------------------------------------------------------------------


@dataclass(frozen=True)
class Build:
    """A built kernel ELF and the disk image built with it."""

    kernel: Path
    disk: Path


class BuildError(Exception):
    """A build's make failed; the message carries the output's tail."""


def read_text(path: Path) -> str | None:
    """A small state file's contents, or None when there is none."""
    try:
        return path.read_text()
    except FileNotFoundError:
        return None


# How long one build's make may take before the build counts as failed (a cargo blocked on another
# holder of its own lock, for instance, would otherwise hang every worker). Seconds; overridable.
BUILD_TIMEOUT = float(os.environ.get("F2K_BUILD_TIMEOUT", "1200"))


# --- What a build was made from -------------------------------------------------------------------
#
# A build directory is reused, across test runs too, for as long as the sources it was built from
# are unchanged. Neither make nor cargo can say so cheaply: the Makefile's targets are phony
# (`make disk` always remakes the image, about 1.3 s), and cargo's own check costs about 0.8 s a
# feature set even when nothing recompiles, serialized on the build lock. So each build records a
# digest of everything it reads (`source_fingerprint`): git's view of the checkout, exact on
# content (the index's blob ids for the files git status reports unchanged, which it re-reads when
# their stat information cannot be trusted; the content of each modified or untracked file), the
# inputs git ignores (the Cargo.lock files, Limine's binaries), the toolchain (`rustc -vV`: the
# channel is an undated nightly) and the environment make and cargo read. A request whose digest
# differs from the recorded one rebuilds.

# The checkout's files no build reads, by path: changing one keeps the builds. Every other file
# counts, tracked or not.
NOT_BUILD_INPUTS = re.compile(r"(^|/)[^/]*\.md$|^tests/.*\.py$|^\.scratch/")
# The inputs git ignores, relative to the checkout (globs; a missing one counts as missing).
IGNORED_BUILD_INPUTS = ("Cargo.lock", "*/Cargo.lock", "*/*/Cargo.lock", "boot/limine/limine",
                        "boot/limine/limine-bios.sys")
# The environment a build reads besides the Makefile's own variables (`VAR ?= …`).
BUILD_ENVIRONMENT = re.compile(r"^(RUST|CARGO|F2K_)")
# The F2K_ variables only the boots read, never a build: changing one keeps the builds.
RUN_ENVIRONMENT = frozenset({"F2K_HAL"})


def source_fingerprint(root: Path = REPO_ROOT) -> str | None:
    """A digest of everything `make disk` reads in the checkout at `root` (see above), or None when
    git cannot tell (nothing is reused then)."""

    def run(*command: str) -> bytes:
        return subprocess.run(command, cwd=root, check=True, capture_output=True).stdout

    try:
        # Without optional locks, status leaves the index alone (a concurrent git command's).
        status = run("git", "--no-optional-locks", "status", "--porcelain=v2", "-z",
                     "--untracked-files=all", "--ignore-submodules=all", "--no-renames")
        index = run("git", "ls-files", "--stage", "-z")
        toolchain = run("rustc", "-vV")
    except (OSError, subprocess.CalledProcessError):
        return None
    files: dict[str, str] = {}
    for entry in index.decode("utf-8", "surrogateescape").split("\0"):
        if entry:
            info, path = entry.split("\t", 1)
            files[path] = info
    # The files git reports changed (modified, added, deleted, unmerged, untracked): their content.
    records = iter(status.decode("utf-8", "surrogateescape").split("\0"))
    for record in records:
        kind = record[:1]
        if kind == "1":
            path = record.split(" ", 8)[8]
        elif kind == "2":
            path = record.split(" ", 9)[9]
            next(records, None)  # the path it was renamed from
        elif kind == "u":
            path = record.split(" ", 10)[10]
        elif kind == "?":
            path = record[2:]
        else:
            continue
        files[path] = content_digest(root / path)
    digest = hashlib.sha256()
    for path in sorted(files):
        if not NOT_BUILD_INPUTS.search(path):
            digest.update(f"{path}\0{files[path]}\n".encode("utf-8", "surrogateescape"))
    for pattern in IGNORED_BUILD_INPUTS:
        for path in sorted(root.glob(pattern)) or [root / pattern]:
            relative = path.relative_to(root).as_posix()
            if not relative.startswith(("target/", ".")):
                digest.update(f"{relative}\0{content_digest(path)}\n".encode())
    digest.update(toolchain)
    makefile = read_text(root / "Makefile") or ""
    names = set(re.findall(r"^(\w+)\s*\?=", makefile, re.M))
    for name in sorted(os.environ):
        if name in names or (BUILD_ENVIRONMENT.match(name) and name not in RUN_ENVIRONMENT):
            digest.update(f"{name}={os.environ[name]}\n".encode("utf-8", "surrogateescape"))
    return digest.hexdigest()


def content_digest(path: Path) -> str:
    """A file's content as a digest, with its executable bit (a symbolic link's target), or
    "missing"."""
    try:
        if path.is_symlink():
            return "link " + os.readlink(path)
        executable = "x " if os.access(path, os.X_OK) else ""
        return executable + hashlib.sha256(path.read_bytes()).hexdigest()
    except (FileNotFoundError, NotADirectoryError, IsADirectoryError):
        return "missing"


def run_fingerprint(run_id: str) -> str | None:
    """The sources' fingerprint as this test run (`run_id`) first saw them, taken once per run, by
    the first request that takes the build lock (the caller holds it)."""
    path = WORK / "builds" / "run.sources"
    recorded = read_text(path)
    if recorded is not None and recorded.startswith(run_id + "\n"):
        return recorded.split("\n", 1)[1] or None
    fingerprint = source_fingerprint()
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(f"{run_id}\n{fingerprint or ''}")
    return fingerprint


# A feature build's disk differs from the plain build's only by the kernel's files on it: the boot
# loader's ELF Limine boots and the kernel's image in the system directory (the Makefile's disk
# target copies both). So a feature set is built with `make kernel` alone, and its disk is a copy
# of the plain build's with those two files written over (`swap_kernel`), about 0.1 s instead of
# the disk target's 1.3 s. Each is (the built file's name, its path on the volume).
KERNEL_FILES = (("f2k-kernel", "::/f2k-kernel"), ("ntoskrnl.exe", "::/WINNT/system32/ntoskrnl.exe"))


def build(features: list[str], run_id: str) -> Build:
    """The kernel and disk built with `features`, then reused: by the rest of the test run
    (`run_id`), and by later runs for as long as the sources are those it was built from
    (`source_fingerprint`). The plain build is `make disk`; a feature build is `make kernel` and the
    plain build's disk with its kernel swapped in (`KERNEL_FILES`). A build that failed in this run
    fails every later request at once, with its output."""
    key = "+".join(features) or "default"
    if PROFILE != "dev":
        key = f"{PROFILE}-{key}"
    out = WORK / "builds" / key
    built = Build(out / "f2k-kernel", out / "f2k-disk.img")
    marker = out / "run-id"
    sources = out / "sources"
    failed = WORK / "builds" / f"{key}.failed"
    arguments = make_arguments(features)
    command = " ".join(arguments)
    # Already taken by this run: the marker is written only once the build's files are in place,
    # and nothing rewrites them within a run, so this check needs no lock (and does not wait behind
    # another worker's build of a different feature set).
    if read_text(marker) == run_id:
        return built
    # The disk the kernel goes onto (taking the lock itself, so before this build takes it).
    base = build([], run_id) if features else None
    WORK.mkdir(parents=True, exist_ok=True)
    with open(WORK / "build.lock", "w") as lock:
        fcntl.flock(lock, fcntl.LOCK_EX)
        if read_text(marker) == run_id:
            return built
        recorded = read_text(failed)
        if recorded is not None and recorded.startswith(run_id + "\n"):
            raise BuildError(recorded.split("\n", 1)[1])
        # Built from the sources this run started with (by an earlier run): reused, and claimed for
        # this run, so no later request in it rebuilds the files under a boot reading them.
        fingerprint = run_fingerprint(run_id)
        if fingerprint is not None and read_text(sources) == f"{fingerprint}\n{command}":
            marker.write_text(run_id)
            return built
        before = source_fingerprint()

        def fail(error: str) -> BuildError:
            failed.parent.mkdir(parents=True, exist_ok=True)
            failed.write_text(f"{run_id}\n{error}")
            return BuildError(error)

        try:
            made = subprocess.run(
                arguments,
                cwd=REPO_ROOT,
                stdout=subprocess.PIPE,
                stderr=subprocess.STDOUT,
                text=True,
                timeout=BUILD_TIMEOUT,
            )
            if made.returncode != 0:
                tail = "\n".join(made.stdout.splitlines()[-40:])
                raise fail(f"{command} failed:\n{tail}")
        except subprocess.TimeoutExpired:
            raise fail(f"{command} did not finish within {BUILD_TIMEOUT:.0f} s (F2K_BUILD_TIMEOUT)") from None
        # The stamps say what the make built: a concurrent `make` in the same tree would show.
        mismatch = build_mismatch(Build(BUILT_KERNEL, BUILT_KERNEL if base else BUILT_DISK), features)
        if mismatch is not None:
            raise fail(f"{command} left another build: {mismatch}")
        after = source_fingerprint()
        shutil.rmtree(out, ignore_errors=True)
        out.mkdir(parents=True)
        shutil.copy2(BUILT_KERNEL, out / "f2k-kernel")
        shutil.copy2(stamp_path(BUILT_KERNEL), stamp_path(out / "f2k-kernel"))
        if base is not None:
            shutil.copy2(BUILT_NTOSKRNL, out / "ntoskrnl.exe")
            try:
                swap_kernel(base.disk, out, built.disk)
            except RuntimeError as error:
                raise fail(str(error)) from None
            shutil.copy2(stamp_path(BUILT_KERNEL), stamp_path(built.disk))
        else:
            shutil.copy2(stamp_path(BUILT_DISK), stamp_path(built.disk))
            # The disk build deletes and recreates its image, so a hard link keeps this one intact
            # through later builds (and costs no copy of the 64 MiB).
            try:
                os.link(BUILT_DISK, built.disk)
            except OSError:
                shutil.copy2(BUILT_DISK, built.disk)
        # What it was built from, for the later runs: only when the sources held still through the
        # build (an edit during it leaves a build of no one state, which this run alone uses), and,
        # for a feature build, its disk came from those sources too.
        if before is not None and before == after and (
                base is None
                or read_text(base.disk.parent / "sources") == f"{before}\n{' '.join(make_arguments([]))}"):
            sources.write_text(f"{before}\n{command}")
        marker.write_text(run_id)
    return built


def prebuild(feature_sets: list[list[str]], run_id: str, stop: threading.Event) -> None:
    """Build each of `feature_sets` for the run `run_id` (`build`), in order, until `stop` is set:
    a worker's thread builds them ahead of the tests that boot them, so a test finds its build
    made rather than waiting its turn on the build lock. A failed build is left to the tests that
    need it, which report it."""
    for features in feature_sets:
        if stop.is_set():
            return
        try:
            build(features, run_id)
        except BuildError:
            pass


def make_arguments(features: list[str]) -> list[str]:
    """The make that builds `features`: the disk for the plain build, the kernel alone for the
    others (their disk is the plain one's, the kernel swapped in). Every build has the debug port,
    COM1, which the boots log (the Makefile's DEBUGPORT), and the test hooks, the diagnostic boots a
    test arms by kernel option (`testhook=<name>`, `stoptest=<kind>`; the Makefile's TEST_HOOKS):
    one build serves them all, whatever the profile."""
    target = "kernel" if features else "disk"
    return ["make", target, f"CARGO_FEATURES={','.join(features)}", f"KERNEL_PROFILE={PROFILE}",
            "DEBUGPORT=1", "TEST_HOOKS=1"]


def swap_kernel(base: Path, files: Path, disk: Path) -> None:
    """Write `disk`: a copy of the disk image `base` with the kernel's files (`KERNEL_FILES`) from
    the directory `files` written over its own."""
    shutil.copyfile(base, disk)
    for name, place in KERNEL_FILES:
        try:
            subprocess.run(["mcopy", "-o", "-i", f"{disk}{PARTITION}", str(files / name), place],
                           check=True, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)
        except subprocess.CalledProcessError as error:
            disk.unlink(missing_ok=True)
            raise RuntimeError(f"swapping {name} onto {disk.name} failed:\n{error.stdout}") from None


# How long the leftovers are kept: a build directory serves every run while the sources it was
# built from are unchanged (each run that uses it rewrites its marker), so one unused for a week
# belongs to sources or a feature set gone by; a build that never finished (no marker), a recorded
# failure and a run's fingerprint serve only their own run, so one an hour old belongs to no run
# still going; a log is kept for two days for inspection (each test rewrites its own, so only
# removed or renamed tests' logs grow old); a disk variant outlives its boot only when the boot's
# process died.
CACHE_AGE = 7 * 86400.0
BUILD_AGE = 3600.0
LOG_AGE = 2 * 86400.0


def prune(work: Path = WORK, now: float | None = None) -> None:
    """Remove the earlier runs' leftovers under `work`: builds unused for a while, unfinished ones
    and recorded build failures, stale logs, and stray disk variants. Called once per test session,
    before anything builds."""
    now = time.time() if now is None else now

    def older(path: Path, age: float) -> bool:
        try:
            return now - path.stat().st_mtime > age
        except FileNotFoundError:
            return False

    builds = work / "builds"
    for entry in builds.iterdir() if builds.is_dir() else ():
        if entry.is_dir():
            # A build's last use is its marker's time (written last); one without a marker never
            # finished.
            marker = entry / "run-id"
            if older(marker, CACHE_AGE) if marker.exists() else older(entry, BUILD_AGE):
                shutil.rmtree(entry, ignore_errors=True)
        elif older(entry, BUILD_AGE):
            entry.unlink(missing_ok=True)
    for directory, age in (
        (work / "logs", LOG_AGE),
        (work / "profiles", LOG_AGE),
        (work / "variants", BUILD_AGE),
    ):
        for entry in directory.iterdir() if directory.is_dir() else ():
            if entry.is_file() and older(entry, age):
                entry.unlink(missing_ok=True)


def last_build() -> Build:
    """The kernel and disk the last `make disk` left (whatever its features: see `build_mismatch`)."""
    return Build(BUILT_KERNEL, BUILT_DISK)


# --- Build stamps -------------------------------------------------------------------------------
#
# The Makefile writes what each build was made with beside it: the kernel target beside the ELF,
# the disk target beside the image (`<file>.build`, `key=value` lines; removed before a build,
# written once it succeeded). A boot of a build on disk (`--no-build`) checks them against what the
# test needs, so a feature build left by the last `make disk` is never mistaken for the plain one.


def stamp_path(path: Path) -> Path:
    """Where the Makefile records what `path` (the kernel ELF, the disk image) was built with."""
    return path.with_name(path.name + ".build")


def read_stamp(path: Path) -> dict[str, str] | None:
    """The build stamp of `path`, None when it has none."""
    text = read_text(stamp_path(path))
    if text is None:
        return None
    return dict(line.split("=", 1) for line in text.splitlines() if "=" in line)


def feature_set(features) -> tuple[str, ...]:
    """A feature list in one canonical form (sorted, no blanks)."""
    if isinstance(features, str):
        features = features.split(",")
    return tuple(sorted({feature.strip() for feature in features if feature.strip()}))


def describe_features(features) -> str:
    return ",".join(feature_set(features)) or "(default)"


def unstamped(build: Build) -> str | None:
    """Why `build` cannot be told apart from any other (a file without its stamp), or None."""
    for path in (build.kernel, build.disk):
        if read_stamp(path) is None:
            return (f"{path.relative_to(REPO_ROOT) if path.is_relative_to(REPO_ROOT) else path} "
                    "has no build stamp: run `make disk` (with the features the tests need)")
    return None


def build_mismatch(build: Build, features: list[str], profile: str | None = None) -> str | None:
    """Why `build` is not the kernel and disk built with `features` (and the cargo `profile`, by
    default this run's); None when it is."""
    missing = unstamped(build)
    if missing is not None:
        return missing
    profile = profile or PROFILE
    for path in (build.kernel, build.disk):
        built_profile = read_stamp(path).get("profile", "dev")
        if built_profile != profile:
            return (f"{path.name} was built with the {built_profile} profile; this run boots {profile} "
                    f"(KERNEL_PROFILE, F2K_KERNEL_PROFILE)")
    for path in (build.kernel, build.disk):
        # A stamp from before the switch has no line: those builds always had the port.
        if read_stamp(path).get("debugport", "1") != "1":
            return (f"{path.name} was built without the debug port, which the boots log "
                    f"(`make disk`, DEBUGPORT=1, or run without --no-build)")
        # A stamp from before the hooks has no line: those builds had none.
        if read_stamp(path).get("testhooks", "0") != "1":
            return (f"{path.name} was built without the test hooks, which the diagnostic boots "
                    f"arm (`make disk TEST_HOOKS=1`, or run without --no-build)")
    want = feature_set(features)
    kernel = feature_set(read_stamp(build.kernel).get("features", ""))
    disk = feature_set(read_stamp(build.disk).get("features", ""))
    if kernel == want and disk == want:
        return None
    if kernel == disk:
        built = f"features {describe_features(kernel)}"
    else:
        built = f"a kernel with features {describe_features(kernel)} and a disk with {describe_features(disk)}"
    make = f"make disk CARGO_FEATURES={','.join(want)}" if want else "make disk"
    if profile != "release":  # the Makefile's KERNEL_PROFILE default
        make += f" KERNEL_PROFILE={profile}"
    return (f"the build on disk has {built}; this test needs {describe_features(want)} "
            f"(`{make}`, or run without --no-build)")


# --- The boots' clock -------------------------------------------------------------------------

# A boot's bounds (a kernel case's timeout, each corpus block's) say how long the boot may take on
# an idle machine. The suite runs its boots side by side (`-n`), and there a QEMU waits for a core,
# or runs on a slower one (an efficiency core), so its guest gets less done per second of the wall
# clock. Measured on a 12-core M2 Pro (8 performance and 4 efficiency cores), the boots of a
# `-n 12` run took 1.54 times their wall time at `-n 4` (the median; 1.77 at the 90th percentile),
# while QEMU's own work, the instructions it retired, stayed within 2%. So the bounds are counted on
# each boot's own clock (`BootClock`): the wall clock less the time the load took from that QEMU.
# With that, the same boots came to 1.05 times their `-n 4` time (1.10 at the 90th percentile). A
# guest waiting (a Sleep, a hang at HLT) gives none of its time back: only waiting for a core and
# slower cores are taken out.


class _RusageInfoV6(ctypes.Structure):
    """macOS's `struct rusage_info_v6` (<sys/resource.h>), read by `proc_pid_rusage`. Its times are
    in Mach absolute time units."""

    _fields_ = [("ri_uuid", ctypes.c_uint8 * 16)] + [(name, ctypes.c_uint64) for name in (
        "ri_user_time", "ri_system_time", "ri_pkg_idle_wkups", "ri_interrupt_wkups", "ri_pageins",
        "ri_wired_size", "ri_resident_size", "ri_phys_footprint", "ri_proc_start_abstime",
        "ri_proc_exit_abstime", "ri_child_user_time", "ri_child_system_time",
        "ri_child_pkg_idle_wkups", "ri_child_interrupt_wkups", "ri_child_pageins",
        "ri_child_elapsed_abstime", "ri_diskio_bytesread", "ri_diskio_byteswritten",
        "ri_cpu_time_qos_default", "ri_cpu_time_qos_maintenance", "ri_cpu_time_qos_background",
        "ri_cpu_time_qos_utility", "ri_cpu_time_qos_legacy", "ri_cpu_time_qos_user_initiated",
        "ri_cpu_time_qos_user_interactive", "ri_billed_system_time", "ri_serviced_system_time",
        "ri_logical_writes", "ri_lifetime_max_phys_footprint", "ri_instructions", "ri_cycles",
        "ri_billed_energy", "ri_serviced_energy", "ri_interval_max_phys_footprint",
        "ri_runnable_time", "ri_flags", "ri_user_ptime", "ri_system_ptime", "ri_pinstructions",
        "ri_pcycles", "ri_energy_nj", "ri_penergy_nj", "ri_secure_time_in_system",
        "ri_secure_ptime_in_system", "ri_neural_footprint", "ri_lifetime_max_neural_footprint",
        "ri_interval_max_neural_footprint")] + [("ri_reserved", ctypes.c_uint64 * 9)]


RUSAGE_INFO_V6 = 6
# The performance-core time a QEMU must have run before its rate there is trusted (seconds).
RATE_SAMPLE = 0.5


@functools.cache
def _darwin_libc() -> tuple[ctypes.CDLL, float] | None:
    """The C library and the seconds in one Mach absolute time unit, on macOS; None elsewhere."""
    if sys.platform != "darwin":
        return None

    class Timebase(ctypes.Structure):
        _fields_ = [("numer", ctypes.c_uint32), ("denom", ctypes.c_uint32)]

    libc = ctypes.CDLL(ctypes.util.find_library("c"), use_errno=True)
    timebase = Timebase()
    if libc.mach_timebase_info(ctypes.byref(timebase)) != 0 or timebase.denom == 0:
        return None
    return libc, timebase.numer / timebase.denom / 1e9


def time_lost(pid: int) -> float | None:
    """The seconds the host's load has taken from process `pid` so far, or None where the host does
    not tell (or the process is gone).

    On macOS (`proc_pid_rusage`): the time its threads were runnable but not running, and the time
    its work took beyond what it would have on the performance cores (its instructions at its own
    rate there, once it has run there long enough to measure it). On Linux: the time its threads
    waited on a run queue (/proc/<pid>/task/*/schedstat)."""
    darwin = _darwin_libc()
    if darwin is not None:
        libc, tick = darwin
        info = _RusageInfoV6()
        if libc.proc_pid_rusage(pid, RUSAGE_INFO_V6, ctypes.byref(info)) != 0:
            return None
        cpu = (info.ri_user_time + info.ri_system_time) * tick
        waiting = max(info.ri_runnable_time * tick - cpu, 0.0)
        on_performance = (info.ri_user_ptime + info.ri_system_ptime) * tick
        slower = 0.0
        if on_performance >= RATE_SAMPLE and info.ri_pinstructions:
            at_performance_rate = info.ri_instructions * on_performance / info.ri_pinstructions
            slower = max(cpu - at_performance_rate, 0.0)
        return waiting + slower
    if sys.platform.startswith("linux"):
        try:
            tasks = list(Path(f"/proc/{pid}/task").iterdir())
            return sum(int((task / "schedstat").read_text().split()[1]) for task in tasks) / 1e9
        except (OSError, ValueError, IndexError):
            return None
    return None


class BootClock:
    """A boot's clock, which its bounds are counted on: the seconds since it was made, less the time
    the host's load has taken from the boot's QEMU (`time_lost`) once `attach` names it. Never runs
    backwards; where the host does not tell, it is the wall clock."""

    def __init__(self):
        self.started = time.monotonic()
        self.pid: int | None = None
        self.lost = 0.0
        self.last = 0.0

    def attach(self, pid: int) -> None:
        self.pid = pid

    def elapsed(self) -> float:
        if self.pid is not None:
            lost = time_lost(self.pid)
            if lost is not None:  # None once QEMU is gone: the last reading stands
                self.lost = max(self.lost, lost)
        self.last = max(self.last, time.monotonic() - self.started - self.lost)
        return self.last


# The line the kernel starts a boot's first program with (process/runner.rs): what comes before it
# is the boot's fixed cost, timed per boot (`FirstProgram`).
FIRST_PROGRAM = "F2K: process 1 of "
# How often a boot's log is read until that line shows (seconds), so the time is good to about a
# hundredth of a second; every 0.1 s after it, as before.
FIRST_PROGRAM_POLL = 0.01
# The line a boot's log file ends its COM1 lines with: the time to the first program.
FIRST_PROGRAM_TIMING = re.compile(
    r"^--- f2kboot: first program after (\d+\.\d+) s \((\d+\.\d+) s on the boot's clock\) ---$",
    re.MULTILINE)


class FirstProgram:
    """A boot's time from QEMU's start to the kernel's FIRST_PROGRAM line, on the wall clock and on
    the boot's clock (`BootClock`, made when the boot starts), as the boot's polls first see it.
    `record` writes it into the log file after COM1's lines (a FIRST_PROGRAM_TIMING line), never
    into the log the caller gets, so any run's logs carry each boot's fixed cost."""

    def __init__(self, clock: BootClock):
        self.clock = clock
        self.started = time.monotonic()
        self.on_clock = clock.elapsed()
        self.seen: tuple[float, float] | None = None

    def look(self, log: str) -> None:
        if self.seen is None and FIRST_PROGRAM in log:
            self.seen = (time.monotonic() - self.started, self.clock.elapsed() - self.on_clock)

    def record(self, log_path: Path) -> None:
        if self.seen is None:
            return
        wall, own = self.seen
        # On a line of its own, after a last line the guest never finished (a prompt).
        start = "" if read_log(log_path).endswith("\n") else "\n"
        with open(log_path, "a", encoding="latin-1") as file:
            file.write(f"{start}--- f2kboot: first program after {wall:.3f} s ({own:.3f} s on the boot's clock) ---\n")


# --- Boots ------------------------------------------------------------------------------------

# Where a kernel boot reads its disk: "ide", the image attached to the IDE controller as a snapshot;
# "ram", the image loaded into guest memory as a Multiboot module, which the kernel's RAM disk reads
# in place (kernel/src/block/ramdisk.rs), with no disk attached; "usb", the boot with a USB key
# attached: the same image attached through a piix3-usb-uhci + usb-storage device (which the
# firmware also serves as an INT 13h drive, so a disk boot's Limine still reads the kernel off it)
# beside the module, and the kernel's own USB stack enumerates the key's mass-storage LUN and
# registers it in the block registry (kernel/src/hw/usb/msc), so the boot volume mounts the key's
# FAT32 partition through the LUN; "xhci", the same key attached through a qemu-xhci controller
# instead, which the kernel's xHCI driver serves. A test declares "ide" when it exercises the IDE
# path (the disk's interrupts, a read that blocks); one declaring nothing boots by the run's
# storage, F2K_STORAGE: "ram" by default, "ide" for a run that boots everything from the IDE disk,
# as every boot did before the RAM disk, "usb" or "xhci" for one that boots with the key attached.
STORAGES = ("ide", "ram", "usb", "xhci")
DEFAULT_STORAGE = "ram"
# The module's name, a word of its command line: the kernel takes the module so named for its disk
# (kernel/src/mem/multiboot.rs, DISK_MODULE).
DISK_MODULE = "f2k-disk"
# Guest memory for a boot from memory: the 64 MiB image beside the memory the boot itself uses
# (the frame database is sized from the memory map at boot, up to 4 GiB: kernel/src/mem/bootmem.rs).
RAM_MEMORY = "256M"
# The id of the USB drive a "usb" or "xhci" boot attaches its disk as, for the usb-storage device's
# `drive=`, and of the USB controller the key sits on (the kernel's UHCI or xHCI driver claims it,
# so the kernel itself enumerates the LUN).
USB_DRIVE = "f2k-usb-disk"
USB_CONTROLLER = "f2k-uhci"
XHCI_CONTROLLER = "f2k-xhci"


def run_storage() -> str:
    """The run's storage for a test that declares none: F2K_STORAGE, DEFAULT_STORAGE when unset."""
    storage = os.environ.get("F2K_STORAGE") or DEFAULT_STORAGE
    if storage not in STORAGES:
        raise ValueError(f"F2K_STORAGE is one of {STORAGES}, not {storage!r}")
    return storage


def storage_args(disk: Path, storage: str, memory: str, *, kept: bool = False) -> list[str]:
    """QEMU's options that give the machine `disk` by `storage` (see STORAGES), and its guest
    memory: the module and RAM_MEMORY for "ram", "usb" and "xhci", the drive (`drive`) and `memory`
    for "ide". "usb" attaches the image through a piix3-usb-uhci (`USB_CONTROLLER`) + usb-storage
    device (`USB_DRIVE`) beside the module, "xhci" the same through a qemu-xhci (`XHCI_CONTROLLER`):
    the firmware serves the key as an INT 13h drive, and the kernel's UHCI or xHCI driver claims
    the controller, enumerates the LUN and registers it in the block registry, so the boot volume
    is the key's partition read through the LUN."""
    if storage in ("ram", "usb", "xhci"):
        if kept:
            raise ValueError("a kept disk boots from the IDE disk: its writes must reach the image")
        if " " in str(disk) or "," in str(disk):
            raise ValueError(f"{disk}: QEMU's -initrd splits a module's path at spaces and commas")
        args = ["-initrd", f"{disk} {DISK_MODULE}"]
        if storage == "usb":
            args += ["-drive", f"if=none,id={USB_DRIVE},file={disk},format=raw,snapshot=on",
                     "-device", f"piix3-usb-uhci,id={USB_CONTROLLER}",
                     "-device", f"usb-storage,bus={USB_CONTROLLER}.0,drive={USB_DRIVE}"]
        elif storage == "xhci":
            args += ["-drive", f"if=none,id={USB_DRIVE},file={disk},format=raw,snapshot=on",
                     "-device", f"qemu-xhci,id={XHCI_CONTROLLER}",
                     "-device", f"usb-storage,bus={XHCI_CONTROLLER}.0,drive={USB_DRIVE}"]
        return [*args, "-m", RAM_MEMORY]
    if storage == "ide":
        return ["-drive", drive(disk, kept=kept), "-m", memory]
    raise ValueError(f"storage is one of {STORAGES}, not {storage!r}")


# --- Subsystems: what a boot starts ---------------------------------------------------------------
#
# The kernel starts its subsystem table's Boot rows at every boot (the base profile) and the others
# only as the kernel command line's `subsys=` names them (kernel/src/boot/subsys.rs); without a
# `subsys=` it starts them all (win32k's window station and fonts, the Demand rows, at the first
# win32k service rather than at the boot, either way). Every boot here names the subsystems it
# needs: a fixture's declaration (`needs` in fixture.toml), else what its programs import
# (`program_needs`: user32 or gdi32 → `gui`), plus what the boot itself is (an IDE-disk boot needs
# `ide`, a boot whose keys are pressed `keyboard`). A program that reaches a subsystem its boot left out fails loudly on COM1 (a
# refused win32k service, or a SUBSYSTEM_NOT_STARTED panic), and the harness fails its test naming
# the row (`undeclared_subsystem`). `--full-system` (FULL_SYSTEM) boots everything with every
# subsystem instead: the drift guard, whose results must equal the narrowed run's.

# The rows a boot can leave out (the table's System, Auto and Demand rows), by their `name`s, and
# the kernel's alias for win32k's two (`subsys::ALIASES`). harness/test_harness.py holds them to
# the kernel's table.
OPTIONAL_SUBSYSTEMS = ("winsta", "pci", "devtree", "ide", "keyboard", "fonts")
SUBSYSTEM_ALIASES = {"gui": ("winsta", "fonts")}
# What a boot needs that nothing narrows: every optional row.
EVERY_SUBSYSTEM = frozenset(OPTIONAL_SUBSYSTEMS)
# The DLLs whose import puts a program on win32k: it needs the `gui` alias.
GUI_DLLS = frozenset({"user32.dll", "gdi32.dll"})
# Whether this run boots every test with every subsystem (`--full-system`, or F2K_FULL_SYSTEM=1):
# no `subsys=` where the harness would have chosen one.
FULL_SYSTEM = os.environ.get("F2K_FULL_SYSTEM", "") not in ("", "0")
# A kernel option that already chooses the subsystems (a kernel case's own `subsys=`): the harness
# then adds none, and checks nothing.
SUBSYS_OPTION = re.compile(r"(?:^|\s)subsys=")


def subsystem_names(needs, where: str) -> frozenset[str]:
    """`needs` (subsystem names: OPTIONAL_SUBSYSTEMS' and the aliases) as a set, the aliases
    expanded; a name that is neither is an error naming `where`."""
    if isinstance(needs, str) or not all(isinstance(name, str) for name in needs):
        raise ValueError(f"{where}: needs is a list of subsystem names, [\"gui\"]")
    names: set[str] = set()
    for name in needs:
        if name in SUBSYSTEM_ALIASES:
            names.update(SUBSYSTEM_ALIASES[name])
        elif name in OPTIONAL_SUBSYSTEMS:
            names.add(name)
        else:
            known = ", ".join([*OPTIONAL_SUBSYSTEMS, *SUBSYSTEM_ALIASES])
            raise ValueError(f"{where}: needs names {name!r}, no subsystem a boot can leave out ({known})")
    return frozenset(names)


def subsys_value(needs: frozenset[str]) -> str:
    """The kernel option that starts `needs` (beside the base profile): `subsys=` and the names,
    win32k's two as the alias, in OPTIONAL_SUBSYSTEMS' order."""
    words = [name for name in OPTIONAL_SUBSYSTEMS if name in needs]
    for alias, rows in SUBSYSTEM_ALIASES.items():
        if set(rows) <= needs:
            words = [alias, *(word for word in words if word not in rows)]
    return "subsys=" + ",".join(words)


@functools.cache
def _image_imports(path: Path) -> tuple[str, ...]:
    """The modules `path`'s import tables name (load-time and delay-load), lower-cased."""
    sys.path.insert(0, str(REPO_ROOT / "scripts"))
    try:
        from pe import Image, imports
    finally:
        sys.path.pop(0)
    return tuple(module.lower() for module, _, _ in imports(Image(path.read_bytes())))


def imported_modules(image: Path) -> frozenset[str]:
    """Every DLL `image` loads, its imports' closure: each found beside it (a corpus fixture's
    companion DLLs), else among F2K's built DLLs (BUILT_PROGRAMS); one found in neither (a DLL F2K
    lacks, whose program does not load) adds nothing further."""
    seen: set[str] = set()
    pending = [image]
    while pending:
        for module in _image_imports(pending.pop()):
            if module in seen:
                continue
            seen.add(module)
            found = next((place / module for place in (image.parent, BUILT_PROGRAMS)
                          if (place / module).is_file()), None)
            if found is not None:
                pending.append(found)
    return frozenset(seen)


def program_needs(image: Path) -> frozenset[str]:
    """The subsystems a program needs by what it imports: `gui` (win32k's window station and fonts)
    when its imports' closure reaches user32 or gdi32, nothing beyond the base profile otherwise."""
    return frozenset(SUBSYSTEM_ALIASES["gui"]) if imported_modules(image) & GUI_DLLS else frozenset()


@functools.cache
def _corpus_programs() -> dict[str, Path]:
    """Every corpus program by its lower-cased file name (tests/<group>/<fixture>/*.exe; the names
    are distinct across the fixtures: harness/test_repository.py)."""
    return {path.name.lower(): path for path in sorted(TESTS.glob("*/*/*.exe"))}


def program_path(word: str) -> Path | None:
    """The file a command line's program word names (`CORPUS\\pipe.exe`, `WINNT\\system32\\fish.exe`,
    `hello.exe`): F2K's own build of a system32 program, a corpus program otherwise (F2K's build as
    the fallback); None for a name neither has."""
    name = word.replace("/", "\\").rsplit("\\", 1)[-1].lower()
    built = BUILT_PROGRAMS / name
    corpus = _corpus_programs().get(name)
    order = (built, corpus) if "system32" in word.lower() else (corpus, built)
    return next((path for path in order if path is not None and path.is_file()), None)


# A word of a command line that names a program.
PROGRAM_WORD = re.compile(r"\S+\.exe", re.IGNORECASE)


def command_needs(cmdline: str | None, *also: str) -> frozenset[str]:
    """The subsystems a boot of user command line `cmdline` needs, and `also`: what every program it
    names imports (`program_needs`; each word naming a .exe, so a program another runs, as FiSH runs
    its argument, counts too). A program the harness cannot find (one only the disk carries) may
    need anything: every subsystem. No command line runs exit0, which needs none."""
    needs = set(subsystem_names(also, "command_needs"))
    for word in PROGRAM_WORD.findall(cmdline or ""):
        path = program_path(word)
        if path is None:
            return EVERY_SUBSYSTEM
        needs |= program_needs(path)
    return frozenset(needs)


# The COM1 lines that say a program reached a subsystem its boot left out: win32k's refusal of a
# service (kernel/src/user/syscall.rs; the first per boot) and a kernel-internal reach's panic
# (`subsys::require`).
REFUSED = re.compile(r"F2K: win32k service \S+ refused: subsystem (\S+) not started")
NOT_STARTED = re.compile(r"SUBSYSTEM_NOT_STARTED: (.*) needs subsystem (\w+)")


def undeclared_subsystem(log: str) -> str | None:
    """None when `log` shows no reach into a subsystem its boot left out; otherwise what to declare,
    in one line: the missing rows (win32k's two as `gui`) and the line that showed it."""
    for line in lines_of(log):
        refused = REFUSED.search(line)
        if refused is not None:
            rows = refused.group(1).split(",")
        else:
            not_started = NOT_STARTED.search(line)
            if not_started is None:
                continue
            rows = [not_started.group(2)]
        name = "gui" if set(rows) & set(SUBSYSTEM_ALIASES["gui"]) else ",".join(rows)
        return (f"the boot used subsystem {name}, which its subsys= left out: declare it (fixture.toml"
                f" `needs = [\"{name}\"]`, a core or kernel test's `needs`); COM1: {line.strip()}")
    return None


def boot_subsystems(needs, *, cmdline: str | None, storage: str, kernel_options: str) -> str | None:
    """The `subsys=` option a boot passes (None: none, every subsystem starts): `needs` (None:
    `command_needs(cmdline)`), `ide` for a boot from the IDE disk, and `pci` + `devtree` for a
    "usb" or "xhci" boot, whose kernel enumerates the key's LUN itself. None under FULL_SYSTEM, and
    for kernel options that already choose."""
    if FULL_SYSTEM or SUBSYS_OPTION.search(kernel_options):
        return None
    chosen = command_needs(cmdline) if needs is None else subsystem_names(needs, "boot")
    if storage == "ide":
        chosen |= {"ide"}
    if storage in ("usb", "xhci"):
        # Only where the harness builds the subsys= option: a case supplying its own subsys=
        # without pci/devtree starts no USB enumeration, so no LUN is registered and the boot
        # volume falls back to the RAM-disk module's partition (block::registry::boot_volume).
        chosen |= {"pci", "devtree"}
    return subsys_value(chosen)


# The HAL personality a run boots every test under, F2K_HAL ("acpi" or "standard"), as the kernel's
# `hal=` option (kernel/src/hal.rs, `choose`): unset, the kernel's default. A test whose kernel
# options name a personality already (an 8259 diagnostic's `hal=standard`) keeps its own. Not a
# build input: the same build boots either way.
HAL = os.environ.get("F2K_HAL", "")
HALS = ("acpi", "standard")
HAL_OPTION = re.compile(r"(?:^|\s)hal=")


def with_hal(kernel_options: str) -> str:
    """`kernel_options` with the run's `hal=` (F2K_HAL) added, unless they name one already."""
    if not HAL or HAL_OPTION.search(kernel_options):
        return kernel_options
    if HAL not in HALS:
        raise ValueError(f"F2K_HAL is one of {HALS}, not {HAL!r}")
    return f"{kernel_options} hal={HAL}".strip()


# The kernel option that has the i8042 driver leave its auxiliary port unused: the boot has no mouse
# (SM_MOUSEPRESENT 0, every ShowCursor count starting at -1, so no pointer is drawn until a program
# shows it), as a machine with none plugged in (kernel/src/hw/i8042/mouse.rs, NO_MOUSE). QEMU's `pc`
# always has a PS/2 mouse, and with it the pointer would show at the screen's centre on every
# screen a test keeps: every boot passes the option but those of a test that drives the mouse
# (`boot`'s `mouse`). `make run` passes none, so a person has a mouse.
NO_MOUSE_OPTION = "nomouse"


def with_mouse(kernel_options: str, mouse: bool) -> str:
    """`kernel_options` with NO_MOUSE_OPTION added unless the boot has a `mouse`."""
    if mouse:
        return kernel_options
    return f"{kernel_options} {NO_MOUSE_OPTION}".strip()


# The firmwares a disk boot runs under: "bios", the machine's SeaBIOS, which runs Limine's MBR code;
# "uefi", OVMF (Homebrew QEMU's edk2 build) on an x86-64 machine, as a recent PC, which runs Limine's
# \EFI\BOOT\BOOTX64.EFI off the same disk. A kernel boot (`-kernel`) is always "bios": OVMF cannot
# load a Multiboot image itself. The UEFI machine stays QEMU's `pc`, whose IDE disk the kernel reads,
# with S3 on, as firmware leaves it: OVMF then keeps [8 MiB, 9 MiB) as ACPI NVS, and the loader's
# Multiboot 2 load runs below it while the kernel image goes where the memory map has room
# (kernel/loader/src/multiboot2.rs). OVMF and Limine need more than `boot`'s 64M.
FIRMWARES = ("bios", "uefi")
UEFI_QEMU = os.environ.get("F2K_UEFI_QEMU", "qemu-system-x86_64")
OVMF_DIR = Path(os.environ.get("F2K_OVMF_DIR", "/opt/homebrew/share/qemu"))
UEFI_MEMORY = "256M"


def uefi_args(variables: Path) -> list[str]:
    """QEMU's options for a UEFI boot: OVMF's code read-only, and `variables`, this boot's own copy
    of its variable store, which the firmware writes its boot entries to."""
    shutil.copyfile(OVMF_DIR / "edk2-i386-vars.fd", variables)
    return [
        "-machine", "pc",
        "-drive", f"if=pflash,format=raw,readonly=on,file={OVMF_DIR / 'edk2-x86_64-code.fd'}",
        "-drive", f"if=pflash,format=raw,file={variables}",
    ]


def boot(
    build: Build,
    *,
    image: str,
    log_path: Path,
    timeout: float,
    done: Callable[[str], bool],
    cmdline: str | None = None,
    memory: str = "64M",
    observe: Callable[[Path], None] | None = None,
    kernel_options: str = "",
    during: Callable[[Path, str], None] | None = None,
    kept: Path | None = None,
    clock: BootClock | None = None,
    storage: str | None = None,
    needs=None,
    check_needs: bool = True,
    firmware: str = "bios",
    resolution: str | None = None,
    mouse: bool = False,
) -> tuple[str, str]:
    """Boot `build` (`image` "kernel": the ELF through QEMU's Multiboot loader, the disk attached;
    "disk": the disk itself through Limine) and log COM1 to `log_path` until `done(log)` holds, QEMU
    exits, or `timeout` seconds pass on the boot's clock (`clock`, a new one by default: see
    `BootClock`). A kernel boot reads its disk by `storage` (see STORAGES), the test's declaration,
    or the run's (`run_storage`) when it declares none: with "ram" the image is a Multiboot module
    and the guest has RAM_MEMORY, whatever `memory` says ("usb" and "xhci" the same, with the image
    also attached through a USB controller); a disk boot and a kept disk's always read it from the
    IDE disk. `cmdline` is the user program's command line, passed after the kernel command
    line's "--" (`kernel_options`, the kernel's own, before it): by QEMU's -append on a kernel boot,
    by the Limine entry's `cmdline` on a disk boot (a copy of the disk with its configuration
    rewritten, removed after the boot). With `kept` (a `kept_disk` copy), that disk is attached
    instead, without a snapshot: what the boot writes stays on it (a disk boot's Limine entry is
    rewritten on it, in place). With `observe` or `during`, QEMU also carries a QMP socket: `during`
    is called with the socket's path and the log at each look while the boot runs, and once
    `done(log)` holds `observe` is called with the socket's path while QEMU still runs (the
    machine's state, read before it is stopped). The boot starts the subsystems `needs` names
    (subsystem names; None: what `cmdline`'s programs import, `command_needs`) and `ide` on the IDE
    disk, by a `subsys=` kernel option (`boot_subsystems`: none under FULL_SYSTEM, or when
    `kernel_options` choose their own); with `check_needs`, a log showing a reach into a subsystem it
    left out fails the test (`undeclared_subsystem`). A disk boot runs under `firmware` (see
    FIRMWARES), its Limine entry asking for `resolution` when given (`write_limine_entry`). Without
    `mouse` the kernel is told to leave the PS/2 mouse unused (NO_MOUSE_OPTION, `with_mouse`).
    Returns the log and why the boot stopped:
    "done", "timeout", "exited", or "reset" when QEMU's exit followed the kernel's restart line
    (`ended_by_reset`)."""
    log_path.parent.mkdir(parents=True, exist_ok=True)
    log_path.unlink(missing_ok=True)
    disk = kept or build.disk
    variant = None
    if firmware not in FIRMWARES or (firmware == "uefi" and image == "kernel"):
        raise ValueError(f"firmware is one of {FIRMWARES}, and a kernel boot's is bios")
    if image != "kernel" or kept is not None:
        storage = "ide"
    elif storage is None:
        storage = run_storage()
    subsys = boot_subsystems(needs, cmdline=cmdline, storage=storage, kernel_options=kernel_options)
    if subsys is not None:
        kernel_options = f"{kernel_options} {subsys}".strip()
    kernel_options = with_mouse(with_hal(kernel_options), mouse)
    variables = WORK / "variants" / f"{log_path.stem}.vars.fd" if firmware == "uefi" else None
    if variables is not None:
        variables.parent.mkdir(parents=True, exist_ok=True)
        memory = UEFI_MEMORY
    args = [QEMU] if variables is None else [UEFI_QEMU, *uefi_args(variables)]
    if image == "kernel":
        args += ["-kernel", str(build.kernel)]
        if cmdline or kernel_options:
            args += ["-append", f"{kernel_options} -- {cmdline or ''}".strip()]
    elif (cmdline or kernel_options or resolution) and kept is not None:
        write_limine_entry(kept, cmdline or "", kernel_options, resolution)
    elif cmdline or kernel_options or resolution:
        variant = disk = limine_disk(build, cmdline or "", WORK / "variants" / f"{log_path.stem}.img",
                                     kernel_options, resolution)
    args += [
        *storage_args(disk, storage, memory, kept=kept is not None),
        "-display", "none", "-monitor", "none", "-net", "none",
        # -no-reboot turns a triple fault into a QEMU exit, so crashes fail fast.
        "-no-reboot", "-serial", f"file:{log_path}",
    ]
    # A unix socket's path is short (104 bytes on macOS): the socket lives in its own temporary
    # directory rather than beside the log.
    qmp = observe is not None or during is not None
    qmp_directory = Path(tempfile.mkdtemp(prefix="f2k-qmp-")) if qmp else None
    if qmp_directory is not None:
        args += ["-qmp", f"unix:{qmp_directory / 'qmp.sock'},server,nowait"]
    args += exit_with_parent()
    clock = clock or BootClock()
    first = FirstProgram(clock)
    qemu = subprocess.Popen(args, stdout=subprocess.DEVNULL, stderr=subprocess.PIPE)
    clock.attach(qemu.pid)
    reason = "timeout"
    try:
        while clock.elapsed() < timeout:
            log = read_log(log_path)
            first.look(log)
            if during is not None:
                during(qmp_directory / "qmp.sock", log)
            if done(complete_lines(log)):
                reason = "done"
                if observe is not None:
                    observe(qmp_directory / "qmp.sock")
                break
            if qemu.poll() is not None:
                reason = "exited"
                break
            time.sleep(FIRST_PROGRAM_POLL if first.seen is None and during is None else 0.1)
    finally:
        qemu.kill()
        _, stderr = qemu.communicate()
        if variant is not None:
            variant.unlink(missing_ok=True)
        if variables is not None:
            variables.unlink(missing_ok=True)
        if qmp_directory is not None:
            shutil.rmtree(qmp_directory, ignore_errors=True)
    log = read_log(log_path)
    if reason != "exited":
        # Killed mid-line: the guest never finished its last line, so nothing reads that part.
        log = complete_lines(log)
    if reason != "done" and done(log):
        reason = "done"  # QEMU wrote the answer just before it stopped
    elif reason == "exited" and ended_by_reset(log):
        reason = "reset"
    first.record(log_path)
    if stderr:
        # QEMU's own complaints (an image it could not open, an option it refused) go into the log
        # file too, after COM1's lines, so a failure read from the file shows them.
        section = f"\n{QEMU_STDERR}\n{stderr.decode(errors='replace')}"
        log += section
        with open(log_path, "a", encoding="latin-1", errors="replace") as file:
            file.write(section)
    if subsys is not None and check_needs:
        undeclared = undeclared_subsystem(log)
        if undeclared is not None:
            import pytest

            pytest.fail(f"{undeclared}\nlog: {log_path}", pytrace=False)
    return log, reason


def drive(disk: Path, *, kept: bool = False) -> str:
    """QEMU's -drive value for `disk`: a snapshot, which every write lands in and QEMU's exit
    discards (boots of one disk run side by side), or, for a kept disk, the image itself."""
    return f"file={disk},format=raw,if=ide" + ("" if kept else ",snapshot=on")


# The kernel's last line before it restarts the machine (kernel/src/nt/shutdown.rs, RESTARTING).
RESTARTING = "F2K: shutdown: restarting"


def ended_by_reset(log: str) -> bool:
    """Whether a boot whose QEMU exited ended on the kernel's restart: QEMU's -no-reboot turns the
    reset into its exit, and the restart line is the last COM1 carries. A crash's triple fault
    exits QEMU the same way, after other lines."""
    com1, _, _ = log.partition(QEMU_STDERR)
    lines = [line for line in lines_of(com1) if line.strip()]
    return bool(lines) and lines[-1] == RESTARTING


@contextlib.contextmanager
def kept_disk(build: Build, path: Path) -> Iterator[Path]:
    """A private copy of `build`'s disk at `path`, for boots that keep what they write (`boot`'s
    `kept`): the caller boots it, reads it (`read_volume`), boots it again; it is removed when the
    block ends."""
    path.parent.mkdir(parents=True, exist_ok=True)
    shutil.copyfile(build.disk, path)
    try:
        yield path
    finally:
        path.unlink(missing_ok=True)


@functools.cache
def exit_with_parent() -> list[str]:
    """QEMU's options to end with the process that started it, when this QEMU has them:
    a test process that dies mid-boot (killed, a crashed xdist worker, an interrupted run) takes
    its QEMU with it instead of leaving it running."""
    try:
        listing = subprocess.run([QEMU, "-run-with", "help"], capture_output=True, text=True, timeout=30)
    except (OSError, subprocess.TimeoutExpired):
        return []
    return ["-run-with", "exit-with-parent=on"] if "exit-with-parent" in listing.stdout + listing.stderr else []


# --- The text screen ---------------------------------------------------------------------------
#
# Mode 3's text page: COLUMNS x ROWS cells from physical 0xB8000, each a character byte then an
# attribute byte (the kernel's hw::vga). QEMU's monitor reads guest-physical memory with `xp`; the
# hardware cursor lives in the CRT controller's registers, which this read cannot reach.

TEXT_SCREEN = 0xB8000
COLUMNS = 80
ROWS = 25


@dataclass(frozen=True)
class TextScreen:
    """Cells read from the text page, from its first: each a (character, attribute) pair."""

    cells: list[tuple[int, int]]

    def row(self, row: int) -> list[tuple[int, int]]:
        return self.cells[row * COLUMNS:(row + 1) * COLUMNS]

    def text(self, row: int) -> str:
        """A row's characters, as code page 437's bytes read as Latin-1."""
        return bytes(character for character, _ in self.row(row)).decode("latin-1")


def parse_xp(output: str) -> bytes:
    """The bytes an `xp /<n>bx` dump shows: each line's leading address token (ending with ":")
    dropped, every value after it hex-decoded."""
    data = bytearray()
    for line in output.splitlines():
        tokens = line.split()
        if not tokens:
            continue
        if not tokens[0].endswith(":"):
            raise ValueError(f"an xp line without its address: {line!r}")
        data.extend(int(token, 16) for token in tokens[1:])
    return bytes(data)


def text_screen_of(data: bytes) -> TextScreen:
    """The cells a dump of the text page holds: even offsets characters, odd ones attributes."""
    if len(data) % 2:
        raise ValueError("a text page dump is whole cells")
    return TextScreen([(data[i], data[i + 1]) for i in range(0, len(data), 2)])


class QmpError(Exception):
    """QEMU's QMP answered with an error, or not at all."""


def qmp_command(path: Path, commands: list[dict], timeout: float = 10.0) -> list:
    """Connect to QEMU's QMP socket at `path`, leave capabilities negotiation, run `commands` in
    order, and return each one's "return" value (events in between are skipped)."""
    deadline = time.monotonic() + timeout
    while True:
        try:
            connection = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
            connection.settimeout(timeout)
            connection.connect(str(path))
            break
        except (FileNotFoundError, ConnectionRefusedError):
            connection.close()
            if time.monotonic() > deadline:
                raise QmpError(f"no QMP socket at {path}") from None
            time.sleep(0.05)
    with connection, connection.makefile("rwb") as stream:

        def receive() -> dict:
            while True:
                line = stream.readline()
                if not line:
                    raise QmpError("QMP closed the connection")
                message = json.loads(line)
                if "event" not in message:
                    return message

        def execute(command: dict):
            stream.write(json.dumps(command).encode() + b"\n")
            stream.flush()
            answer = receive()
            if "error" in answer:
                raise QmpError(f"{command['execute']}: {answer['error']}")
            return answer["return"]

        if "QMP" not in receive():
            raise QmpError("no QMP greeting")
        execute({"execute": "qmp_capabilities"})
        return [execute(command) for command in commands]


def read_text_screen(path: Path, cells: int = COLUMNS * ROWS) -> TextScreen:
    """The text page's first `cells` cells, read through the QMP socket at `path`."""
    command = f"xp /{2 * cells}bx {TEXT_SCREEN:#x}"
    (output,) = qmp_command(path, [{"execute": "human-monitor-command",
                                    "arguments": {"command-line": command}}])
    data = parse_xp(output)
    if len(data) != 2 * cells:
        raise QmpError(f"{command}: {len(data)} bytes, expected {2 * cells}")
    return text_screen_of(data)


# QEMU draws mode 3 as 720 x 400 pixels: each cell 9 pixels wide and 16 high (the ninth column the
# character generator's gap). The hardware cursor blinks: a dump draws it or not by when it lands.
CELL_WIDTH = 9
CELL_HEIGHT = 16


def screendump(path: Path, png: Path) -> None:
    """The screen as QEMU displays it, written as a PNG to `png`, through the QMP socket at
    `path`."""
    qmp_command(path, [{"execute": "screendump",
                        "arguments": {"filename": str(png), "format": "png"}}])


# The scratch directory for the screens the tests dump: <test>/<name>.png, each run's own, and the
# screen checks' diff images beside them (<name>.diff.png). The committed baselines are elsewhere
# (BASELINES).
SCREENS = WORK / "screens"
# The kernel option every batch boots with: the programs' standard handles stand for a file, their
# writes reaching the serial line alone, never the screen, as capture.bat's `>> output.txt 2>&1`
# keeps them off the real machine's screen (kernel/src/csr.rs REDIRECTED).
REDIRECTED_OPTION = "redirected"


# --- The keyboard --------------------------------------------------------------------------------
#
# A fixture's interactive blocks wait for keys a person presses on the real machine (its `keys`
# field, per section: tests/README.md). The harness presses them through QMP's input-send-event,
# each key's press and release explicit and sent in order: the monitor's sendkey queues its
# releases behind a hold time of their own, which a chord held from another command would overtake.


@dataclass(frozen=True)
class KeyStep:
    """One step of a block's keys: what it waits for — the line of the block's output after the
    one the step before waited for (`after`), the text the screen's last line reads (`screen`) —
    then the chords it presses and releases one after another (`press`), and the chord it presses
    and holds (`hold`), released at the next step once that step's waits are met. A chord is QEMU's
    key names (qcodes) joined by "-" ("ctrl-c", "ctrl-pause"), pressed in order and released in
    reverse."""

    after: str | None = None
    screen: str | None = None
    press: tuple[str, ...] = ()
    hold: str | None = None


KEY_STEP_FIELDS = {"after", "screen", "press", "hold"}


def key_steps(section: str, steps: list[dict]) -> list[KeyStep]:
    """A section's `keys` steps, checked: each a table of KEY_STEP_FIELDS, not empty."""
    parsed = []
    for number, step in enumerate(steps, start=1):
        unknown = sorted(set(step) - KEY_STEP_FIELDS)
        if unknown:
            raise ValueError(f"keys {section!r} step {number}: unknown fields {unknown}")
        if not step:
            raise ValueError(f"keys {section!r} step {number}: an empty step")
        parsed.append(KeyStep(step.get("after"), step.get("screen"), tuple(step.get("press", ())),
                              step.get("hold")))
    return parsed


def key_events(chord: str, down: bool) -> dict:
    """The input-send-event command pressing (`down`) or releasing a chord's keys: pressed in
    order, released in reverse."""
    keys = chord.split("-")
    if not down:
        keys.reverse()
    return {"execute": "input-send-event",
            "arguments": {"events": [{"type": "key",
                                      "data": {"down": down, "key": {"type": "qcode", "data": key}}}
                                     for key in keys]}}


def press(socket: Path, chords) -> None:
    """Press then release each of `chords` in turn, one QMP command each."""
    for chord in chords:
        qmp_command(socket, [key_events(chord, True), key_events(chord, False)])


class ShotAndClose:
    """A boot's `during` step for a program that shows its windows, prints `ready` and waits: once
    `ready` is a line on COM1, the screen saved to `screen`, then Alt+F4 typed (the program's window
    closed, which ends it). `done` says whether the screen was saved."""

    def __init__(self, ready: str, screen: Path) -> None:
        self.ready = ready
        self.screen = screen
        self.done = False

    def __call__(self, socket: Path, log: str) -> None:
        if self.done or self.ready not in lines_of(log):
            return
        screendump(socket, self.screen)
        press(socket, ["alt-f4"])
        self.done = True


def sendkey(keys: str) -> dict:
    """The human monitor's `sendkey` command for `keys` (its own syntax: "a", "ctrl-c", "a 1000"
    for a hold of 1000 ms), which presses the keys, then releases them after its hold time."""
    return {"execute": "human-monitor-command", "arguments": {"command-line": f"sendkey {keys}"}}


def last_screen_line(screen: TextScreen) -> str:
    """The text screen's last line holding anything but blanks, its trailing blanks dropped: what
    was written last (the console writes at its cursor, and blanks what it moves onto)."""
    rows = [screen.text(row).rstrip(" \0") for row in range(ROWS)]
    return next((row for row in reversed(rows) if row), "")


class KeyPresser:
    """A keyed boot's `during` step: for each block whose section has keys, in the boot's order,
    its steps one after another, each taken once its waits are met — its `after` line in the
    block's own part of the log, after the line the step before waited for; the screen's last line
    reading its `screen` — then the chord the step before held released, its chords pressed and
    released, its own chord held. A block's last held chord is released before the next block's
    steps."""

    def __init__(self, blocks: list[Block], keys: dict[str, list[KeyStep]],
                 under: list[str | None] | None = None):
        if under is None:
            under = [None] * len(blocks)
        self.plans = [(block_command(block.command, each), keys[block.section])
                      for block, each in zip(blocks, under) if block.section in keys]
        self.plan = 0
        self.step = 0
        self.line = 0  # the first log line the next `after` wait may match
        self.held: str | None = None

    def __call__(self, socket: Path, log: str) -> None:
        lines = lines_of(log)
        while self.plan < len(self.plans):
            command, steps = self.plans[self.plan]
            start = next((i + 1 for i, line in enumerate(lines)
                          if (match := START.match(line)) and match.group(3) == command), None)
            if start is None:
                return
            if self.step == len(steps):
                self.release(socket)
                self.plan, self.step, self.line = self.plan + 1, 0, 0
                continue
            step = steps[self.step]
            at = max(self.line, start)
            if step.after is not None:
                found = next((i for i in range(at, len(lines)) if lines[i] == step.after), None)
                if found is None:
                    return
                at = found + 1
            if step.screen is not None and last_screen_line(read_text_screen(socket)) != step.screen:
                return
            self.release(socket)
            press(socket, step.press)
            if step.hold is not None:
                qmp_command(socket, [key_events(step.hold, True)])
                self.held = step.hold
            self.step, self.line = self.step + 1, at

    def release(self, socket: Path) -> None:
        """Release the chord a step holds, if one does."""
        if self.held is not None:
            qmp_command(socket, [key_events(self.held, False)])
            self.held = None


@dataclass(frozen=True)
class Image:
    """A decoded image: its rows of RGB pixels, three bytes each."""

    width: int
    height: int
    rows: list[bytes]

    def pixel(self, x: int, y: int) -> bytes:
        return self.rows[y][3 * x:3 * x + 3]


def read_png(path: Path) -> Image:
    """A PNG as QEMU's screendump writes it (8-bit RGB, not interlaced), decoded: its chunks
    read, its image data inflated and each row's filter undone."""
    data = path.read_bytes()
    if data[:8] != b"\x89PNG\r\n\x1a\n":
        raise ValueError(f"{path}: not a PNG")
    at, compressed, header = 8, bytearray(), None
    while at < len(data):
        length, kind = struct.unpack(">I4s", data[at:at + 8])
        body = data[at + 8:at + 8 + length]
        at += 12 + length
        if kind == b"IHDR":
            header = struct.unpack(">IIBBBBB", body)
        elif kind == b"IDAT":
            compressed += body
    if header is None:
        raise ValueError(f"{path}: no header")
    width, height, depth, colour, _, _, interlace = header
    if (depth, colour, interlace) != (8, 2, 0):
        raise ValueError(f"{path}: not 8-bit RGB without interlacing: {header}")
    raw = zlib.decompress(bytes(compressed))
    stride = 3 * width
    rows, previous = [], bytearray(stride)
    for y in range(height):
        start = y * (stride + 1)
        kind, row = raw[start], bytearray(raw[start + 1:start + 1 + stride])
        if kind == 2:  # Up, the canonical encoder's filter: undone a row at a time
            row = bytearray((value + up) & 0xFF for value, up in zip(row, previous))
            kind = 0
        for x in (range(stride) if kind else ()):
            left = row[x - 3] if x >= 3 else 0
            up = previous[x]
            corner = previous[x - 3] if x >= 3 else 0
            if kind == 1:
                row[x] = (row[x] + left) & 0xFF
            elif kind == 2:
                row[x] = (row[x] + up) & 0xFF
            elif kind == 3:
                row[x] = (row[x] + (left + up) // 2) & 0xFF
            elif kind == 4:
                guess = left + up - corner
                near = min((abs(guess - left), 0, left), (abs(guess - up), 1, up),
                           (abs(guess - corner), 2, corner))
                row[x] = (row[x] + near[2]) & 0xFF
            elif kind != 0:
                raise ValueError(f"{path}: row {y}: filter {kind}")
        rows.append(bytes(row))
        previous = row
    return Image(width, height, rows)


def differing_cells(a: Image, b: Image) -> set[tuple[int, int]]:
    """The text cells (row, column) holding a pixel that differs between two dumps of the text
    screen."""
    if (a.width, a.height) != (b.width, b.height):
        raise ValueError(f"dumps of different sizes: {a.width}x{a.height}, {b.width}x{b.height}")
    cells = set()
    for y, (first, second) in enumerate(zip(a.rows, b.rows)):
        if first == second:
            continue
        for x in range(a.width):
            if first[3 * x:3 * x + 3] != second[3 * x:3 * x + 3]:
                cells.add((y // CELL_HEIGHT, x // CELL_WIDTH))
    return cells


def lit_pixels(image: Image, cell: tuple[int, int]) -> int:
    """How many of a cell's pixels are not black."""
    row, column = cell
    return sum(image.pixel(x, y) != b"\0\0\0"
               for y in range(row * CELL_HEIGHT, (row + 1) * CELL_HEIGHT)
               for x in range(column * CELL_WIDTH, (column + 1) * CELL_WIDTH))


# --- The screen baselines -----------------------------------------------------------------------
#
# A screen test keeps its dumps (`screendump`) as baselines committed beside it and the program it
# runs, tests/screens/<program>/<name>.png, for the owner to look at; F2K under QEMU
# only, never compared with Windows 2000. The check compares decoded pixels, never file bytes (the
# same pixels encode to different bytes under another zlib, level or filter choice): a dump whose
# size and pixels equal its baseline's leaves the file untouched. A changed or missing baseline is
# written over with the dump, through the canonical encoder, and the test fails naming it, a diff
# image beside the dump in the scratch screens (SCREENS); committing the file accepts it, and the
# rerun passes. tests/core/screens/hello.png is test_textscreen's own reference, which it keeps as
# QEMU writes it (`--update-screens`).

# The screen tests' directories: each holds a program, its tests and their baselines.
BASELINES = TESTS / "screens"
# The canonical encoding: 8-bit RGB, not interlaced, every row under the Up filter, the image data
# in one IDAT compressed at zlib's level 9, and no chunk but IHDR, IDAT and IEND (no time, text,
# gamma or colour profile). The same pixels always give the same bytes, under the same zlib.
PNG_SIGNATURE = b"\x89PNG\r\n\x1a\n"
CANONICAL_FILTER = 2
CANONICAL_LEVEL = 9
# The diff image: a differing pixel in red, a masked one in blue, every other the dump's own at a
# third of its brightness, greyed.
DIFF_PIXEL = b"\xff\x00\x00"
MASKED_PIXEL = b"\x00\x00\xa0"

# A rectangle a screen check ignores: (left, top, right, bottom), right and bottom exclusive.
Rect = tuple[int, int, int, int]


def png_chunk(kind: bytes, body: bytes) -> bytes:
    return struct.pack(">I", len(body)) + kind + body + struct.pack(">I", zlib.crc32(kind + body))


def encode_png(image: Image) -> bytes:
    """`image` in the canonical encoding (CANONICAL_FILTER, CANONICAL_LEVEL, IHDR, IDAT, IEND)."""
    stride = 3 * image.width
    if len(image.rows) != image.height or any(len(row) != stride for row in image.rows):
        raise ValueError(f"an image of {image.width}x{image.height} with rows of other lengths")
    raw, previous = bytearray(), bytes(stride)
    for row in image.rows:
        raw.append(CANONICAL_FILTER)
        raw += bytes((value - up) & 0xFF for value, up in zip(row, previous))
        previous = row
    header = struct.pack(">IIBBBBB", image.width, image.height, 8, 2, 0, 0, 0)
    return (PNG_SIGNATURE + png_chunk(b"IHDR", header)
            + png_chunk(b"IDAT", zlib.compress(bytes(raw), CANONICAL_LEVEL)) + png_chunk(b"IEND", b""))


def write_png(path: Path, image: Image) -> None:
    """`image` written to `path` in the canonical encoding."""
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_bytes(encode_png(image))


def is_canonical(path: Path) -> bool:
    """Whether the PNG at `path` is its own pixels' canonical encoding, byte for byte."""
    return encode_png(read_png(path)) == path.read_bytes()


def masked(x: int, y: int, masks: tuple[Rect, ...]) -> bool:
    return any(left <= x < right and top <= y < bottom for left, top, right, bottom in masks)


@dataclass(frozen=True)
class PixelDiff:
    """Where two images of one size differ, masks left out: how many pixels, and the box around
    them, (left, top, right, bottom), right and bottom exclusive (None: no pixel differs)."""

    pixels: int
    box: Rect | None


def compare_images(baseline: Image, screen: Image, masks: tuple[Rect, ...] = ()) -> PixelDiff:
    """The pixels that differ between two images of one size, those inside `masks` left out."""
    if (baseline.width, baseline.height) != (screen.width, screen.height):
        raise ValueError(f"images of different sizes: {baseline.width}x{baseline.height},"
                         f" {screen.width}x{screen.height}")
    count, left, top, right, bottom = 0, baseline.width, baseline.height, 0, 0
    for y, (first, second) in enumerate(zip(baseline.rows, screen.rows)):
        if first == second:
            continue
        for x in range(baseline.width):
            if first[3 * x:3 * x + 3] != second[3 * x:3 * x + 3] and not masked(x, y, masks):
                count += 1
                left, top, right, bottom = min(left, x), min(top, y), max(right, x + 1), max(bottom, y + 1)
    return PixelDiff(count, (left, top, right, bottom) if count else None)


def diff_image(baseline: Image, screen: Image, masks: tuple[Rect, ...] = ()) -> Image:
    """`screen` dimmed and greyed, its pixels that differ from `baseline`'s in red (DIFF_PIXEL), its
    masks in blue (MASKED_PIXEL)."""
    rows = []
    for y, (first, second) in enumerate(zip(baseline.rows, screen.rows)):
        row = bytearray()
        for x in range(screen.width):
            pixel = second[3 * x:3 * x + 3]
            if masked(x, y, masks):
                row += MASKED_PIXEL
            elif pixel != first[3 * x:3 * x + 3]:
                row += DIFF_PIXEL
            else:
                grey = (pixel[0] + pixel[1] + pixel[2]) // 9
                row += bytes((grey, grey, grey))
        rows.append(bytes(row))
    return Image(screen.width, screen.height, rows)


def check_screen(screen: Path, baseline: Path, masks: tuple[Rect, ...] = ()) -> str | None:
    """The dump at `screen` against its committed `baseline`: None when their sizes and pixels
    (outside `masks`) are equal, the baseline then untouched; otherwise the dump written over the
    baseline in the canonical encoding, a diff image (`diff_image`) beside the dump as
    <name>.diff.png when the sizes agree, and why, in one line."""
    name = baseline.relative_to(REPO_ROOT) if baseline.is_relative_to(REPO_ROOT) else baseline
    image = read_png(screen)
    diff_path = screen.with_name(screen.stem + ".diff.png")
    diff_path.unlink(missing_ok=True)
    if not baseline.exists():
        write_png(baseline, image)
        return f"{name}: no baseline: new baseline written, commit it to accept"
    old = read_png(baseline)
    if (old.width, old.height) != (image.width, image.height):
        write_png(baseline, image)
        return (f"{name}: the screen is {image.width}x{image.height}, the baseline"
                f" {old.width}x{old.height}: rewritten, commit it to accept")
    diff = compare_images(old, image, masks)
    if not diff.pixels:
        return None
    write_png(baseline, image)
    write_png(diff_path, diff_image(old, image, masks))
    return (f"{name}: {diff.pixels} pixels differ, within {diff.box}: rewritten, commit it to accept"
            f" (diff: {diff_path})")


def check_screens(test: str, baselines: Path, names: list[str],
                  masks: dict[str, tuple[Rect, ...]] | None = None) -> None:
    """A test's screen check, its last: each of its dumps, SCREENS/<test>/<name>, against its
    baseline, <baselines>/<name>, the test's own directory (`check_screen`); the test failed
    naming every one that differs or is missing."""
    problems = [problem for name in names
                if (problem := check_screen(SCREENS / test / name, baselines / name,
                                            (masks or {}).get(name, ()))) is not None]
    if problems:
        import pytest  # the module is also the scripts' and the host checks', which need no pytest

        pytest.fail("the screens differ from their baselines:\n" + "\n".join(problems), pytrace=False)


# --- The graphics screen's smoke tests ------------------------------------------------------------
#
# A core test that boots a program drawing on the framebuffer (most under FiSH, the shell that
# starts the program and takes its exit code) dumps the screen once the boot's teardown audit is on
# COM1 (`boot_painting`), holds COM1 to the same lines as its siblings (`check_painted`), then
# reads the dump at the mode's size (`read_screen`).

# The framebuffer's mode, and the kernel's line setting it.
SCREEN_SIZE = (640, 480)
MODE_LINE = "F2K: vbe: 640x480x32"
# Colours as the framebuffer's RGB bytes: Redmond blue, Windows 2000's desktop (0x3A6EA5), and
# COLOR_3DFACE, a dialog's or a button's face.
DESKTOP = b"\x3a\x6e\xa5"
FACE = b"\xd4\xd0\xc8"
# FiSH, as a command line names it, and the boot's program's end when FiSH returns its child's 0.
FISH = "WINNT\\system32\\fish.exe"
FISH_ENDED = "F2K: user process exited normally (exit code=0)"
# The lines the smoke tests forbid, and the one they need, on COM1.
KERNEL_PANIC = "KERNEL PANIC"
CLEAN_TEARDOWN = "teardown audit: frame database ok"
OBJECT_AUDIT_FAILED = "object audit FAILED"


def boot_painting(build: Build, cmdline: str, screen: Path, *, log_path: Path, timeout: float,
                  **options) -> tuple[str, str]:
    """`boot` of `cmdline` on `build`'s kernel until the teardown audit, the screen dumped to
    `screen` then (its directory made, an older dump removed first); `options` are `boot`'s."""
    screen.parent.mkdir(parents=True, exist_ok=True)
    screen.unlink(missing_ok=True)
    return boot(build, image="kernel", cmdline=cmdline, log_path=log_path, timeout=timeout,
                done=teardown_audited, observe=lambda socket: screendump(socket, screen), **options)


def check_painted(log: str, context: str, lines: list[tuple[str, str]], *,
                  objects: bool = True) -> None:
    """A smoke test's COM1, `context` ending each failure's message: no kernel panic, the mode
    line, each of `lines` (a text the log holds, and what its absence says), a clean teardown
    audit, and with `objects`, no object outliving its process."""
    assert KERNEL_PANIC not in log, context
    assert MODE_LINE in log, f"no mode line\n{context}"
    for text, absent in lines:
        assert text in log, f"{absent}\n{context}"
    assert CLEAN_TEARDOWN in log, f"teardown not clean\n{context}"
    if objects:
        assert OBJECT_AUDIT_FAILED not in log, f"an object outlived its process\n{context}"


def read_screen(path: Path) -> Image:
    """A smoke test's dump, read, at the mode's size."""
    image = read_png(path)
    assert (image.width, image.height) == SCREEN_SIZE, f"the screen is {image.width}x{image.height}"
    return image


def pixels_not(image: Image, colour: bytes) -> list[tuple[int, int]]:
    """The pixels (x, y) of `image` that are not `colour`, row by row."""
    return [(x, y) for y in range(image.height) for x in range(image.width) if image.pixel(x, y) != colour]


# The disk's FAT32 partition: its offset in the image (the Makefile's disk target puts it at
# 1 MiB), and as mtools addresses it.
PARTITION_OFFSET = 1 << 20
PARTITION = f"@@{PARTITION_OFFSET >> 20}M"
LIMINE_CONF = REPO_ROOT / "boot" / "limine.conf"


def limine_disk(build: Build, cmdline: str, path: Path, kernel_options: str = "",
                resolution: str | None = None) -> Path:
    """A copy of `build`'s disk at `path` whose Limine entry hands the kernel `cmdline` as the user
    program's command line (after the kernel command line's "--", `kernel_options` before it), and
    with `resolution`, asks the firmware for that mode (`write_limine_entry`)."""
    path.parent.mkdir(parents=True, exist_ok=True)
    shutil.copyfile(build.disk, path)
    try:
        write_limine_entry(path, cmdline, kernel_options, resolution)
    except (RuntimeError, ValueError):
        path.unlink(missing_ok=True)
        raise
    return path


def write_limine_entry(disk: Path, cmdline: str, kernel_options: str = "",
                       resolution: str | None = None) -> None:
    """Rewrite the Limine entry on `disk`, in place, to hand the kernel `cmdline` as the user
    program's command line (after the kernel command line's "--", `kernel_options` before it). With
    `resolution` (WIDTHxHEIGHTxBPP), the entry also asks for that mode, which Limine sets through
    the firmware before it hands over (under UEFI the GOP's mode, which the kernel then keeps)."""
    if "\n" in cmdline + kernel_options + (resolution or ""):
        raise ValueError("a Limine command line is one line")
    entry = LIMINE_CONF.read_text()
    marker = "    path: boot():/f2k-kernel\n"
    if marker not in entry:
        raise ValueError(f"{LIMINE_CONF} has no kernel path line to add the command line after")
    conf = disk.with_suffix(".conf")
    line = f"{kernel_options} -- {cmdline}".strip()
    mode = f"    resolution: {resolution}\n" if resolution else ""
    conf.write_text(entry.replace(marker, f"{marker}    cmdline: {line}\n{mode}"))
    try:
        subprocess.run(
            ["mcopy", "-o", "-i", f"{disk}{PARTITION}", str(conf), "::/boot/limine/limine.conf"],
            check=True, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True,
        )
    except subprocess.CalledProcessError as error:
        raise RuntimeError(f"rewriting the Limine configuration failed:\n{error.stdout}") from None
    finally:
        conf.unlink(missing_ok=True)


# --- A disk image's volume, read on the host -----------------------------------------------------
#
# The FAT32 volume of a disk a boot kept (`kept_disk`), read as the FAT32 specification lays it out:
# the boot sector's geometry, FAT[1]'s clean-shutdown bit, the FSInfo sector's two hints, and the
# FAT's free entries, counted.

# FAT[1]'s clean-shutdown bit: set on a volume its last writer marked clean.
CLEAN_SHUTDOWN = 0x0800_0000
# The FSInfo sector's signatures: lead (offset 0), structure (484), trail (508).
FSINFO_SIGNATURES = ((0, 0x4161_5252), (484, 0x6141_7272), (508, 0xAA55_0000))


@dataclass(frozen=True)
class VolumeState:
    """What a disk image's volume says of its last writer: FAT[1]'s clean bit, FSInfo's free count
    and next-free hint (0xFFFFFFFF: unknown), and what the FAT holds, counted: its free clusters,
    and whether the hint names one of them."""

    clean: bool
    fsinfo_free: int
    fsinfo_next_free: int
    free: int
    clusters: int
    hint_is_free: bool


def read_volume(image: Path, offset: int = PARTITION_OFFSET) -> VolumeState:
    """The state of the FAT32 volume at `offset` in the disk image `image`."""
    with open(image, "rb") as file:
        def sectors(first: int, count: int = 1) -> bytes:
            file.seek(offset + first * 512)
            data = file.read(count * 512)
            if len(data) != count * 512:
                raise ValueError(f"{image}: the volume's sector {first} lies past the image's end")
            return data

        boot = sectors(0)
        bytes_per_sector, per_cluster, reserved, fats = struct.unpack_from("<HBHB", boot, 11)
        if bytes_per_sector != 512 or boot[510:512] != b"\x55\xaa":
            raise ValueError(f"{image}: no FAT32 boot sector at offset {offset:#x}")
        total, per_fat = struct.unpack_from("<II", boot, 32)
        (fsinfo_sector,) = struct.unpack_from("<H", boot, 48)
        clusters = (total - reserved - fats * per_fat) // per_cluster
        fsinfo = sectors(fsinfo_sector)
        if any(struct.unpack_from("<I", fsinfo, at)[0] != value for at, value in FSINFO_SIGNATURES):
            raise ValueError(f"{image}: sector {fsinfo_sector} is not an FSInfo sector")
        fsinfo_free, fsinfo_next_free = struct.unpack_from("<II", fsinfo, 488)
        fat = sectors(reserved, (clusters + 2 + 127) // 128)
    entries = struct.unpack_from(f"<{clusters + 2}I", fat)
    free = {cluster for cluster in range(2, clusters + 2) if entries[cluster] & 0x0FFF_FFFF == 0}
    return VolumeState(
        clean=bool(entries[1] & CLEAN_SHUTDOWN),
        fsinfo_free=fsinfo_free,
        fsinfo_next_free=fsinfo_next_free,
        free=len(free),
        clusters=clusters,
        hint_is_free=fsinfo_next_free in free,
    )


# F2K's own programs as the userland workspace builds them (the Makefile's `userland` copies each
# <name>.dll the target links to its <name>.exe), and where the disk carries the system's programs.
BUILT_PROGRAMS = REPO_ROOT / "target" / "userland" / "i686-f2k-pe" / "release"
SYSTEM_DIRECTORY = "::/WINNT/system32/"
# The fonts the system loads at its start (fonts/README.md: Wine's five faces), and where on the
# volume: win32k's boot list (kernel/src/win32k/fonts, BOOT_FONTS) names them under \WINNT\Fonts by
# these same file names. The disk the tests boot carries none of them.
FONTS = REPO_ROOT / "fonts"
FONTS_DIRECTORY = "::/WINNT/Fonts"


def system_font_files() -> list[Path]:
    """The system's font files, fonts/*.ttf, in name order."""
    return sorted(FONTS.glob("*.ttf"))


def add_system_fonts(disk: Path) -> None:
    """The system's fonts (`system_font_files`) into \\WINNT\\Fonts on the disk image `disk`, by their
    own names, the directory made first."""
    image = f"{disk}{PARTITION}"
    for command in (
        ["mmd", "-i", image, FONTS_DIRECTORY],
        ["mcopy", "-i", image, *map(str, system_font_files()), f"{FONTS_DIRECTORY}/"],
    ):
        subprocess.run(command, check=True, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)


def disk_with_programs(build: Build, programs: list[Path], path: Path, *,
                       corpus: list[Path] = (), fonts: bool = False) -> Path:
    """A copy of `build`'s disk at `path` with `programs` added to its system directory
    (\\WINNT\\system32): programs the disk the tests boot leaves out, cmd.exe for one. The files in
    `corpus` go to \\CORPUS, by their upper-cased names, as the disk build places the corpus's; with
    `fonts`, the system's fonts go to \\WINNT\\Fonts (`add_system_fonts`)."""
    path.parent.mkdir(parents=True, exist_ok=True)
    shutil.copyfile(build.disk, path)
    copies = [[*map(str, programs), SYSTEM_DIRECTORY]] if programs else []
    copies += [[str(file), f"::/{CORPUS_DIRECTORY}/{file.name.upper()}"] for file in corpus]
    try:
        for copy in copies:
            subprocess.run(
                ["mcopy", "-i", f"{path}{PARTITION}", *copy],
                check=True, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True,
            )
        if fonts:
            add_system_fonts(path)
    except subprocess.CalledProcessError as error:
        path.unlink(missing_ok=True)
        added = ", ".join([*(p.name for p in [*programs, *corpus]), *(["the fonts"] if fonts else [])])
        raise RuntimeError(f"adding {added} to the disk failed:\n{error.stdout}") from None
    return path


def boot_with_programs(build: Build, programs: list[Path], log_path: Path, *, fonts: bool = False,
                       memory: str = RAM_MEMORY, **options) -> tuple[str, str]:
    """`boot` of `build`'s kernel on a copy of its disk with `programs` (and with `fonts`, the
    system's fonts) added (`disk_with_programs`), the copy beside the other variants, named after
    the log, and removed after the boot; `options` are `boot`'s own. Returns what `boot` does."""
    variant = disk_with_programs(build, programs, WORK / "variants" / f"{log_path.stem}.img", fonts=fonts)
    try:
        return boot(Build(build.kernel, variant), image="kernel", memory=memory, log_path=log_path,
                    **options)
    finally:
        variant.unlink(missing_ok=True)


# The marker before QEMU's stderr in a boot's log.
QEMU_STDERR = "--- QEMU stderr ---"


def qemu_complaint(log: str) -> str | None:
    """The first line QEMU wrote on its stderr during the boot, if any."""
    _, marker, rest = log.partition(QEMU_STDERR)
    if not marker:
        return None
    return next((line.strip() for line in rest.splitlines() if line.strip()), None)


def read_log(path: Path) -> str:
    try:
        return path.read_text(encoding="latin-1")
    except FileNotFoundError:
        return ""


def complete_lines(log: str) -> str:
    """`log` up to its last line end. QEMU writes COM1 to the log a byte at a time as the guest
    sends it, so a log read while the guest runs can end inside a line: "F2K: user process exited
    normally (exit c" is not yet its exit code, nor "F2" a line of the program's. A boot's `done`
    sees only finished lines, and a boot stopped by its harness keeps only those."""
    return log[:log.rfind("\n") + 1]


def lines_of(log: str) -> list[str]:
    return [line.rstrip("\r") for line in log.splitlines()]


def tail(log: str, count: int = 40) -> str:
    return "\n".join(lines_of(log)[-count:])


def failure_context(log_path: Path, log: str) -> str:
    """The lines a failed boot's message ends with: where its log is, and COM1's tail."""
    return f"log: {log_path}\n--- COM1 (tail) ---\n{tail(log)}"


# --- The kernel cases' expected-string rules ---------------------------------------------------


def matches(expected: str, line: str) -> bool:
    """Whether a line satisfies an `expects` string: a substring, or a `re:` regular expression."""
    if expected.startswith("re:"):
        return re.search(expected[3:], line) is not None
    return expected in line


def matches_whole(expected: str | re.Pattern[str], line: str) -> bool:
    """Whether a line is what a test expects of it, the whole line: equal to a string, or a
    pattern's full match (a screen's row, a program's output line; `matches` is the `expects`
    strings' looser rule)."""
    if isinstance(expected, str):
        return line == expected
    return expected.fullmatch(line) is not None


@dataclass
class Expectation:
    """A kernel case's COM1 rules: every `expects` string appears on some line (in order, each on a
    later line, when `ordered`); the `contiguous` strings match consecutive lines, in order; no
    `forbids` string appears. An `expects` string written `re:<pattern>` is a regular expression
    searched in the line instead of a substring."""

    expects: list[str]
    ordered: bool = False
    contiguous: list[str] = field(default_factory=list)
    forbids: list[str] = field(default_factory=list)

    def check(self, log: str) -> tuple[str, str]:
        """("pass", ""), ("forbidden", the string), or ("pending", what is still missing)."""
        seen = [False] * len(self.expects)
        next_expect = 0
        next_block = 0
        for line in lines_of(log):
            for forbidden in self.forbids:
                if forbidden in line:
                    return "forbidden", forbidden
            if self.ordered:
                if next_expect < len(self.expects) and matches(self.expects[next_expect], line):
                    next_expect += 1
            else:
                for index, expected in enumerate(self.expects):
                    if not seen[index] and matches(expected, line):
                        seen[index] = True
            if next_block < len(self.contiguous):
                if self.contiguous[next_block] in line:
                    next_block += 1
                else:
                    next_block = 1 if self.contiguous[0] in line else 0
        if self.ordered and next_expect < len(self.expects):
            return "pending", f"in order, next: {self.expects[next_expect]!r}"
        missing = [e for e, ok in zip(self.expects, seen) if not ok] if not self.ordered else []
        if missing:
            return "pending", "missing: " + ", ".join(repr(m) for m in missing)
        if next_block < len(self.contiguous):
            return "pending", f"contiguous block broken before {self.contiguous[next_block]!r}"
        return "pass", ""


# --- The corpus's capture blocks ------------------------------------------------------------------

ENTER = "F2K: entering ring 3"
# The boot's own checks, reported before any program runs: every block's boot must pass them.
BOOT_CHECKS = ("F2K Booted Successfully", "F2K: frame database audit: ok")
# A process's end: a one-process boot's form, or a batch's, which names the process's index and
# name ("F2K: process 3 (bare) exited normally ...").
END = re.compile(r"^F2K: (?:user process|process \d+ \(.*\)) (exited normally|ended by fault)")
# A child's end: a process another process started, not one the command line lists. Its form names
# its process id and its image's name (the file name without its extension, as a batch's names
# it) and stays outside END's, so it never ends a block: "F2K: child process 136 (spawn) exited
# normally (exit code=0)", or "F2K: child process 136 (spawn) ended by fault (vector 14, exit
# code=3221225477)". No teardown audit line follows it. The child's own output is its parent's:
# the real machine's capture has it inside the parent's block, and the parent's part of the log
# carries it.
CHILD_END = re.compile(r"^F2K: child process (\d+) \((.*)\) (exited normally|ended by fault)")
EXIT_CODE = re.compile(r"exit code=(\d+)")
# Kernel output inside the program's span: its own report lines, the fault dump and the stop line.
KERNEL_PREFIXES = ("F2K:", "CPU EXCEPTION:", "STOP:")
DUMP_PREFIXES = ("  error code ", "  EAX ", "  ESI ", "  DS ", "  raised from ring 3", "  CR2 ")


@dataclass
class Block:
    """One captured run: its command line, the program's output, and the exit code (None when the
    capture did not record one)."""

    command: str
    lines: list[str] = field(default_factory=list)
    exit_code: int | None = None

    @property
    def section(self) -> str:
        return self.command.split(" ", 1)[1] if " " in self.command else "(default)"

    @property
    def name(self) -> str:
        """The section's name: its first argument (a fixture's `[pins]` key)."""
        return self.section.split(" ", 1)[0]


# hello's run, as its fixture pins it: the one line, then a clean exit (the core tests' plain
# program: test_textscreen reads it off the screen, test_input boots it under the keyboard's
# diagnostic).
HELLO = Block("hello.exe", ["Hello, world!"], exit_code=0)


class CaptureError(Exception):
    """A capture file that is not a well-formed sequence of blocks."""


def parse_capture(path: Path) -> list[Block]:
    """A capture's blocks (tests/capture.bat's ">>> command / output / <<< exit code=N"), exactly:
    lines before the first block are its header (provenance), blank lines may separate blocks, and
    anything else outside a block, or a block without its exit code line, is an error."""
    blocks: list[Block] = []
    closed = True
    for number, line in enumerate(lines_of(path.read_text(encoding="latin-1")), start=1):
        if line.startswith(">>> "):
            if not closed:
                raise CaptureError(f"{path}:{number}: a block starts before the last one's exit code")
            blocks.append(Block(line[4:]))
            closed = False
        elif not blocks:
            continue  # the header, before the first block
        elif line.startswith("<<< exit code="):
            if closed:
                raise CaptureError(f"{path}:{number}: an exit code line outside a block")
            blocks[-1].exit_code = int(line[len("<<< exit code="):]) & 0xFFFFFFFF
            closed = True
        elif closed:
            if line.strip():
                raise CaptureError(f"{path}:{number}: a line between blocks: {line!r}")
        else:
            blocks[-1].lines.append(line)
    if not closed:
        raise CaptureError(f"{path}: its last block has no exit code line")
    return blocks


def read_capture(fixture: str) -> list[Block]:
    """A fixture's blocks: its capture (output.txt), with the blocks of its overrides.txt (those the
    capture script cannot take: an interactive console, a real-hardware answer) merged over it. An
    override replaces the captured block with the same command line, in place, or comes after them
    all."""
    directory = fixture_directory(fixture)
    blocks = parse_capture(directory / "output.txt")
    overrides = directory / "overrides.txt"
    if overrides.is_file():
        for override in parse_capture(overrides):
            at = next((i for i, block in enumerate(blocks) if block.command == override.command), None)
            if at is None:
                blocks.append(override)
            else:
                blocks[at] = override
    return blocks


def mask_pattern(mask: str) -> re.Pattern[str]:
    """A capture mask: each "*" stands for one value (a run of non-blank characters), each "**" for
    any text (words and the blanks between them, at least one character), the rest is literal."""
    texts = (r"\S+".join(re.escape(part) for part in text.split("*")) for text in mask.split("**"))
    return re.compile(".+".join(texts))


def process_ended(log: str) -> bool:
    return any(END.match(line) for line in lines_of(log)) or "KERNEL PANIC" in log


def program_output(log: str) -> tuple[list[str], int | None]:
    """The program's lines in a boot's log and its exit code (None when it did not end).

    A block ends when its whole process tree has ended, as the real machine's capture closes a
    block only once the program's descendants are done (a `_P_OVERLAY` child prints after its
    parent's end): the program's lines run past its own end line, through what its descendants
    print after it, to its teardown audit line, which the kernel prints only once the program and
    every process descended from it have ended (or to the next program's start, the suite's
    summary, the log's end). Its descendants' output lines are its own; their end lines, and its
    own, are kernel lines, left out. The exit code is the program's own, from its end line."""
    lines = lines_of(log)
    start = next((i + 1 for i, line in enumerate(lines) if line.startswith(ENTER)), None)
    if start is None:
        return [], None
    output = []
    exit_code = None
    for line in lines[start:]:
        if line == QEMU_STDERR:
            break  # COM1 ends here; what follows is QEMU's own
        if TEARDOWN.match(line) or START.match(line) or line.startswith(SUMMARY):
            break  # the process tree has ended
        if END.match(line):
            if exit_code is None:
                match = EXIT_CODE.search(line)
                exit_code = int(match.group(1)) if match else None
            continue
        if line.startswith(KERNEL_PREFIXES) or line.startswith(DUMP_PREFIXES):
            continue
        output.append(line)
    return output, exit_code


def compare_block(block: Block, log: str, masks: list[re.Pattern[str]]) -> str | None:
    """None when the boot reproduced the block; otherwise why not, in one line."""
    lines = lines_of(log)
    if "KERNEL PANIC" in log:
        at = next(i for i, line in enumerate(lines) if "KERNEL PANIC" in line)
        message = " ".join(line.strip() for line in lines[at:at + 3] if line.strip())
        return message
    # The boot's own checks hold under every program: the kernel reports them and carries on. (The
    # teardown's audit, after the program, is judged last: a program mismatch says more.)
    failed = next(
        (line.strip() for line in lines
         if ("audit FAILED" in line or "audit: FAILED" in line) and not TEARDOWN.match(line)),
        None,
    )
    if failed is not None:
        return failed
    for check in BOOT_CHECKS:
        if not any(line.startswith(check) for line in lines):
            return f"the boot did not report [{check}]"
    if not any(line.startswith(ENTER) for line in lines):
        refusal = next(
            (line.strip() for line in lines
             if "not loaded" in line or "refused" in line or "names no file" in line),
            "the program never entered ring 3",
        )
        return refusal
    actual, exit_code = program_output(log)
    if exit_code is None:
        # A kernel fault outside any user attribution halts with its diagnostic and no end line:
        # name it rather than the program lines it cut short (its dump lines are filtered out of
        # the program's output as kernel lines).
        at = next((i for i, line in enumerate(lines) if line.startswith("CPU EXCEPTION:")), None)
        if at is not None:
            dump = [line.strip() for line in lines[at:at + 4] if line.strip()]
            return "kernel fault, the process never ended: " + " | ".join(dump)

    def same(expected: str, got: str) -> bool:
        return expected == got or any(m.fullmatch(expected) and m.fullmatch(got) for m in masks)

    for number, expected in enumerate(block.lines, start=1):
        if number > len(actual):
            return f"line {number}: missing, expected [{expected}]"
        if not same(expected, actual[number - 1]):
            return f"line {number}: [{actual[number - 1]}], expected [{expected}]"
    if len(actual) > len(block.lines):
        return f"line {len(block.lines) + 1}: extra [{actual[len(block.lines)]}]"
    if exit_code is None:
        return "the process did not end"
    if block.exit_code is not None and exit_code != block.exit_code:
        return f"exit code {exit_code:#010x}, expected {block.exit_code:#010x}"
    return teardown_problem(lines)


# The teardown audit line that follows every process's end: the frame database back at the
# post-boot baseline ("... teardown audit: frame database ok"), or what is off ("... teardown audit
# FAILED: ..."). A suite leg's line names the leg ("F2K: process 3 teardown audit ..."). A child's
# end has none (CHILD_END).
TEARDOWN = re.compile(r"^F2K: (?:process \d+ )?teardown audit")

# The object audit's line, printed only when objects outlived their process (a reference leak),
# before the teardown audit line.
OBJECT_LEAK = re.compile(r"^F2K: object audit FAILED")


def teardown_audited(log: str) -> bool:
    """Whether the boot has gone as far as a corpus block needs: the process ended and was torn
    down (its audit line printed), or the kernel panicked."""
    return any(TEARDOWN.match(line) for line in lines_of(log)) or "KERNEL PANIC" in log


def teardown_problem(lines: list[str]) -> str | None:
    """Why the ended process's teardown failed its audit or never reported one; None when its
    audit is clean."""
    audit = next((line.strip() for line in lines if TEARDOWN.match(line)), None)
    if audit is None:
        end = next((i for i, line in enumerate(lines) if END.match(line)), len(lines))
        fault = next((line.strip() for line in lines[end:] if line.startswith("CPU EXCEPTION:")), None)
        if fault is not None:
            return f"the teardown faulted: {fault}"
        return "the process ended, but its teardown audit never arrived"
    if "FAILED" in audit:
        return audit
    leak = next((line.strip() for line in lines if OBJECT_LEAK.match(line)), None)
    if leak is not None:
        return leak
    return None


# --- The sectioned corpus ------------------------------------------------------------------------
#
# Each sectioned fixture's real-machine capture, tests/<dll>/<name>/output.txt (tests/capture.bat),
# with the blocks of its overrides.txt merged over it, is its expectation; its declaration,
# tests/<dll>/<name>/fixture.toml, says how the comparison goes, and
# tests/<dll>/<name>/test_<name>.py binds `corpus_test(<name>)`: one test per captured block, through
# `blocks` and the `run_block` fixture (tests/conftest.py).

# The fixtures' directory on the boot volume (the Makefile's CORPUS_FIXTURES go to \CORPUS): each
# block's program runs from there, as each runs from its own directory on the real machine.
CORPUS_DIRECTORY = "CORPUS"
CORPUS_TIMEOUT = 20.0

# A pinned export, as a fixture's `[pins]` names it: `dll.Export` (kernel32.CreateFileA), the
# export a C name or a decorated C++ one (msvcrt.??2@YAPAXI@Z, operator new).
PIN = re.compile(r"[a-z0-9_]+\.(?:[A-Za-z_][A-Za-z0-9_]*|\?[A-Za-z0-9_?@$]+)")


@dataclass(frozen=True)
class Captured:
    """One captured block of a fixture, with what its comparison allows."""

    fixture: str
    block: Block
    masks: tuple[re.Pattern[str], ...]
    timeout: float


def blocks(
    fixture: str,
    *,
    gate: bool = False,
    pending: dict[str, str] | None = None,
    unstable: dict[str, str] | None = None,
    skip: dict[str, str] | None = None,
    masks: dict[str, tuple[str, ...]] | None = None,
    pins: dict[str, list[str]] | None = None,
    timeout: float = CORPUS_TIMEOUT,
    retake: str | None = None,
    keys: dict[str, list[dict]] | None = None,
    separate: list[str] | None = None,
) -> list:
    """A fixture's captured blocks as pytest parameters, one per block, its section the id.

    - `gate`: the blocks must pass. Without it the fixture is on the work list: its blocks run as
      expected failures (one that starts passing shows as XPASS; `--runxfail` shows why the others
      fail).
    - `pending`: in a gated fixture, the sections still on the work list, each with what it waits
      for: those blocks run as expected failures.
    - `unstable`: the sections whose block F2K matches only some of the time, each with why and
      what would make it deterministic: a non-strict expected failure (it may pass or fail), a
      stopgap until the cause is fixed, never a way to accept a wrong answer.
    - `skip`: the sections that must never run on F2K, each with why (a call the real machine
      refuses that F2K would carry out): those blocks are skipped, so their batch's boot leaves
      them out (tests/conftest.py, `batch_items`) and nothing compares them. A section both pending
      and skipped is an error.
    - `masks`: per section, the capture lines that carry machine-specific values F2K cannot
      reproduce (an address, the size of a free region the real machine's other allocations bound).
      In that section's block, a capture line matching a mask matches any line that matches the
      same mask; each "*" stands for one value (a run of non-blank characters).

    A `pending`, `skip` or `masks` section the capture has no block for is an error.
    - `pins`: per section name (a block's first argument), the exports its block pins, as
      `dll.Export`; `"*"` for every block. scripts/compat.py reads them (and checks that each names
      an export); a section the capture has no block for is an error here.
    - `timeout`: seconds per boot.
    - `retake`: the capture must be retaken before it counts (the reason): the blocks are skipped.
    - `keys`: per section, the keys its block waits for a person to press (`KeyStep`'s fields); a
      section the capture has no block for is an error.
    - `separate`: the sections booted each on its own, beside the boot of the fixture's other
      blocks (`separate_sections`); a section the capture has no block for is an error.
    """
    import pytest

    marks = [pytest.mark.corpus]
    if retake is not None:
        marks.append(pytest.mark.skip(reason=f"capture to retake: {retake}"))
    elif not gate:
        marks.append(pytest.mark.xfail(reason=f"{fixture} is not served yet", strict=True))
    captured = read_capture(fixture)
    sections = {block.section for block in captured}
    for field_name, keyed in (("pending", pending or {}), ("unstable", unstable or {}),
                              ("skip", skip or {}), ("masks", masks or {}),
                              ("keys", keys or {}), ("separate", separate or [])):
        unknown = sorted(set(keyed) - sections)
        if unknown:
            raise ValueError(f"{fixture}: {field_name} names sections with no captured block: {unknown}")
    both = sorted(set(pending or {}) & set(skip or {}))
    if both:
        raise ValueError(f"{fixture}: sections both pending and skipped: {both}")
    unexplained = sorted(section for section, reason in (skip or {}).items()
                         if not (isinstance(reason, str) and reason.strip()))
    if unexplained:
        raise ValueError(f"{fixture}: skip gives no reason for {unexplained}")
    unknown = sorted(set(pins or {}) - {block.name for block in captured} - {"*"})
    if unknown:
        raise ValueError(f"{fixture}: pins names sections with no captured block: {unknown}")
    for section, steps in (keys or {}).items():
        key_steps(section, steps)
    for section, exports in (pins or {}).items():
        malformed = [pin for pin in exports if not PIN.fullmatch(pin)]
        if malformed:
            raise ValueError(f"{fixture}: pins {section!r}: not dll.Export: {malformed}")
    patterns = {section: tuple(mask_pattern(mask) for mask in section_masks)
                for section, section_masks in (masks or {}).items()}
    params = []
    seen: dict[str, int] = {}
    for block in captured:
        seen[block.section] = seen.get(block.section, 0) + 1
        case_id = block.section if seen[block.section] == 1 else f"{block.section}#{seen[block.section]}"
        block_marks = marks
        if skip and block.section in skip:
            # Never run on F2K: skipped, not expected to fail.
            block_marks = [pytest.mark.corpus, pytest.mark.skip(reason=f"never run on F2K: {skip[block.section]}")]
        elif gate and pending and block.section in pending:
            block_marks = marks + [pytest.mark.xfail(reason=pending[block.section], strict=True)]
        elif unstable and block.section in unstable:
            block_marks = marks + [pytest.mark.xfail(reason=f"unstable: {unstable[block.section]}", strict=False)]
        captured_block = Captured(fixture, block, patterns.get(block.section, ()), timeout)
        params.append(pytest.param(captured_block, id=case_id, marks=block_marks))
    return params


@functools.cache
def fixture_directories() -> dict[str, Path]:
    """Every declared fixture's directory, by name: tests/<dll>/<name>/, the one holding its
    fixture.toml. The fixtures are grouped by the DLL they exercise, but the disk carries them all
    in one directory (and the pins and results key on the bare name): a name two groups declare is
    an error."""
    directories: dict[str, Path] = {}
    for path in sorted(TESTS.glob("*/*/fixture.toml")):
        name = path.parent.name
        if name in directories:
            first, second = (where.relative_to(REPO_ROOT) for where in (directories[name], path.parent))
            raise ValueError(f"fixture {name!r} is declared twice, in {first} and {second}: the names must be"
                             " unique across the groups")
        directories[name] = path.parent
    return directories


def fixture_directory(fixture: str) -> Path:
    """A declared fixture's directory, tests/<dll>/<fixture>/."""
    try:
        return fixture_directories()[fixture]
    except KeyError:
        raise ValueError(f"no fixture {fixture!r} is declared (tests/*/{fixture}/fixture.toml)") from None


def declaration(fixture: str) -> dict:
    """A fixture's declaration, tests/<dll>/<fixture>/fixture.toml (tests/README.md documents its
    fields)."""
    with open(fixture_directory(fixture) / "fixture.toml", "rb") as file:
        return tomllib.load(file)


# A sectioned fixture's real-machine files: its program and its capture. A fixture declared before
# they are checked in has neither: it is awaited (its source may lead them, written here and built
# and captured on the real machine).
REAL_MACHINE_FILES = ("{name}.exe", "output.txt")
# A script fixture's real-machine file: its capture alone (its script is written here, and nothing
# is built).
SCRIPT_REAL_MACHINE_FILES = ("output.txt",)


def real_machine_files(fixture: str) -> list[Path]:
    """A fixture's real-machine files (REAL_MACHINE_FILES, or SCRIPT_REAL_MACHINE_FILES for a
    script fixture), by path."""
    directory = fixture_directory(fixture)
    script = declaration(fixture).get("kind") == "script"
    names = SCRIPT_REAL_MACHINE_FILES if script else REAL_MACHINE_FILES
    return [directory / name.format(name=fixture) for name in names]


def awaited(fixture: str) -> bool:
    """Whether a fixture is declared ahead of its real-machine files: none of them is checked in
    (tests/harness/test_repository.py refuses a fixture holding only some)."""
    return not any(path.exists() for path in real_machine_files(fixture))


# --- Script fixtures ------------------------------------------------------------------------------
#
# A script fixture, tests/cmd/<name>/, is a batch script, <name>.cmd, that a cmd.exe of its own runs
# (`cmd /c <name>.cmd`) from the script's directory: Windows 2000's cmd.exe on the real machine
# (tests/capture.bat), F2K's on F2K. Its capture is one block, that command line's. On F2K the
# script goes into \CORPUS on a copy of the disk, with F2K's cmd.exe beside it (and in
# \WINNT\system32, where ComSpec names it): the kernel starts a program in its image's own
# directory, so the cmd.exe in \CORPUS runs the script from there, as the real machine runs it from
# its own. The corpus's programs sit beside it there (spawnkid.exe, which capture.bat copies beside
# the script on the real machine).

# The script fixtures' group: tests/cmd/<name>/.
SCRIPT_GROUP = "cmd"
# F2K's command interpreter as the userland workspace builds it (the disk the tests boot leaves it
# out).
SCRIPT_INTERPRETER = BUILT_PROGRAMS / "cmd.exe"


def script_path(fixture: str) -> Path:
    """A script fixture's script, tests/cmd/<fixture>/<fixture>.cmd."""
    return fixture_directory(fixture) / f"{fixture}.cmd"


def script_command(fixture: str) -> str:
    """The command line of a script fixture's one block: its script, run by a cmd.exe of its own."""
    return f"cmd /c {fixture}.cmd"


def script_disk(build: Build, fixture: str, path: Path) -> Path:
    """A copy of `build`'s disk at `path` for a script fixture's boot: F2K's cmd.exe in
    \\WINNT\\system32 and in \\CORPUS, and the fixture's script in \\CORPUS."""
    if not SCRIPT_INTERPRETER.exists():
        raise RuntimeError(f"{SCRIPT_INTERPRETER} is missing: `make disk` builds and copies it")
    return disk_with_programs(build, [SCRIPT_INTERPRETER], path,
                              corpus=[SCRIPT_INTERPRETER, script_path(fixture)])


def script_masks(fixture: str, declared: dict, captured: list[Block]) -> dict[str, tuple[str, ...]]:
    """A script fixture's masks, its declaration's `masks` (a list: the fixture has one block), by
    that block's section, as `blocks` takes them. The capture must be `script_command`'s one
    block."""
    commands = [block.command for block in captured]
    if commands != [script_command(fixture)]:
        raise ValueError(f"{fixture}: a script's capture is one block, [{script_command(fixture)}];"
                         f" it holds {commands}")
    masks = declared.get("masks", [])
    if not isinstance(masks, list):
        raise ValueError(f"{fixture}: a script's masks are a list, its one block's")
    return {captured[0].section: tuple(masks)} if masks else {}


# --- A fixture's disk ----------------------------------------------------------------------------
#
# A batch boots the disk the tests boot, unless its fixture needs more on it: a script fixture boots
# `script_disk`, and a sectioned fixture declaring `system_programs` boots a copy with those of
# F2K's own programs added to \WINNT\system32 (cmd.exe, for a section running the machine's own),
# and one declaring `data_files` a copy with those files of its directory added to \CORPUS beside
# its program (a font file it loads, which sits beside it on the real machine), and one declaring
# `system_fonts = true` a copy with the system's fonts (fonts/*.ttf) in \WINNT\Fonts, which the
# kernel loads at its start (text in the System font, the dialog faces).


def system_programs(fixture: str) -> list[Path]:
    """The programs a sectioned fixture's declaration adds to \\WINNT\\system32 for its boot, its
    `system_programs` (a list of names, `["cmd"]`: userland/<name>, built as <name>.exe), by path;
    none by default."""
    names = declaration(fixture).get("system_programs", [])
    if not isinstance(names, list) or not all(isinstance(name, str) and name for name in names):
        raise ValueError(f"{fixture}: system_programs is a list of program names, [\"cmd\"]")
    if len(set(names)) != len(names):
        raise ValueError(f"{fixture}: system_programs names a program twice: {names}")
    return [BUILT_PROGRAMS / f"{name}.exe" for name in names]


def boot_under(fixture: str) -> str | None:
    """The program a sectioned fixture's declaration wraps its blocks' command lines under, its
    `boot_under`: the boot runs `<boot_under> \\CORPUS\\<command>`, so the program runs the block's
    command line itself and its exit code is the block's (FiSH's `WINNT\\system32\\fish.exe` sets
    the graphics mode before the block's program runs). One program path on the boot volume, no
    arguments; None by default."""
    under = declaration(fixture).get("boot_under")
    if under is None:
        return None
    if not isinstance(under, str) or not under or any(character.isspace() for character in under):
        raise ValueError(f"{fixture}: boot_under is one program path with no arguments, {under!r}")
    return under


def data_files(fixture: str) -> list[Path]:
    """The files of a sectioned fixture's directory its declaration adds to \\CORPUS for its boot,
    its `data_files` (a list of file names, `["f2ktahom.ttf"]`), by path; none by default."""
    names = declaration(fixture).get("data_files", [])
    if not isinstance(names, list) or not all(isinstance(name, str) and name for name in names):
        raise ValueError(f"{fixture}: data_files is a list of file names, [\"f2ktahom.ttf\"]")
    if len(set(names)) != len(names):
        raise ValueError(f"{fixture}: data_files names a file twice: {names}")
    return [fixture_directory(fixture) / name for name in names]


def system_fonts(fixture: str) -> bool:
    """Whether a sectioned fixture's declaration adds the system's fonts to \\WINNT\\Fonts for its
    boot, its `system_fonts` (true or false); false by default."""
    declared = declaration(fixture).get("system_fonts", False)
    if not isinstance(declared, bool):
        raise ValueError(f"{fixture}: system_fonts is true or false, not {declared!r}")
    return declared


@functools.cache
def separate_sections(fixture: str) -> tuple[str, ...]:
    """The sections a sectioned fixture's declaration boots each on its own, its `separate` (none
    by default): a long section (one waiting out a timeout the real machine waits out too) then
    runs in a boot of its own, beside the boot of the fixture's other blocks, on another worker,
    instead of holding the whole batch up."""
    declared = declaration(fixture).get("separate", [])
    if not (isinstance(declared, list) and all(isinstance(section, str) and section for section in declared)):
        raise ValueError(f"{fixture}: separate is a list of section names")
    if len(set(declared)) != len(declared):
        raise ValueError(f"{fixture}: separate names a section twice")
    return tuple(declared)


def batch_of(fixture: str, section: str) -> str:
    """The batch a fixture's block runs in (its boot, named so in the logs and profiles): the
    fixture's own, `<fixture>`, or for a section it declares `separate`, `<fixture>-<section>`."""
    if section not in separate_sections(fixture):
        return fixture
    return f"{fixture}-{re.sub(r'[^A-Za-z0-9._-]+', '_', section)}"


def fixture_mouse(fixture: str) -> bool:
    """Whether a fixture's boot keeps the PS/2 mouse, its declaration's `mouse` (false by default:
    the boot has none, `NO_MOUSE_OPTION`): a fixture whose capture's machine had a mouse and whose
    blocks show it (the cursor fixture's ShowCursor count starting at 0) declares it."""
    mouse = declaration(fixture).get("mouse", False)
    if not isinstance(mouse, bool):
        raise ValueError(f"{fixture}: mouse is true or false, not {mouse!r}")
    return mouse


def fixture_storage(fixture: str) -> str | None:
    """Where a fixture's boot reads its disk, its declaration's `storage` (see STORAGES): "ide" for
    a fixture exercising the IDE path; None, the run's storage, by default."""
    storage = declaration(fixture).get("storage")
    if storage is not None and storage not in STORAGES:
        raise ValueError(f"{fixture}: storage is one of {STORAGES}, not {storage!r}")
    return storage


# A guest-memory size QEMU's -m takes: "32M" and friends.
MEMORY_SIZE = re.compile(r"[0-9]+[KMG]?")


def fixture_memory(fixture: str, section: str | None = None) -> str | None:
    """The guest memory a fixture's boot runs with, its declaration's `memory` ("32M"; None, the
    run's RAM_MEMORY, by default), or for a `separate` section's boot, that section's own where
    `[section_memory]` names it (`section_memory`). It reaches QEMU's -m only where the disk is
    the IDE drive (`storage = "ide"`): the module boots ("ram", "usb", "xhci") load the whole disk
    image as a module, so they keep RAM_MEMORY whatever `memory` says, and a fixture declaring
    `memory` or `[section_memory]` must declare `storage = "ide"` too."""
    declared = declaration(fixture)
    memory = declared.get("memory")
    own = section_memory(fixture)
    if section is not None and section in own:
        memory = own[section]
    elif memory is not None:
        check_memory_size(fixture, "memory", memory)
    if (memory is not None or own) and fixture_storage(fixture) != "ide":
        raise ValueError(f"{fixture}: memory needs storage = \"ide\": the \"ram\", \"usb\" and \"xhci\""
                         " boots load the whole disk image as a module and keep RAM_MEMORY")
    return memory


def check_memory_size(fixture: str, key: str, memory) -> None:
    """Fail unless `memory` (a fixture's `key`) is a guest size QEMU's -m takes."""
    if not isinstance(memory, str) or MEMORY_SIZE.fullmatch(memory) is None:
        raise ValueError(f"{fixture}: {key} is a guest size QEMU's -m takes, \"32M\", not {memory!r}")


def section_memory(fixture: str) -> dict[str, str]:
    """The guest memory of a fixture's `separate` sections' boots, by section, its declaration's
    `[section_memory]` (`commitlimit = "128M"`; none by default): a section whose capture needs
    another machine size than the fixture's other blocks boots with its own. Each section it names
    must be `separate`, the one boot of the others keeping the fixture's `memory`."""
    declared = declaration(fixture).get("section_memory", {})
    if not isinstance(declared, dict):
        raise ValueError(f"{fixture}: section_memory is a table of section names to guest sizes")
    for section, memory in declared.items():
        check_memory_size(fixture, f"section_memory.{section}", memory)
        if section not in separate_sections(fixture):
            raise ValueError(f"{fixture}: section_memory names {section}, which is not separate")
    return declared


def fixture_programs(fixture: str) -> list[Path]:
    """The programs a fixture's boot runs, by path: its own and the companion programs beside it
    (the children it starts), its `boot_under` program and its `system_programs`; a script
    fixture's cmd.exe, and the programs its script names."""
    directory = fixture_directory(fixture)
    programs = sorted(directory.glob("*.exe"))
    if declaration(fixture).get("kind") == "script":
        programs.append(SCRIPT_INTERPRETER)
        script = script_path(fixture)
        words = PROGRAM_WORD.findall(script.read_text(errors="replace")) if script.exists() else []
        programs += [path for path in map(program_path, words) if path is not None]
        return programs
    under = boot_under(fixture)
    if under is not None:
        programs.append(program_path(under) or BUILT_PROGRAMS / under.rsplit("\\", 1)[-1].lower())
    return programs + system_programs(fixture)


def fixture_needs(fixture: str) -> frozenset[str]:
    """The subsystems a fixture's boot needs: its declaration's `needs` (subsystem names, the alias
    `gui` among them: OPTIONAL_SUBSYSTEMS, SUBSYSTEM_ALIASES), else what its programs import
    (`fixture_programs`, `program_needs`: user32 or gdi32 → gui; a program missing from the build
    may need anything: every subsystem); and whatever it declares, `keyboard` for its `[keys]` and
    its `mouse` (the i8042 driver, both ports), and `fonts` for its `system_fonts`. The IDE disk's `ide` the boot adds itself (`boot`)."""
    declared = declaration(fixture)
    if "needs" in declared:
        needs = set(subsystem_names(declared["needs"], fixture))
    else:
        needs = set()
        for program in fixture_programs(fixture):
            needs |= program_needs(program) if program.is_file() else EVERY_SUBSYSTEM
    if declared.get("keys") or fixture_mouse(fixture):
        needs.add("keyboard")
    if system_fonts(fixture):
        needs.add("fonts")
    return frozenset(needs)


def corpus_disk(build: Build, fixture: str, path: Path) -> Path | None:
    """The disk a fixture's batch boots when it is not `build`'s own: a copy at `path`, a script
    fixture's (`script_disk`) or a sectioned one's with its `system_programs`, `data_files` and
    `system_fonts` added; None for the disk the tests boot."""
    if declaration(fixture).get("kind") == "script":
        return script_disk(build, fixture, path)
    programs = system_programs(fixture)
    files = data_files(fixture)
    fonts = system_fonts(fixture)
    if not programs and not files and not fonts:
        return None
    missing = [program.name for program in programs if not program.exists()]
    if missing:
        raise RuntimeError(f"{', '.join(missing)} missing from {BUILT_PROGRAMS}: `make disk` builds the programs")
    return disk_with_programs(build, programs, path, corpus=files, fonts=fonts)


def corpus_params(fixture: str) -> list:
    """A sectioned or script fixture's blocks as pytest parameters, as its declaration says to
    compare them; one skipped parameter for a fixture still awaiting its real-machine files."""
    import pytest

    declared = declaration(fixture)
    kind = declared.get("kind")
    if kind not in ("sectioned", "script"):
        raise ValueError(f"{fixture_directory(fixture).relative_to(REPO_ROOT)}/fixture.toml does not declare"
                         " a sectioned or script fixture")
    if awaited(fixture):
        what = "capture" if kind == "script" else "build and capture"
        reason = (f"{fixture} awaits its real-machine {what} "
                  f"({', '.join(path.name for path in real_machine_files(fixture))})")
        return [pytest.param(None, id="awaited", marks=[pytest.mark.corpus, pytest.mark.skip(reason=reason)])]
    fixture_storage(fixture)  # a storage it cannot have fails the collection, not the boot
    fixture_memory(fixture)  # likewise, its memory and its sections' own
    if "needs" in declared:
        subsystem_names(declared["needs"], fixture)  # likewise, its needs
    if kind == "script":
        captured = read_capture(fixture)
        reason = declared.get("pending")
        if reason is not None and not (isinstance(reason, str) and reason.strip()):
            raise ValueError(f"{fixture}: a script's pending is its one block's reason, a string")
        return blocks(
            fixture,
            gate=declared.get("gate", False),
            pending={captured[0].section: reason} if reason is not None else None,
            masks=script_masks(fixture, declared, captured),
            timeout=float(declared.get("timeout", CORPUS_TIMEOUT)),
            retake=declared.get("retake"),
        )
    system_programs(fixture)  # a malformed list fails the collection, not the boot
    boot_under(fixture)  # likewise, its boot_under
    data_files(fixture)  # likewise, its data_files
    system_fonts(fixture)  # likewise, its system_fonts
    separate_sections(fixture)  # likewise, its separate
    return blocks(
        fixture,
        gate=declared.get("gate", False),
        pending=declared.get("pending"),
        unstable=declared.get("unstable"),
        skip=declared.get("skip"),
        masks={section: tuple(lines) for section, lines in declared.get("masks", {}).items()},
        pins=declared.get("pins"),
        timeout=float(declared.get("timeout", CORPUS_TIMEOUT)),
        retake=declared.get("retake"),
        keys=declared.get("keys"),
        separate=declared.get("separate"),
    )


def corpus_test(fixture: str) -> Callable:
    """A sectioned or script fixture's test function, from its declaration: one test per captured
    block, run through the `run_block` fixture (tests/conftest.py), which runs the fixture's
    selected blocks in one boot (its `separate` sections each in one of their own: `batch_of`). A
    fixture's module binds it to test_<fixture>, the name the test
    ids carry and its batch is named after."""
    import pytest

    declared = declaration(fixture)
    params = corpus_params(fixture)

    @pytest.mark.parametrize("captured", params)
    def test(captured, run_block):
        run_block(captured)

    test.__doc__ = declared.get("description")
    return test


# --- Batches: a fixture's blocks in one boot -----------------------------------------------------
#
# A fixture's blocks run in one boot, in the capture's order: the kernel command line lists their
# command lines (` ;; ` between two), and the kernel runs each as its own process, announcing each
# one's start on COM1 before it. The log splits at those lines, and each block is compared on the
# boot's own lines (before the first program) followed by its own part.

# A program's start: its index in the list, the list's length, and its command line.
START = re.compile(r"^F2K: process (\d+) of (\d+): (.*)$")
# The line a boot of several programs ends with, once the last is torn down.
SUMMARY = "F2K: process suite complete:"
# The longest kernel command line the kernel keeps, its terminator included (kernel/src/boot/
# cmdline.rs, MAX_LEN).
KERNEL_COMMAND_LINE = 4096


def block_command(command: str, under: str | None = None) -> str:
    """A block's command line as the boot runs it: from the corpus's directory (`CORPUS\\<command>`,
    a root-relative volume path for the kernel's own boot), or under its fixture's `boot_under`
    program (`WINNT\\system32\\fish.exe \\CORPUS\\<command>`): the program runs the block's command
    line itself — the corpus path rooted, so CreateProcess finds it from the program's own
    directory — and its exit code is the block's."""
    run = f"{CORPUS_DIRECTORY}\\{command}"
    return f"{under} \\{run}" if under is not None else run


def batch_command_line(commands: list[str], under: list[str | None] | None = None) -> str:
    """The user command line that runs `commands` (blocks' command lines) one after another, each
    `block_command` — under its fixture's `boot_under` program where it declares one (`under` the
    blocks' programs, aligned with `commands`)."""
    if under is None:
        under = [None] * len(commands)
    if len(under) != len(commands):
        raise ValueError(f"{len(under)} boot_under programs for {len(commands)} commands")
    return " ;; ".join(block_command(command, each) for command, each in zip(commands, under))


def split_programs(log: str) -> tuple[str, list[tuple[str, str]]]:
    """A boot's log at its programs' start lines: the boot's own part (before the first program),
    and each program that started, as its command line and its part of the log (from its start line
    to the next one's, the last to the end)."""
    prefix: list[str] = []
    programs: list[tuple[str, list[str]]] = []
    for line in log.splitlines(keepends=True):
        start = START.match(line.rstrip("\r\n"))
        if start is not None:
            programs.append((start.group(3), [line]))
        elif programs:
            programs[-1][1].append(line)
        else:
            prefix.append(line)
    return "".join(prefix), [(command, "".join(lines)) for command, lines in programs]


class BatchWatch:
    """A batch boot's stop check: true once the last program is torn down (with several, once the
    summary follows), the kernel panicked, or the running program overran its own timeout (the
    boot's start counts against the first), on the boot's clock (`clock`, a new one by default).
    `overran` then names that program's index."""

    def __init__(self, timeouts: list[float], clock: BootClock | None = None):
        self.timeouts = timeouts
        self.clock = clock or BootClock()
        self.started = 0
        self.since = self.clock.elapsed()
        self.overran: int | None = None

    def __call__(self, log: str) -> bool:
        if "KERNEL PANIC" in log:
            return True
        lines = lines_of(log)
        finished = sum(1 for line in lines if TEARDOWN.match(line))
        if finished >= len(self.timeouts) and (len(self.timeouts) == 1 or SUMMARY in log):
            return True
        started = sum(1 for line in lines if START.match(line))
        if started != self.started:
            self.started, self.since = started, self.clock.elapsed()
        running = max(started, 1) - 1
        if self.clock.elapsed() - self.since > self.timeouts[min(running, len(self.timeouts) - 1)]:
            self.overran = running
            return True
        return False


@dataclass
class Batch:
    """A batch boot's outcome: the blocks' command lines it ran, in order; its log (at `log_path`)
    and why it stopped ("done", "exited", "timeout"); the log split at the programs' starts; and
    each block's `boot_under` program (None for most), as `block_command` wraps its command line."""

    commands: list[str]
    log: str
    log_path: Path
    stopped: str
    prefix: str
    programs: list[tuple[str, str]]
    under: list[str | None] = field(default_factory=list)
    # Whether the boot chose its subsystems (a `subsys=`): its log is then checked for a reach into
    # one it left out (`undeclared_subsystem`).
    narrowed: bool = False

    def stopped_in(self) -> str:
        """The block's command line the boot stopped in: the last to start (the first when none
        did)."""
        return self.commands[max(len(self.programs), 1) - 1]

    def verdict(self, index: int, masks: list[re.Pattern[str]], block: Block) -> str | None:
        """None when block `index` (its capture `block`) was reproduced in its own part of the log;
        otherwise why not, in one line."""
        if index >= len(self.programs) and index > 0:
            return f"not run: the boot stopped in {self.stopped_in()} ({self.stopped})"
        if index < len(self.programs):
            ran = self.programs[index][0]
            under = self.under[index] if index < len(self.under) else None
            expected = block_command(block.command, under)
            if ran != expected:
                return f"the boot ran [{ran}] where [{expected}] was expected"
            part = self.programs[index][1]
        else:
            part = ""  # the boot stopped before the first program: its own lines say why
        if self.narrowed:
            # A reach into a subsystem the boot left out: this block's own, or (the refusal being
            # reported once per boot) an earlier block's, which may be why this one differs.
            undeclared = undeclared_subsystem(self.prefix + part)
            if undeclared is not None:
                return undeclared
            mismatch = compare_block(block, self.prefix + part, masks)
            elsewhere = undeclared_subsystem(self.log)
            if mismatch is not None and elsewhere is not None:
                mismatch += f"; and {elsewhere}"
            return mismatch
        return compare_block(block, self.prefix + part, masks)


def boot_batch(build: Build, captured: list[Captured], *, image: str, log_path: Path,
               timeouts: list[float], keys: dict[str, list[KeyStep]] | None = None,
               storage: str | None = None, memory: str | None = None) -> Batch:
    """Run `captured`'s blocks in one boot of `build` (`image` as `boot` takes it), each its own
    process, in order; `timeouts` are each block's seconds on the boot's clock (`BootClock`; the
    boot's start counts against the first). Each block runs as its `block_command`: under its
    fixture's `boot_under` program where it declares one. With `keys`, each block's section's keys
    are pressed as the block asks for them (`KeyPresser`). `storage` is where the boot reads
    its disk, as `boot` takes it; `memory` is the guest memory for the IDE-disk boot (a fixture's
    declaration; RAM_MEMORY by default). The boot keeps the PS/2 mouse when a block's fixture
    declares `mouse` (`fixture_mouse`). The boot starts the subsystems its blocks' fixtures need,
    together (`fixture_needs`), and each block's verdict fails it for a reach into one it left out
    (`Batch.verdict`)."""
    blocks = [each.block for each in captured]
    under = [boot_under(each.fixture) for each in captured]
    clock = BootClock()
    watch = BatchWatch(timeouts, clock)
    steps: list[Callable[[Path, str], None]] = []
    if keys and any(block.section in keys for block in blocks):
        steps.append(KeyPresser(blocks, keys, under))

    def during(socket: Path, log: str) -> None:
        for step in steps:
            step(socket, log)

    commands = [block.command for block in blocks]
    cmdline = batch_command_line(commands, under)
    # The kernel keeps the first KERNEL_COMMAND_LINE bytes; QEMU's loader puts the kernel's path
    # first.
    if len(str(build.kernel)) + len(cmdline) + 4 >= KERNEL_COMMAND_LINE:
        raise ValueError(f"the batch's command line is {len(cmdline)} bytes, more than the kernel keeps"
                         f" ({KERNEL_COMMAND_LINE}, kernel/src/boot/cmdline.rs MAX_LEN)")
    log, stopped = boot(
        build,
        image=image,
        cmdline=cmdline,
        memory=memory if memory is not None else RAM_MEMORY,
        log_path=log_path,
        timeout=sum(timeouts),
        done=watch,
        kernel_options=REDIRECTED_OPTION,
        during=during if steps else None,
        clock=clock,
        storage=storage,
        needs=batch_needs(captured),
        check_needs=False,
        mouse=any(fixture_mouse(each.fixture) for each in captured),
    )
    if watch.overran is not None:
        stopped = "timeout"
    prefix, programs = split_programs(log)
    return Batch(commands, log, log_path, stopped, prefix, programs, under, narrowed=not FULL_SYSTEM)


def batch_needs(captured: list[Captured]) -> frozenset[str]:
    """The subsystems a batch of blocks needs: the union of their fixtures' (`fixture_needs`)."""
    needs: set[str] = set()
    for fixture in dict.fromkeys(each.fixture for each in captured):
        needs |= fixture_needs(fixture)
    return frozenset(needs)


def log_path_for(nodeid: str) -> Path:
    """Where a test's COM1 log goes: target/qemu/logs/<test id>.log."""
    safe = re.sub(r"[^A-Za-z0-9._-]+", "_", nodeid.split("::", 1)[-1]).strip("_")
    return WORK / "logs" / f"{safe}.log"


def profile_path_for(nodeid: str) -> Path:
    """Where a test's performance profile goes (the suite's `--perf-trace`): target/qemu/profiles/
    <test id>.json, beside the boot's COM1 log, loadable at profiler.firefox.com."""
    safe = re.sub(r"[^A-Za-z0-9._-]+", "_", nodeid.split("::", 1)[-1]).strip("_")
    return WORK / "profiles" / f"{safe}.json"
