"""scripts/catalogue_exports.py's TOML strings: whatever a note holds (a quotation mark, a backslash,
a control character, a character past the BMP), the string it writes is valid TOML and reads back
as the text."""

import importlib.util
import tomllib

import f2kboot

SCRIPT = f2kboot.REPO_ROOT / "scripts" / "catalogue_exports.py"


def catalogue_exports():
    spec = importlib.util.spec_from_file_location("catalogue_exports", SCRIPT)
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


def test_toml_strings_read_back_as_their_text():
    """Each text, written as a note's value, parses and reads back unchanged."""
    module = catalogue_exports()
    texts = [
        "forwarded to NTDLL.RtlAllocateHeap",
        'a "quoted" name',
        "a back\\slash",
        "two\nlines",
        "tab\there, carriage\rreturn",
        "".join(chr(code) for code in range(0x20)) + "\x7f",
        "café \U0001F600",
        "",
    ]
    for text in texts:
        assert tomllib.loads(f"note = {module.toml_string(text)}\n") == {"note": text}, repr(text)


SOURCE = "ntoskrnl.exe 5.0.2195.6717"


def test_catalogued_record_takes_the_table_s_ordinal_after_its_name_line():
    """A record without an impl gets the dump's ordinal right after its name line, before its
    other keys."""
    module = catalogue_exports()
    text = ('[[export]]\nname = "ExAllocatePool"\n\n'
            '[[export]]\nname = "KeQuerySystemTime"\nnote = "a note"\n')
    table = {"ExAllocatePool": (12, None, False), "KeQuerySystemTime": (34, None, False)}
    folded = module.fold(text, tomllib.loads(text), SOURCE, table)
    assert folded == ('[[export]]\nname = "ExAllocatePool"\nordinal = 12\n\n'
                      '[[export]]\nname = "KeQuerySystemTime"\nordinal = 34\nnote = "a note"\n')


def test_implemented_record_keeps_its_ordinal_after_the_impl_line():
    """The implemented records' ordinals stay where they were: after the impl line."""
    module = catalogue_exports()
    text = '[[export]]\nname = "KeBugCheckEx"\nimpl = { native = "KeBugCheckEx" }\n'
    table = {"KeBugCheckEx": (56, None, False)}
    folded = module.fold(text, tomllib.loads(text), SOURCE, table)
    assert folded == ('[[export]]\nname = "KeBugCheckEx"\nimpl = { native = "KeBugCheckEx" }\n'
                      'ordinal = 56\n')


def test_catalogued_record_the_table_lacks_is_a_problem():
    """A catalogued record the platform does not export is a hard disagreement too: the record
    sits in the wrong module or misspells the export, and the fold refuses to run over it."""
    module = catalogue_exports()
    spec = {"export": [{"name": "ZwProtectVirtualMemory"}]}
    assert module.check("ntoskrnl", spec, {}) == \
        ["ntoskrnl.ZwProtectVirtualMemory: not in the dump's table"]


def test_implemented_record_the_table_lacks_is_a_problem():
    """An implemented export the platform does not export is still a hard disagreement."""
    module = catalogue_exports()
    spec = {"export": [{"name": "KeBugCheckEx", "impl": {"native": "KeBugCheckEx"}}]}
    assert module.check("ntoskrnl", spec, {}) == \
        ["ntoskrnl.KeBugCheckEx: not in the dump's table"]
