"""barwnd: one test per block of its capture; tests/user32/barwnd/fixture.toml declares the
comparison. Captured on the real machine; every block passes on F2K line for line."""
from f2kboot import corpus_test

test_barwnd = corpus_test("barwnd")
