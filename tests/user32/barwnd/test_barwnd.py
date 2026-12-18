"""barwnd: one test per block of its capture; tests/user32/barwnd/fixture.toml declares the
comparison. Awaited: the fixture is declared ahead of its real-machine build and capture, so it
is one skipped test until then."""
from f2kboot import corpus_test

test_barwnd = corpus_test("barwnd")
