#!/usr/bin/env python3
"""Host-side syntax check of the corpus fixtures' C/C++ sources.

The fixtures are built on the Windows 2000 VM with MSVC 6, which the host does
not have; but "is this legal C?" does not need it. This script generates a stub
windows.h (type typedefs, a #define for every ALL-CAPS identifier used in the
sources, opaque structs for the types they declare) into a temp dir and runs
clang -fsyntax-only over every tests/<dll>/<name>/ source, skipping the
kernel-mode driver side (files including f2kd.h: they need the DDK).

Real errors fail the check - undeclared identifiers, illegal indirection,
redefinitions, syntax errors, bad calls. Stub noise is filtered out: missing
struct members, implicit function declarations and the int/pointer conversions
they cause, and calls through object-like macros that are really function-like
macros (MAKEINTRESOURCEW and friends are predefined).

Usage: python3 scripts/fixture_syntax.py [CLANG] [FILE]

With FILE (a tests/<group>/<name>/ source), checks just that source; without
it, checks the whole suite.
"""

import pathlib
import re
import shutil
import subprocess
import sys
import tempfile

REPO = pathlib.Path(__file__).resolve().parent.parent
TESTS = REPO / "tests"

# Hand-written part of the stub: the types the sources use as types.
HAND_TYPEDEFS = """
typedef void VOID; typedef char CHAR; typedef int INT; typedef unsigned UNSIGNED;
typedef unsigned char UCHAR; typedef unsigned short USHORT;
typedef long long LONGLONG; typedef unsigned long long ULONGLONG;
typedef int BOOL; typedef unsigned long DWORD; typedef unsigned int UINT; typedef long LONG;
typedef unsigned short WORD; typedef unsigned char BYTE; typedef unsigned long ULONG;
typedef short SHORT; typedef void *HANDLE; typedef void *HWND; typedef void *HMENU;
typedef void *HICON; typedef void *HCURSOR; typedef void *HBRUSH; typedef void *HDC;
typedef void *HFONT; typedef void *HPEN; typedef void *HBITMAP; typedef void *HRGN;
typedef void *HACCEL; typedef void *HINSTANCE; typedef void *HMODULE; typedef void *HHOOK;
typedef void *HTASK; typedef void *HDESK; typedef void *HWINSTA; typedef void *HKL;
typedef void *HIMC; typedef void *HDWP; typedef void *HMONITOR; typedef WORD ATOM;
typedef unsigned short WCHAR; typedef char *LPSTR; typedef const char *LPCSTR;
typedef char *PSTR; typedef DWORD COLORREF; typedef float FLOAT; typedef DWORD LCID;
typedef DWORD LCTYPE; typedef void *PHANDLER_ROUTINE; typedef void *PTOP_LEVEL_EXCEPTION_FILTER;
typedef BYTE *PUCHAR; typedef ULONG *PULONG; typedef CHAR *PCHAR; typedef USHORT *PUSHORT;
typedef WCHAR *LPWSTR; typedef const WCHAR *LPCWSTR; typedef long LPARAM;
typedef unsigned int WPARAM; typedef long LRESULT; typedef void *LPVOID;
typedef const void *LPCVOID; typedef int *LPINT; typedef DWORD *LPDWORD;
typedef char *LPTSTR; typedef const WCHAR *LPCTSTR; typedef void *PVOID;
typedef BYTE *PBYTE; typedef WORD *PWORD; typedef LONG *PLONG; typedef DWORD *PDWORD;
typedef struct { DWORD LowPart; LONG HighPart; } LARGE_INTEGER, *PLARGE_INTEGER;
typedef struct { DWORD LowPart; LONG HighPart; } ULARGE_INTEGER;
"""

# Function-like macros the real windows.h provides (an object-like #define
# would turn MAKEINTRESOURCEW(x) into "123(x)").
MACRO_FUNCS = (
    "#define MAKEINTRESOURCEA(x) ((LPSTR)(DWORD)(WORD)(x))\n"
    "#define MAKEINTRESOURCEW(x) ((LPWSTR)(DWORD)(WORD)(x))\n"
    "#define HIWORD(x) ((WORD)(((DWORD)(x) >> 16) & 0xFFFF))\n"
    "#define LOWORD(x) ((WORD)((DWORD)(x) & 0xFFFF))\n"
    "#define HIBYTE(x) ((BYTE)(((WORD)(x) >> 8) & 0xFF))\n"
    "#define LOBYTE(x) ((BYTE)((WORD)(x) & 0xFF))\n"
    "#define MAKELONG(a, b) ((LONG)(((WORD)(a)) | (((DWORD)((WORD)(b))) << 16)))\n"
    "#define MAKEWPARAM(a, b) ((WPARAM)MAKELONG(a, b))\n"
    "#define MAKELPARAM(a, b) ((LPARAM)MAKELONG(a, b))\n"
    "#define MAKELRESULT(a, b) ((LRESULT)MAKELONG(a, b))\n"
    "#define RGB(r, g, b) ((DWORD)(((BYTE)(r) | ((WORD)((BYTE)(g)) << 8)) | (((DWORD)(BYTE)(b)) << 16)))\n"
    "#define FIELD_OFFSET(t, f) ((DWORD)0)\n"
)

# MSVC-isms the stub neutralizes, and the few functions the shared header and
# the CRT fixtures call (C++ has no implicit declarations, so the stub must
# declare them; C mode would only warn).
HAND_DEFINES = """
#define __declspec(x)
#define __inline inline
#define __stdcall
#define __cdecl
#define __fastcall
#define WINAPI
#define CALLBACK
#define APIENTRY
#define DECLSPEC_IMPORT
#define TRUE 1
#define FALSE 0
#ifndef NULL
#define NULL ((void *)0)
#endif
#define MAX_PATH 260
#define INVALID_HANDLE_VALUE ((HANDLE)(LONG)-1)
#define INVALID_FILE_ATTRIBUTES ((DWORD)-1)
#define INVALID_SET_FILE_POINTER ((DWORD)-1)
#define _vsnprintf vsnprintf
#define _snprintf snprintf
#define _snwprintf swprintf
#define _stricmp strcasecmp
#define _strnicmp strncasecmp
#define EXCEPTION_EXECUTE_HANDLER 1
#define EXCEPTION_CONTINUE_SEARCH 0
#define EXCEPTION_CONTINUE_EXECUTION (-1)
#define CONST const
#define UNALIGNED
#define __unaligned
#define WINBASEAPI
#define WINUSERAPI
#define WINADVAPI
#define WINGDIAPI
#define WINSPOOLAPI
#define DECLSPEC_NORETURN
/* MSVC 6 CRT globals and macros the fixtures use */
extern int __argc; extern char **__argv;
int *__p___argc(void);
char ***__p___argv(void);
extern char *_pgmptr; extern WCHAR *_wpgmptr;
extern int _iob[3];
extern unsigned short _winver, _winmajor, _winminor;
extern unsigned _osver;
extern char **_environ; extern int _fmode; extern int _doserrno;
int towupper(int); int towlower(int);
int iswalpha(int); int iswalnum(int); int iswcntrl(int); int iswdigit(int);
int iswgraph(int); int iswlower(int); int iswprint(int); int iswpunct(int);
int iswspace(int); int iswupper(int); int iswxdigit(int);
HANDLE GetStdHandle(DWORD);
BOOL WriteFile(HANDLE, LPCVOID, DWORD, LPDWORD, void *);
void SetLastError(DWORD);
DWORD GetLastError(void);
char *_itoa(int, char *, int);
WCHAR *_itow(int, WCHAR *, int);
char *_ltoa(long, char *, int);
WCHAR *_ltow(long, WCHAR *, int);
char *_ultoa(unsigned long, char *, int);
WCHAR *_ultow(unsigned long, WCHAR *, int);
int _wtoi(const WCHAR *);
long _wtol(const WCHAR *);
"""

# libc types the glibc headers already define: never make an opaque struct of
# these (the CRT fixtures use FILE *).
LIBC_TYPES = {"FILE"}

# Errors that are stub artifacts, not real: field access on an opaque struct,
# implicit declarations (we declare no functions) and their conversions, and
# calls through an object-like macro.
IGNORE = re.compile(
    r"no member named|int-conversion|incompatible integer to pointer|"
    r"incompatible pointer to integer|incompatible pointer types|incompatible type|"
    r"implicit declaration|called object type|is not a structure or union|"
    r"invalid operands to binary expression|array initializer must be an initializer list|"
    r"is not a pointer; did you mean|variable has incomplete type|"
    r"SEH '__try' is not supported|SEH '__except' is not supported|"
    r"SEH '__finally' is not supported"
)

CAPS = re.compile(r"\b_{0,2}[A-Z][A-Z0-9_]{2,}\b")
# A type used in a declaration or parameter list: "TYPE var;", "const TYPE *var =",
# "fn(TYPE var)", "fn(TYPE *var,". The trailing lookahead keeps the type group
# from backtracking into a longer identifier ("ERROR" out of "ERROR_SUCCESS").
DECL = re.compile(r"\b(?:const\s+)?([A-Z][A-Za-z0-9_]{2,})(?![A-Za-z0-9_])\s*(?:const\s+)?\*?\s*[A-Za-z_][A-Za-z0-9_]*\s*[;,)=\[]")
# A type used in a cast: "(TYPE)expr", "(TYPE *)expr". The lookbehind keeps
# call argument lists (GetStdHandle(STD_OUTPUT_HANDLE)) from matching, the
# lookahead keeps __except (EXCEPTION_EXECUTE_HANDLER) { ... } from matching.
CAST = re.compile(r"(?<![A-Za-z0-9_)\]])\(\s*\*?\s*([A-Z][A-Za-z0-9_]{2,})(?![A-Za-z0-9_])\s*\*?\s*\)(?=\s*[^\s,);{}])")
# Win32 pointer-typedef naming: LP*/LPC* and all-caps *PROC. (A bare "P..."
# prefix is too broad: PAGE_READONLY and friends are macros; a prefixed
# "GWL_WNDPROC" is a macro, not a type.)
PTRTYPE = re.compile(r"\b((?:LP|LPC)[A-Z][A-Za-z0-9_]*|[A-Z]+PROC)\b")
# Parameter list of a function-pointer typedef: every ALL-CAPS token there is
# an unnamed parameter's type (PGENERIC_MAPPING, PFILETIME, LONG *).
FNTYPEDEF_PARAMS = re.compile(r"\)\s*\(([^()]*)\)\s*;")
# enum bodies declare their own constants; scanning them as macros would
# clobber the identifiers.
ENUM = re.compile(r"\benum\s*(?:[A-Za-z_]\w*)?\s*\{[^}]*\}", re.S)
STRINGS = re.compile(r'"(?:[^"\\\n]|\\.)*"|\'(?:[^\'\\\n]|\\.)*\'')
COMMENTS = re.compile(r"//[^\n]*|/\*.*?\*/", re.S)


def code_only(text):
    """The source with comments and string/char literals removed, so the
    scans below never match inside them."""
    return COMMENTS.sub(" ", STRINGS.sub('""', text))


MACRO_FUNC_NAMES = re.findall(r"#define\s+(\w+)\s*\(", MACRO_FUNCS)


def scan_code(text):
    """code_only, with the arguments of the stub's function-like macros
    (FIELD_OFFSET(T, field) and friends) blanked too: a member name there is
    not an identifier use."""
    code = code_only(text)
    for name in MACRO_FUNC_NAMES:
        prev = None
        while prev != code:
            prev = code
            code = re.sub(r"\b%s\s*\([^()]*\)" % re.escape(name), " ", code)
    return code


def sources():
    """Every fixture source, skipping the kernel-mode driver side (f2kd.h)."""
    for pattern in ("*/*/*.c", "*/*/*.cpp"):
        for path in sorted(TESTS.glob(pattern)):
            text = path.read_text(encoding="latin-1")
            if "f2kd.h" in text:
                continue
            yield path, text


# The shared header is part of every fixture's compilation, so its constants
# belong in the stub too.
HEADER_TEXT = (TESTS / "common" / "f2kt.h").read_text(encoding="latin-1")


def make_stub(dirpath, texts):
    # every name HAND_TYPEDEFS typedefs (BOOL ... PLARGE_INTEGER)
    c_type_words = {"typedef", "struct", "union", "int", "char", "void", "long", "short",
                    "unsigned", "signed", "float", "double", "const"}
    hand = set()
    for stmt in HAND_TYPEDEFS.split(";"):
        hand |= {w for w in re.findall(r"[A-Za-z_]\w*", stmt) if w not in c_type_words}
    hand |= set(re.findall(r"#define\s+(\w+)", HAND_DEFINES + MACRO_FUNCS))
    hand |= set(re.findall(r"\b(\w+)\s*\(", HAND_DEFINES))  # the stub's function decls
    hand |= LIBC_TYPES
    # what the eh.h/typeinfo.h stubs declare
    hand |= set(re.findall(r"#define\s+(\w+)", HEADER_TEXT))  # f2kt.h's own macros
    hand |= {"AbnormalTermination", "RaiseException", "terminate_function",
             "unexpected_function", "set_terminate", "set_unexpected", "terminate",
             "unexpected", "_exit", "type_info", "bad_typeid"}
    structs = set()
    ptrs = set()
    codes = []
    source_typedefs = set()
    for path_text in texts:
        text, owned = path_text if isinstance(path_text, tuple) else (path_text, set())
        code = scan_code(text)
        codes.append((code, owned))
        # names a fixture typedefs itself: the stub must not re-typedef them
        for stmt in re.findall(r"\btypedef\b[^;]*?\}\s*([A-Za-z_]\w*)\s*;", code):
            source_typedefs.add(stmt)
        for stmt in re.findall(r"\btypedef\b[^;{}]*;", code):
            fnptr = re.search(r"\(\s*(?:[A-Za-z_]\w*\s+)?\*\s*([A-Za-z_]\w*)\s*\)", stmt)
            if fnptr:
                source_typedefs.add(fnptr.group(1))
            else:
                tail = re.findall(r"[A-Za-z_]\w*", stmt)
                if tail:
                    source_typedefs.add(tail[-1])
    skip = hand | source_typedefs
    for code, owned in codes:
        for name in CAST.findall(code) + PTRTYPE.findall(code):
            if name in skip or name in owned:
                continue
            ptrs.add(name)  # a pointer type: a cast target or an LP*/PROC name
        for stmt in re.findall(r"\btypedef\b[^;{}]*;", code):
            ret = re.match(r"\s*typedef\s+([A-Z][A-Za-z0-9_]{2,})(?![A-Za-z0-9_])", stmt)
            if ret and ret.group(1) not in skip and ret.group(1) not in owned:
                ptrs.add(ret.group(1))  # a function-pointer typedef's return type
            for params in FNTYPEDEF_PARAMS.findall(stmt):
                for tok in CAPS.findall(params):
                    if tok not in skip and tok not in owned:
                        ptrs.add(tok)  # an unnamed parameter's type
    for code, owned in codes:
        for name in DECL.findall(code):
            if name in skip or name in ptrs or name in owned:
                continue
            structs.add(name)
    # enum bodies declare their own constants: those must not become macros
    enum_consts = set()
    caps = set()
    for code, owned in codes:
        for body in ENUM.findall(code):
            enum_consts |= set(CAPS.findall(body))
        caps |= set(CAPS.findall(code))
    caps -= enum_consts | skip
    # ALL-CAPS names the sources declare as variables ("WCHAR W_WINSTA0[]"):
    # not macros either
    not_decl_kw0 = {"case", "return", "sizeof", "if", "while", "for", "switch", "new",
                    "goto", "else", "do", "break", "continue", "delete", "throw", "define"}
    for code, owned in codes:
        for prev, name in re.findall(r"\b([A-Za-z_]+)\s*\**\s*([A-Z][A-Z0-9_]{2,})\s*(?=[;,=\[)])", code):
            if prev.lower() not in not_decl_kw0:
                caps.discard(name)
    # CamelCase names used as values but declared nowhere (Win32 enum constants
    # like TokenPrivileges, which the real windows.h declares): macro them out.
    camel_defs = set()
    camel = set()
    all_owned = set()
    # member accesses (x.Name, p->Name) declare nothing: blank the member name
    memberless = []
    for code, owned in codes:
        ml = re.sub(r"(?:->|\.)\s*[A-Za-z_]\w*", " ", code)
        prev = None
        while prev != ml:
            prev = ml
            ml = re.sub(r"\b(?:struct|union|enum)\s*(?:[A-Za-z_]\w*)?\s*\{[^{}]*\}", " ", ml)
        memberless.append(ml)
        all_owned |= owned
    for code in memberless:
        camel |= set(re.findall(r"\b([A-Z][a-z][A-Za-z0-9_]*)\b", code))
        camel |= set(re.findall(r"\b([A-Z][A-Z0-9_]*_[a-z]\w*)\b", code))  # CONTEXT_i386
    # identifiers declared as variables, fields or parameters ("TYPE name;"):
    # the preceding word must not be a control keyword ("case TokenUser:" is a
    # constant use, not a declaration)
    not_decl_kw = {"case", "return", "sizeof", "if", "while", "for", "switch", "new",
                   "goto", "else", "do", "break", "continue", "delete", "throw"}
    declared = set()
    for code in memberless:
        for prev, name in re.findall(r"\b([A-Za-z_]+)\s*\**\s*([A-Za-z_]\w*)\s*(?=[;,=\[)])", code):
            if prev.lower() not in not_decl_kw:
                declared.add(name)
    for name in sorted(camel):
        if name in skip or name in enum_consts or name in structs or name in ptrs or name in all_owned:
            continue
        if name in declared:
            continue
        # a function defined in one of the sources is not a windows constant
        if any(re.search(r"(?m)^[A-Za-z_][\w\s\*]*\b%s\s*\(" % re.escape(name), code) for code, _ in codes):
            continue
        if not any(re.search(r"\b%s\b(?!\s*\()" % re.escape(name), code) for code in memberless):
            continue  # call-only: implicit declaration (C) or the C++ prelude
        camel_defs.add(name)
    out = ["#ifndef F2K_STUB_WINDOWS_H", "#define F2K_STUB_WINDOWS_H", HAND_TYPEDEFS, HAND_DEFINES, MACRO_FUNCS]
    for name in sorted(structs):
        out.append("typedef struct { char _pad[2048]; } %s;" % name)
    for name in sorted(ptrs):
        out.append("typedef void *%s;" % name)
    n = 1000
    for name in sorted(caps):
        if name in structs or name in ptrs or name == "F2K_STUB_WINDOWS_H":
            continue
        out.append("#ifndef %s\n#define %s %d\n#endif" % (name, name, n))
        n += 1
    if camel_defs:
        out.append("enum { %s };" % ", ".join("%s = 0" % n for n in sorted(camel_defs)))
    out.append("#endif")
    (dirpath / "windows.h").write_text("\n".join(out) + "\n", encoding="latin-1")
    (dirpath / "eh.h").write_text(
        "#ifdef __cplusplus\n"
        "/* MSVC 6 C++ runtime internals the cxxeh fixture pokes at */\n"
        "class AbnormalTermination {};\n"
        "class unexpected {};\n"
        "void RaiseException(unsigned long, unsigned long, unsigned long, const void *);\n"
        "void _exit(int);\n"
        "typedef void (*terminate_function)();\n"
        "typedef void (*unexpected_function)();\n"
        "terminate_function set_terminate(terminate_function);\n"
        "unexpected_function set_unexpected(unexpected_function);\n"
        "void terminate();\n"
        "void unexpected();\n"
        "#endif\n"
    )
    (dirpath / "typeinfo.h").write_text(
        "#include <typeinfo>\n"
        "#ifdef __cplusplus\n"
        "/* MSVC 6 exposes type_info at global scope; libstdc++ only has\n"
        "   std::type_info, so alias it and shim raw_name() (MSVC-only) to\n"
        "   name() for the syntax check. */\n"
        "using std::type_info;\n"
        "using std::bad_typeid;\n"
        "#define raw_name() name()\n"
        "#endif\n"
    )
    # CRT headers the fixtures include besides the stub: empty, the functions
    # they declare are implicit-decl noise in C mode
    for hdr in ("io.h", "conio.h", "process.h", "direct.h", "tlhelp32.h"):
        (dirpath / hdr).write_text("/* stubbed empty */\n")
    # winver.h declares the version APIs; a fixture taking one's address as a
    # value (a static import kept by the linker) is not implicit-decl noise
    (dirpath / "winver.h").write_text(
        "#include <windows.h>\n"
        "DWORD GetFileVersionInfoSizeA(LPCSTR, LPDWORD);\n"
        "DWORD GetFileVersionInfoSizeW(LPCWSTR, LPDWORD);\n"
    )


def check(clang, stub, path):
    std = "c++98" if path.suffix == ".cpp" else "c89"
    cmd = [
        clang, "-fsyntax-only", "-std=" + std, "-fms-extensions",
        "-ferror-limit=0",
        "-Wno-implicit-function-declaration", "-Wno-implicit-int",
        "-I", str(stub), "-I", str(TESTS / "common"), "-I", str(path.parent),
        str(path),
    ]
    proc = subprocess.run(cmd, capture_output=True, text=True)
    bad = []
    for line in proc.stderr.splitlines():
        if "error:" in line and not IGNORE.search(line):
            bad.append(line.strip())
    return bad


CPP_KEYWORDS = {
    "if", "for", "while", "switch", "return", "sizeof", "catch", "throw", "new",
    "delete", "else", "do", "case", "typedef", "struct", "class", "union", "enum",
    "static", "const", "void", "int", "char", "long", "short", "unsigned", "signed",
    "float", "double", "bool", "true", "false", "this", "operator", "template",
    "namespace", "using", "try", "public", "private", "protected", "virtual",
    "typename", "explicit", "friend", "inline", "extern", "mutable", "register",
    "volatile", "goto", "break", "continue", "default", "asm",
}

# Names the stub or the shared header already declare.
DECLARED = set(re.findall(r"\b([A-Za-z_][A-Za-z0-9_]*)\s*\(", HAND_DEFINES)) | set(
    re.findall(r"^static\s+[\w\s\*]+?\b([a-z_][A-Za-z0-9_]*)\s*\(", HEADER_TEXT, re.M)
) | {"RaiseException", "AbnormalTermination", "type_info", "bad_typeid"}


def cpp_prelude(text):
    """For a C++ source: shim every name that is only ever used as a call and is
    declared nowhere (C++ has no implicit declarations). A function-like macro
    avoids clashing with libc declarations."""
    code = code_only(text)
    defined = set(re.findall(r"(?m)^[A-Za-z_][\w\s\*]*?\b([a-z_][A-Za-z0-9_]*)\s*\(", code))
    # only CamelCase names: Win32 APIs are CamelCase, libc functions are
    # lowercase and already declared by the system headers (shimming them
    # would poison those headers)
    names = set(re.findall(r"\b([A-Z][a-z][A-Za-z0-9_]*)\s*\(", code))
    out = []
    for name in sorted(names):
        if name in CPP_KEYWORDS or name in DECLARED or name in defined:
            continue
        # only shim names used exclusively as calls (a function-pointer variable
        # is also named without a call, and is declared in the file already)
        uses = re.findall(r"\b%s\b(?!\s*\()" % re.escape(name), code)
        if uses:
            continue
        out.append("#define %s(...) ((long)0)" % name)
    return "\n".join(out) + "\n"


def check(clang, stub, path, extra_include=None):
    std = "c++98" if path.suffix == ".cpp" else "c89"
    cmd = [
        clang, "-fsyntax-only", "-std=" + std, "-fms-extensions",
        "-ferror-limit=0",
        "-Wno-implicit-function-declaration", "-Wno-implicit-int",
        "-I", str(stub), "-I", str(TESTS / "common"), "-I", str(path.parent),
    ]
    if extra_include:
        cmd += ["-include", str(extra_include)]
    cmd.append(str(path))
    proc = subprocess.run(cmd, capture_output=True, text=True)
    bad = []
    for line in proc.stderr.splitlines():
        if "error:" in line and not IGNORE.search(line):
            bad.append(line.strip())
    return bad


def main():
    args = sys.argv[1:]
    clang = args[0] if args and not args[0].endswith((".c", ".cpp")) else (
        shutil.which("clang") or "clang")
    file_arg = next((a for a in args if a.endswith((".c", ".cpp"))), None)
    if file_arg:
        path = pathlib.Path(file_arg)
        if not path.is_file():
            print("fixture-syntax: no such source: %s" % file_arg)
            return 1
        text = path.read_text(encoding="latin-1")
        if "f2kd.h" in text:
            print("fixture-syntax: kernel-mode driver source, skipped: %s" % file_arg)
            return 0
        srcs = [(path, text)]
    else:
        srcs = list(sources())
    if not srcs:
        print("fixture-syntax: no sources found")
        return 1
    with tempfile.TemporaryDirectory(prefix="f2k-cstub-") as tmp:
        stub = pathlib.Path(tmp)
        # per-file owned class/struct names (a C++ fixture's own classes must
        # not become stub typedefs)
        owned = {}
        for path, text in srcs:
            code = code_only(text)
            owned[path] = set(re.findall(r"\b(?:class|struct)\s+([A-Za-z_]\w*)", code))
        make_stub(stub, [(HEADER_TEXT, set())] + [(text, owned[path]) for path, text in srcs])
        failures = 0
        for path, text in srcs:
            prelude = None
            if path.suffix == ".cpp":
                prelude = stub / (path.stem + ".prelude.h")
                prelude.write_text(cpp_prelude(text), encoding="latin-1")
            bad = check(clang, stub, path, prelude)
            if bad:
                failures += 1
                print("FAIL %s" % path.relative_to(REPO))
                for line in bad[:10]:
                    print("  " + line)
        print("fixture-syntax: %d sources, %d failed (%s)" % (len(srcs), failures, clang))
        return 1 if failures else 0


if __name__ == "__main__":
    sys.exit(main())
