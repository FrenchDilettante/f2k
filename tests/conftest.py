"""Shared fixtures for the on-target QEMU tests: the kernel's own boots (tests/core/kernel/test_kernel.py)
and the corpus (tests/<dll>/<name>/test_<name>.py: the sectioned fixtures, and the script fixtures
under tests/cmd/)."""
from __future__ import annotations

import json
import sys
import threading
import time
from pathlib import Path
from typing import Callable

import pytest

import f2kboot

# The profile converter (scripts/perf_profile.py) is a repository script the suite shares.
sys.path.insert(0, str(f2kboot.REPO_ROOT / "scripts"))
import perf_profile  # noqa: E402

# The cargo feature that arms the kernel's tick sampler (kernel/src/perf.rs).
PERF_TRACE = "perf-trace"


def pytest_addoption(parser: pytest.Parser) -> None:
    group = parser.getgroup("f2k", "F2K QEMU tests")
    group.addoption(
        "--no-build",
        action="store_true",
        help="boot the kernel and disk the last `make disk` left; a test needing other features is"
        " skipped (the build stamps say which)",
    )
    group.addoption(
        "--boot-timeout",
        type=float,
        default=None,
        help="seconds per boot (per block in a corpus batch), overriding the cases' own (kernel cases"
        " default 10, corpus blocks 20); counted on the boot's own clock, which leaves out what the"
        " host's load takes from its QEMU (f2kboot.BootClock)",
    )
    group.addoption(
        "--update-screens",
        action="store_true",
        help="record the screen smokes' reference images (tests/core/screens/) from this run's screens"
        " instead of comparing against them",
    )
    group.addoption(
        "--full-system",
        action="store_true",
        help="boot every test with every kernel subsystem (no subsys=), not the narrowed set its"
        " declaration and its programs' imports choose: the drift guard, whose results must equal a"
        " narrowed run's (F2K_FULL_SYSTEM=1 does the same)",
    )
    group.addoption(
        "--perf-trace",
        action="store_true",
        help="build with the kernel's perf-trace feature and write each boot's profile to"
        " target/qemu/profiles/, loadable at profiler.firefox.com (scripts/perf_profile.py)",
    )


def pytest_sessionstart(session: pytest.Session) -> None:
    """Before anything builds: clear the earlier runs' leftovers (stale builds, logs, disk
    variants). Once per run, on the controller (xdist workers carry `workerinput`)."""
    if not hasattr(session.config, "workerinput"):
        f2kboot.prune()


# --- The run's results, kept on disk -------------------------------------------------------------

# Every run's outcomes, test by test, for the reports read after it (scripts/compat.py: the
# compatibility report). Rewritten by each run, a partial one included (the report says so).
RESULTS = f2kboot.REPO_ROOT / "target" / "test-results" / "pytest.json"
# The outcomes by test id: kept on the controller only (xdist relays the workers' reports to it).
OUTCOMES: dict[str, dict] | None = None


def pytest_configure(config: pytest.Config) -> None:
    global OUTCOMES
    # The csrss plan's subset (.scratch/plans/csrss.md, section 4.8): registered by its slice C0,
    # applied to tests by its later slices, retired by C9.
    config.addinivalue_line(
        "markers",
        "csrss: a console or session test the csrss plan boots a second time with the kernel option"
        " `csrss` (smss starts csrss.exe) until that is the default; `-m csrss` selects the subset",
    )
    # Every process's, the xdist workers' too: each boots.
    if config.getoption("--full-system"):
        f2kboot.FULL_SYSTEM = True
    if not hasattr(config, "workerinput"):
        OUTCOMES = {}


@pytest.hookimpl(tryfirst=True)
def pytest_collection_modifyitems(items: list[pytest.Item]) -> None:
    """Tag each corpus block's test with its block (`<fixture>/<section name>`, the key its
    fixture's `[pins]` use): the results carry it, and it travels from xdist workers in the
    reports. Group it with its batch's other blocks (`xdist_group`), so that `--dist loadgroup`
    (pyproject.toml) keeps a batch on one worker, the one that boots it. Before xdist's own hook,
    which reads the groups."""
    for item in items:
        captured = getattr(item, "callspec", None) and item.callspec.params.get("captured")
        if isinstance(captured, f2kboot.Captured):
            item.user_properties.append(("block", f"{captured.fixture}/{captured.block.name}"))
            item.add_marker(pytest.mark.xdist_group(batch_name(item)))


def pytest_runtest_logreport(report: pytest.TestReport) -> None:
    """Fold one phase's report into its test's outcome: passed, failed (any phase failing),
    xfailed (an expected failure: a pending block, an ungated fixture) or skipped."""
    if OUTCOMES is None:
        return
    if report.failed:
        outcome = "failed"
    elif report.skipped:
        outcome = "xfailed" if hasattr(report, "wasxfail") else "skipped"
    elif report.when == "call":
        outcome = "passed"
    else:
        return
    entry = OUTCOMES.setdefault(report.nodeid, dict(report.user_properties))
    if entry.get("outcome") != "failed":
        entry["outcome"] = outcome


def pytest_sessionfinish(session: pytest.Session, exitstatus: int) -> None:
    """Write the run's outcomes (RESULTS), on the controller; a run that ran nothing (a collection
    only) leaves the last one's."""
    if not OUTCOMES:
        return
    RESULTS.parent.mkdir(parents=True, exist_ok=True)
    RESULTS.write_text(json.dumps({
        "finished": time.strftime("%Y-%m-%dT%H:%M:%S%z"),
        "arguments": list(session.config.invocation_params.args),
        "exitstatus": int(exitstatus),
        "tests": OUTCOMES,
    }, indent=1) + "\n")


def build_features(config: pytest.Config, wanted: list[str]) -> list[str]:
    """The cargo features a test's build is made with: those it asks for, and with `--perf-trace`
    the sampler's (it rides every boot)."""
    return [*wanted, PERF_TRACE] if config.getoption("--perf-trace") else list(wanted)


def wanted_feature_sets(items: list[pytest.Item]) -> list[list[str]]:
    """The feature sets the selected tests' builds are made with, the plain one first, then in the
    order the tests come: a kernel case's (tests/core/kernel/test_kernel.py's `case` parameter's
    `features`) or its module's FEATURES. A test asking for one by other means still gets it, built
    when it asks. The diagnostic boots need none: they arm the test hooks every build has by kernel
    option (`f2kboot.make_arguments`)."""
    sets: list[list[str]] = [[]]
    for item in items:
        callspec = getattr(item, "callspec", None)
        case = callspec.params.get("case") if callspec is not None else None
        features = getattr(case, "features", None)
        if features is None:
            features = getattr(getattr(item, "module", None), "FEATURES", None)
        if features and list(features) not in sets:
            sets.append(list(features))
    return sets


# Set at the run's end: the prebuild thread starts no further build.
PREBUILD_STOP = threading.Event()


def pytest_collection_finish(session: pytest.Session) -> None:
    """Under xdist, the first worker builds every feature set the selected tests boot, in a thread,
    from the run's start (`f2kboot.prebuild`): the builds share one lock and one cargo target
    directory, so they run one at a time, but back to back while the workers boot the plain kernel,
    rather than each when a test first asks for it, with that worker waiting. Not with --no-build,
    a collection only, or outside xdist (one process: nothing to overlap)."""
    config = session.config
    workerinput = getattr(config, "workerinput", None)
    if (workerinput is None or workerinput.get("workerid") != "gw0"
            or config.getoption("--no-build") or config.getoption("collectonly")):
        return
    sets = [build_features(config, each) for each in wanted_feature_sets(session.items)]
    threading.Thread(target=f2kboot.prebuild, args=(sets, workerinput["testrunuid"], PREBUILD_STOP),
                     name="f2k-prebuild", daemon=True).start()


def pytest_unconfigure(config: pytest.Config) -> None:
    PREBUILD_STOP.set()


@pytest.fixture(scope="session")
def builder(request: pytest.FixtureRequest, testrun_uid: str) -> Callable[[list[str]], f2kboot.Build]:
    """Build (once per test run) the kernel and disk for a set of cargo features."""
    features = lambda wanted: build_features(request.config, wanted)  # noqa: E731
    if request.config.getoption("--no-build"):

        def reuse(wanted: list[str]) -> f2kboot.Build:
            build = f2kboot.last_build()
            unstamped = f2kboot.unstamped(build)
            if unstamped is not None:
                pytest.fail(f"--no-build: {unstamped}", pytrace=False)
            mismatch = f2kboot.build_mismatch(build, features(wanted))
            if mismatch is not None:
                pytest.skip(f"--no-build: {mismatch}")
            return build

        return reuse

    def build(wanted: list[str]) -> f2kboot.Build:
        try:
            return f2kboot.build(features(wanted), testrun_uid)
        except f2kboot.BuildError as error:
            pytest.fail(str(error), pytrace=False)

    return build


@pytest.fixture
def log_path(request: pytest.FixtureRequest) -> Path:
    """This test's COM1 log (kept after the run, for inspection)."""
    return f2kboot.log_path_for(request.node.nodeid)


@pytest.fixture
def profile_path(request: pytest.FixtureRequest) -> Path:
    """This test's performance profile (the suite's `--perf-trace`)."""
    return f2kboot.profile_path_for(request.node.nodeid)


@pytest.fixture
def profile_writer(request: pytest.FixtureRequest) -> Callable[[str, f2kboot.Build, Path], None]:
    """Write a boot's profile from its log to a path, when the run asked for `--perf-trace`; a log
    without a trace writes nothing."""
    if not request.config.getoption("--perf-trace"):
        return lambda log, build, path: None

    def write(log: str, build: f2kboot.Build, path: Path) -> None:
        trace = perf_profile.parse_trace(log)
        if trace is None or not trace[1]:
            return
        name_of = perf_profile.symbolizer(perf_profile.elf32_symbols(build.kernel))
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(json.dumps(perf_profile.build_profile(trace[1], trace[0], name_of), indent=1))

    return write


@pytest.fixture
def write_profile(profile_writer, profile_path: Path) -> Callable[[str, f2kboot.Build], None]:
    """Write this test's boot's profile (see `profile_writer`)."""
    return lambda log, build: profile_writer(log, build, profile_path)


@pytest.fixture
def boot_timeout(request: pytest.FixtureRequest) -> Callable[[float], float]:
    """The boot timeout: the command line's --boot-timeout, else the case's own."""
    override = request.config.getoption("--boot-timeout")
    return lambda own: override if override is not None else own


def batch_name(item: pytest.Item) -> str:
    """The batch a block's test belongs to: its test function's name, `test_` dropped (a corpus
    fixture's name, or `limine`), or for a corpus fixture's block of a section the fixture
    declares `separate`, that section's own (`f2kboot.batch_of`: `<fixture>-<section>`). The
    batch's log and profile are named after it."""
    name = item.originalname.removeprefix("test_")
    captured = item.callspec.params.get("captured")
    if captured.fixture != name:
        return name  # another suite's batch of blocks (the Limine boot's): never split
    return f2kboot.batch_of(name, captured.block.section)


def batch_items(session: pytest.Session, node: pytest.Item) -> list[pytest.Item]:
    """The blocks this session runs in a block's batch, in collection order (the capture's): its
    test function's blocks of the same batch, those collected and selected, skipped ones aside."""
    name = batch_name(node)
    return [item for item in session.items
            if getattr(item, "function", None) is node.function
            and isinstance(item.callspec.params.get("captured"), f2kboot.Captured)
            and item.get_closest_marker("skip") is None
            and batch_name(item) == name]


# The batches booted by this process, by name: each test function's selected blocks (a corpus
# fixture's `separate` sections each apart), booted once.
BATCHES: dict[str, f2kboot.Batch] = {}


@pytest.fixture
def run_block(request, builder, boot_timeout, profile_writer) -> Callable[[f2kboot.Captured], None]:
    """Run one captured block on F2K, in its batch: the first block of a batch to run boots
    the plain kernel (by QEMU's Multiboot loader, or with `image="disk"` through Limine) with every
    block of the batch this session runs (its test function's, but for a corpus fixture's
    `separate` sections, each a batch of its own: `batch_name`), in order, each its own process,
    run from the corpus's
    directory as its `block_command` (under the fixture's `boot_under` program where it declares
    one, a script fixture's on a copy of the disk with cmd.exe and the script there, a fixture
    declaring `system_programs` or `data_files` on a copy with those programs or files added:
    `f2kboot.corpus_disk`);
    each block's test then reads its own part of that boot's log. It fails
    unless the program's output equals the block line for line (masks applied), the process ends
    with the block's exit code, and its teardown audits clean; a block the boot never reached fails
    as not run, naming the block the boot stopped in. The boot reads its disk from memory (the
    kernel's RAM disk) unless the fixture declares `storage = "ide"` or the run asks for the IDE
    disk (F2K_STORAGE=ide): `f2kboot.boot`; a fixture declaring `memory` boots the IDE disk with
    that guest memory instead of RAM_MEMORY (the small-RAM rung), so it declares `storage = "ide"`
    too (`f2kboot.fixture_memory`), and a `separate` section its `[section_memory]` names boots
    with its own. The boot starts the kernel subsystems its blocks' fixtures need, together
    (`f2kboot.fixture_needs`: a fixture's `needs`, else its programs' imports; all of them under
    `--full-system`), and a block that reached one it left out fails, naming it."""

    def run(captured: f2kboot.Captured, image: str = "kernel") -> None:
        name = batch_name(request.node)
        items = batch_items(request.session, request.node)
        batch = BATCHES.get(name)
        if batch is None:
            build = builder([])
            selected = [item.callspec.params["captured"] for item in items]
            # One declaring `keys` has its interactive blocks' keys pressed as they ask for them.
            keys = {}
            for each in selected:
                for section, steps in f2kboot.declaration(each.fixture).get("keys", {}).items():
                    keys[section] = f2kboot.key_steps(section, steps)
            # A script fixture boots a copy of the disk with cmd.exe and its script in \CORPUS, and a
            # sectioned one declaring `system_programs` a copy with them in \WINNT\system32, and
            # its `data_files` in \CORPUS.
            try:
                variant = f2kboot.corpus_disk(build, captured.fixture,
                                              f2kboot.WORK / "variants" / f"{name}.img")
            except RuntimeError as error:
                pytest.fail(str(error), pytrace=False)
            try:
                batch = f2kboot.boot_batch(
                    build if variant is None else f2kboot.Build(build.kernel, variant),
                    selected,
                    image=image,
                    log_path=f2kboot.log_path_for(name),
                    timeouts=[boot_timeout(each.timeout) for each in selected],
                    keys=keys,
                    storage=f2kboot.fixture_storage(captured.fixture),
                    memory=f2kboot.fixture_memory(captured.fixture, captured.block.section),
                )
            finally:
                if variant is not None:
                    variant.unlink(missing_ok=True)
            BATCHES[name] = batch
            profile_writer(batch.log, build, f2kboot.profile_path_for(name))
        index = next(i for i, item in enumerate(items) if item is request.node)
        mismatch = batch.verdict(index, list(captured.masks), captured.block)
        if mismatch is not None:
            # Why the boot stopped ("done", "exited", "timeout"), where, and anything QEMU itself
            # said.
            context = f"boot stopped: {batch.stopped}"
            if batch.stopped != "done":
                context += f" in {batch.stopped_in()}"
            complaint = f2kboot.qemu_complaint(batch.log)
            if complaint is not None:
                context += f"; QEMU: {complaint}"
            pytest.fail(f"{captured.block.command}: {mismatch}\n{context}\nlog: {batch.log_path}",
                        pytrace=False)

    return run
