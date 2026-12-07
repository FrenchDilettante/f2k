/*
 * math - msvcrt.dll's floating-point functions that a calculator
 * calls and F2K's msvcrt has not implemented: the trigonometric and
 * hyperbolic functions, pow, sqrt, exp, log, log10, fmod, _hypot,
 * ldexp and frexp, the classifiers _isnan, _finite, _fpclass,
 * _copysign and _chgsign, and the double-to-string _ecvt, _fcvt and
 * _gcvt.
 *
 * Every one is reached through GetProcAddress on msvcrt.dll, so the
 * program still loads where the DLL lacks the export and prints "no
 * export" for it: on F2K each block fails until the export lands.
 *
 * Deterministic inputs only: doubles print as %g and as their bits,
 * so a sign, an infinity or a NaN's payload shape is pinned exactly.
 * Besides the functions under test, the program calls only exports
 * F2K's msvcrt already has (sprintf, _errno) and kernel32's
 * GetModuleHandleA and GetProcAddress. It creates no file.
 *
 * Sections (run all with no argument, or one by name):
 *
 *   trig     sin, cos, tan, atan and atan2 over 0 and 1, sinh, cosh
 *            and tanh over 1, each as %g and its bits, with errno
 *   power    pow(2,10), pow(2,-1), pow(0,0), sqrt(2), sqrt(0), exp(1),
 *            log(e), log10(100), fmod(5.3, 2), _hypot(3, 4), ldexp(1.5,
 *            3), frexp(12.0) (the mantissa and the exponent)
 *   classify _isnan of a NaN and of 1.0, _finite of 1.0, an infinity
 *            and a NaN, _fpclass of 1.0, an infinity and a NaN,
 *            _copysign(1.0, -1.0) and _chgsign(1.0, 1.0) as bits
 *   cvt      _ecvt(123.456, 5), _fcvt(123.456, 2) and _gcvt(123.456,
 *            5) (the string, the decimal point, the sign), _ecvt of a
 *            negative and of 0.5
 *
 * Build (real Windows 2000 machine, MSVC 6; tests\build.bat math):
 *   cl /nologo /MD /I .. /DF2KT_SOURCE_CRC=0x%F2KT_CRC% math.c
 */

#include "../common/f2kt.h"
#include <stdlib.h>
#include <errno.h>

typedef union {
    double d;
    unsigned long w[2];
} bits_t;

static double from_bits(unsigned long high, unsigned long low)
{
    bits_t b;

    b.w[0] = low;
    b.w[1] = high;
    return b.d;
}

/* A double as printed: %g, then its bits. */
static const char *dbl(double d)
{
    static char bufs[4][64];
    static int next;
    char *b = bufs[next++ & 3];
    bits_t u;

    u.d = d;
    sprintf(b, "%g [%08lX%08lX]", d, u.w[1], u.w[0]);
    return b;
}

/* An msvcrt.dll export's address, or NULL. */
static FARPROC crt_export(const char *name)
{
    HMODULE crt = GetModuleHandleA("msvcrt.dll");

    if (crt == NULL) {
        return NULL;
    }
    return GetProcAddress(crt, name);
}

typedef double (__cdecl *d1_fn)(double x);
typedef double (__cdecl *d2_fn)(double x, double y);
typedef double (__cdecl *dfrexp_fn)(double x, int *exp);
typedef double (__cdecl *dldexp_fn)(double x, int exp);
typedef int (__cdecl *classify_fn)(double x);
typedef char *(__cdecl *cvt_fn)(double value, int count, int *dec, int *sign);
typedef char *(__cdecl *gcvt_fn)(double value, int count, char *buf);

/* One single-argument function over `x`: %g, its bits, errno. */
static void show_d1(const char *name, d1_fn f, double x)
{
    double r;
    int e;

    if (f == NULL) {
        line("%s: no export", name);
        return;
    }
    errno = 0;
    r = f(x);
    e = errno;
    line("%s(%s): %s errno %d", name, dbl(x), dbl(r), e);
}

/* --- trig ---------------------------------------------------------- */

static void sec_trig(void)
{
    d1_fn p_sin = (d1_fn)crt_export("sin");
    d1_fn p_cos = (d1_fn)crt_export("cos");
    d1_fn p_tan = (d1_fn)crt_export("tan");
    d1_fn p_atan = (d1_fn)crt_export("atan");
    d2_fn p_atan2 = (d2_fn)crt_export("atan2");
    d1_fn p_sinh = (d1_fn)crt_export("sinh");
    d1_fn p_cosh = (d1_fn)crt_export("cosh");
    d1_fn p_tanh = (d1_fn)crt_export("tanh");
    double r;
    int e;

    line("msvcrt exports sin %s, cos %s, tan %s, atan %s, atan2 %s, sinh %s, cosh %s, tanh %s",
         yesno(p_sin != NULL), yesno(p_cos != NULL), yesno(p_tan != NULL), yesno(p_atan != NULL),
         yesno(p_atan2 != NULL), yesno(p_sinh != NULL), yesno(p_cosh != NULL), yesno(p_tanh != NULL));
    show_d1("sin", p_sin, 0.0);
    show_d1("sin", p_sin, 1.0);
    show_d1("cos", p_cos, 0.0);
    show_d1("cos", p_cos, 1.0);
    show_d1("tan", p_tan, 1.0);
    show_d1("atan", p_atan, 1.0);
    show_d1("sinh", p_sinh, 1.0);
    show_d1("cosh", p_cosh, 1.0);
    show_d1("tanh", p_tanh, 1.0);
    if (p_atan2 != NULL) {
        errno = 0;
        r = p_atan2(1.0, 1.0);
        e = errno;
        line("atan2(1, 1): %s errno %d", dbl(r), e);
        errno = 0;
        r = p_atan2(0.0, -1.0);
        e = errno;
        line("atan2(0, -1): %s errno %d", dbl(r), e);
    } else {
        line("atan2: no export");
    }
}

/* --- power --------------------------------------------------------- */

static void sec_power(void)
{
    d2_fn p_pow = (d2_fn)crt_export("pow");
    d2_fn p_fmod = (d2_fn)crt_export("fmod");
    d2_fn p_hypot = (d2_fn)crt_export("_hypot");
    d1_fn p_sqrt = (d1_fn)crt_export("sqrt");
    d1_fn p_exp = (d1_fn)crt_export("exp");
    d1_fn p_log = (d1_fn)crt_export("log");
    d1_fn p_log10 = (d1_fn)crt_export("log10");
    dldexp_fn p_ldexp = (dldexp_fn)crt_export("ldexp");
    dfrexp_fn p_frexp = (dfrexp_fn)crt_export("frexp");
    double r;
    int e;
    int ex;

    line("msvcrt exports pow %s, sqrt %s, exp %s, log %s, log10 %s, fmod %s, _hypot %s, ldexp %s, frexp %s",
         yesno(p_pow != NULL), yesno(p_sqrt != NULL), yesno(p_exp != NULL), yesno(p_log != NULL),
         yesno(p_log10 != NULL), yesno(p_fmod != NULL), yesno(p_hypot != NULL), yesno(p_ldexp != NULL),
         yesno(p_frexp != NULL));
    if (p_pow != NULL) {
        errno = 0;
        r = p_pow(2.0, 10.0);
        e = errno;
        line("pow(2, 10): %s errno %d", dbl(r), e);
        errno = 0;
        r = p_pow(2.0, -1.0);
        e = errno;
        line("pow(2, -1): %s errno %d", dbl(r), e);
        errno = 0;
        r = p_pow(0.0, 0.0);
        e = errno;
        line("pow(0, 0): %s errno %d", dbl(r), e);
    }
    show_d1("sqrt", p_sqrt, 2.0);
    show_d1("sqrt", p_sqrt, 0.0);
    show_d1("sqrt", p_sqrt, -1.0);
    show_d1("exp", p_exp, 1.0);
    show_d1("log", p_log, 2.718281828459045);
    show_d1("log10", p_log10, 100.0);
    if (p_fmod != NULL) {
        errno = 0;
        r = p_fmod(5.3, 2.0);
        e = errno;
        line("fmod(5.3, 2): %s errno %d", dbl(r), e);
    }
    if (p_hypot != NULL) {
        errno = 0;
        r = p_hypot(3.0, 4.0);
        e = errno;
        line("_hypot(3, 4): %s errno %d", dbl(r), e);
    }
    if (p_ldexp != NULL) {
        errno = 0;
        r = p_ldexp(1.5, 3);
        e = errno;
        line("ldexp(1.5, 3): %s errno %d", dbl(r), e);
    }
    if (p_frexp != NULL) {
        ex = 0;
        errno = 0;
        r = p_frexp(12.0, &ex);
        e = errno;
        line("frexp(12.0): %s, exponent %d, errno %d", dbl(r), ex, e);
    }
}

/* --- classify ------------------------------------------------------ */

static void sec_classify(void)
{
    classify_fn p_isnan = (classify_fn)crt_export("_isnan");
    classify_fn p_finite = (classify_fn)crt_export("_finite");
    classify_fn p_fpclass = (classify_fn)crt_export("_fpclass");
    d2_fn p_copysign = (d2_fn)crt_export("_copysign");
    d2_fn p_chgsign = (d2_fn)crt_export("_chgsign");

    line("msvcrt exports _isnan %s, _finite %s, _fpclass %s, _copysign %s, _chgsign %s",
         yesno(p_isnan != NULL), yesno(p_finite != NULL), yesno(p_fpclass != NULL),
         yesno(p_copysign != NULL), yesno(p_chgsign != NULL));
    if (p_isnan != NULL) {
        line("_isnan(a NaN): %d, _isnan(1.0): %d", p_isnan(from_bits(0x7FF80000ul, 0)), p_isnan(1.0));
    }
    if (p_finite != NULL) {
        line("_finite(1.0): %d, _finite(inf): %d, _finite(NaN): %d", p_finite(1.0),
             p_finite(from_bits(0x7FF00000ul, 0)), p_finite(from_bits(0x7FF80000ul, 0)));
    }
    if (p_fpclass != NULL) {
        line("_fpclass(1.0): %d, _fpclass(inf): %d, _fpclass(NaN): %d", p_fpclass(1.0),
             p_fpclass(from_bits(0x7FF00000ul, 0)), p_fpclass(from_bits(0x7FF80000ul, 0)));
    }
    if (p_copysign != NULL) {
        line("_copysign(1.0, -1.0): %s", dbl(p_copysign(1.0, -1.0)));
    }
    if (p_chgsign != NULL) {
        line("_chgsign(1.0, 1.0): %s", dbl(p_chgsign(1.0, 1.0)));
    }
}

/* --- cvt ----------------------------------------------------------- */

static void show_cvt(const char *name, cvt_fn f, double v, int count)
{
    int dec = -1;
    int sgn = -1;
    char *r;

    if (f == NULL) {
        line("%s: no export", name);
        return;
    }
    r = f(v, count, &dec, &sgn);
    line("%s(%s, %d): [%s] dec %d sign %d", name, dbl(v), count, r == NULL ? "NULL" : r, dec, sgn);
}

static void sec_cvt(void)
{
    cvt_fn p_ecvt = (cvt_fn)crt_export("_ecvt");
    cvt_fn p_fcvt = (cvt_fn)crt_export("_fcvt");
    gcvt_fn p_gcvt = (gcvt_fn)crt_export("_gcvt");
    char buf[64];
    char *r;

    line("msvcrt exports _ecvt %s, _fcvt %s, _gcvt %s", yesno(p_ecvt != NULL), yesno(p_fcvt != NULL),
         yesno(p_gcvt != NULL));
    show_cvt("_ecvt", p_ecvt, 123.456, 5);
    show_cvt("_ecvt", p_ecvt, -123.456, 5);
    show_cvt("_ecvt", p_ecvt, 0.5, 3);
    show_cvt("_fcvt", p_fcvt, 123.456, 2);
    show_cvt("_fcvt", p_fcvt, -0.25, 4);
    if (p_gcvt != NULL) {
        r = p_gcvt(123.456, 5, buf);
        line("_gcvt(123.456, 5): [%s] returned the buffer %s", r == NULL ? "NULL" : r, yesno(r == buf));
        r = p_gcvt(-0.00025, 3, buf);
        line("_gcvt(-0.00025, 3): [%s] returned the buffer %s", r == NULL ? "NULL" : r, yesno(r == buf));
    }
}

static const section_t sections[] = {
    { "trig", sec_trig, F2KT_ALWAYS },
    { "power", sec_power, F2KT_ALWAYS },
    { "classify", sec_classify, F2KT_ALWAYS },
    { "cvt", sec_cvt, F2KT_ALWAYS },
    { NULL, NULL, 0 }
};

int main(int argc, char **argv)
{
    return run_sections("math", sections, argc, argv);
}
