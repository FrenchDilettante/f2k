/*
 * lowio - msvcrt.dll's descriptor-level file and directory calls
 * that F2K's msvcrt has not implemented: _chdir, _getcwd, _mkdir,
 * _rmdir, _access and _unlink, and _creat, _sopen, _lseek, _commit,
 * _eof, _filelength, _locking, _chmod, _stat and _umask.
 *
 * Every one is reached through GetProcAddress on msvcrt.dll, so the
 * program still loads where the DLL lacks the export and prints "no
 * export" for it: on F2K each block fails until the export lands.
 *
 * Works inside SCRATCH, a directory next to the program's image, which
 * the path section creates and removes. Deterministic inputs only.
 * Besides the functions under test, the program calls only exports
 * F2K's msvcrt already has (_open, _write, _read, _close, _setmode,
 * _stricmp, sprintf) and kernel32's GetModuleHandleA, GetProcAddress,
 * GetModuleFileNameA, CreateDirectoryA, DeleteFileA and
 * SetFileAttributesA.
 *
 * Sections (run all with no argument, or one by name):
 *
 *   path     _mkdir of SCRATCH\sub, _chdir into it, _getcwd (its tail
 *            against _stricmp), _chdir back, _access of a present and
 *            an absent file, _unlink of a file (twice), _rmdir
 *   file     _creat of a SCRATCH file, _write and _commit, _filelength,
 *            _lseek to each origin, _read to the end and _eof,
 *            _locking a range, _chmod, _stat's size, _umask's previous
 *            value, _sopen of the same file
 *
 * Build (real Windows 2000 machine, MSVC 6; tests\build.bat lowio):
 *   cl /nologo /MD /I .. /DF2KT_SOURCE_CRC=0x%F2KT_CRC% lowio.c
 */

#include "../common/f2kt.h"
#include <stdlib.h>
#include <string.h>
#include <errno.h>
#include <io.h>
#include <fcntl.h>
#include <sys/types.h>
#include <sys/stat.h>

/* locking()'s modes, as MSVC 6's io.h names them, and _sopen's sharing
   modes, as its share.h names them. */
#ifndef _LK_LOCK
#define _LK_LOCK 0
#define _LK_RLCK 1
#define _LK_NBLCK 2
#define _LK_NBRLCK 3
#define _LK_UNLCK 4
#endif
#ifndef _SH_DENYNO
#define _SH_DENYNO 0x40
#endif

static char base[MAX_PATH];         /* SCRATCH\ under the image's directory */

/* An msvcrt.dll export's address, or NULL. */
static FARPROC crt_export(const char *name)
{
    HMODULE crt = GetModuleHandleA("msvcrt.dll");

    if (crt == NULL) {
        return NULL;
    }
    return GetProcAddress(crt, name);
}

static const char *at(const char *rel)
{
    static char bufs[4][2 * MAX_PATH];
    static int next;
    char *b = bufs[next++ & 3];

    sprintf(b, "%s%s", base, rel);
    return b;
}

/* SCRATCH's path in base, creating it if need be. */
static void scratch(void)
{
    char *p;
    char *q;

    GetModuleFileNameA(NULL, base, sizeof base);
    p = NULL;
    for (q = base; *q != 0; q++) {
        if (*q == '\\') {
            p = q;
        }
    }
    p = p != NULL ? p + 1 : base;
    sprintf(p, "SCRATCH");
    CreateDirectoryA(base, NULL);
    sprintf(p, "SCRATCH\\");
}

/* --- path ---------------------------------------------------------- */

typedef int (__cdecl *chdir_fn)(const char *path);
typedef char *(__cdecl *getcwd_fn)(char *buf, int size);
typedef int (__cdecl *mkdir_fn)(const char *path);
typedef int (__cdecl *rmdir_fn)(const char *path);
typedef int (__cdecl *access_fn)(const char *path, int mode);
typedef int (__cdecl *unlink_fn)(const char *path);

static void sec_path(void)
{
    chdir_fn p_chdir = (chdir_fn)crt_export("_chdir");
    getcwd_fn p_getcwd = (getcwd_fn)crt_export("_getcwd");
    mkdir_fn p_mkdir = (mkdir_fn)crt_export("_mkdir");
    rmdir_fn p_rmdir = (rmdir_fn)crt_export("_rmdir");
    access_fn p_access = (access_fn)crt_export("_access");
    unlink_fn p_unlink = (unlink_fn)crt_export("_unlink");
    char buf[MAX_PATH];
    char tail[16];
    int r;
    int e;
    int i;

    line("msvcrt exports _chdir %s, _getcwd %s, _mkdir %s, _rmdir %s, _access %s, _unlink %s",
         yesno(p_chdir != NULL), yesno(p_getcwd != NULL), yesno(p_mkdir != NULL), yesno(p_rmdir != NULL),
         yesno(p_access != NULL), yesno(p_unlink != NULL));
    scratch();
    if (p_mkdir != NULL) {
        errno = 0;
        r = p_mkdir(at("sub"));
        e = errno;
        line("_mkdir(SCRATCH\\sub): %d errno %d", r, e);
    }
    if (p_chdir != NULL && p_getcwd != NULL) {
        int len;

        errno = 0;
        r = p_chdir(at("sub"));
        e = errno;
        buf[0] = 0;
        p_getcwd(buf, sizeof buf);
        len = (int)strlen(buf);
        if (len >= 4) {
            for (i = 0; i < 4; i++) {
                tail[i] = buf[len - 4 + i];
            }
        } else {
            for (i = 0; i < len; i++) {
                tail[i] = buf[i];
            }
        }
        tail[i] = 0;
        line("_chdir(SCRATCH\\sub): %d errno %d; _getcwd's tail \"%s\" is \"SUB\" case-insensitively: %s", r,
             e, tail, yesno(_stricmp(tail, "SUB") == 0));
        errno = 0;
        r = p_chdir(at(".."));
        e = errno;
        line("_chdir(SCRATCH\\..): %d errno %d", r, e);
    }
    if (p_access != NULL) {
        errno = 0;
        r = p_access(at("..\\lowio.exe"), 0);
        e = errno;
        line("_access(the program's own image, 0): %d errno %d", r, e);
        errno = 0;
        r = p_access(at("absent.xyz"), 0);
        e = errno;
        line("_access(SCRATCH\\absent.xyz, 0): %d errno %d", r, e);
    }
    if (p_unlink != NULL) {
        int fd = _open(at("gone.txt"), _O_CREAT | _O_WRONLY | _O_BINARY, _S_IWRITE);

        if (fd != -1) {
            _close(fd);
        }
        errno = 0;
        r = p_unlink(at("gone.txt"));
        e = errno;
        line("_unlink(SCRATCH\\gone.txt): %d errno %d", r, e);
        errno = 0;
        r = p_unlink(at("gone.txt"));
        e = errno;
        line("_unlink of it again: %d errno %d", r, e);
    }
    if (p_rmdir != NULL) {
        errno = 0;
        r = p_rmdir(at("sub"));
        e = errno;
        line("_rmdir(SCRATCH\\sub): %d errno %d", r, e);
    }
}

/* --- file ---------------------------------------------------------- */

typedef int (__cdecl *creat_fn)(const char *path, int mode);
typedef int (__cdecl *sopen_fn)(const char *path, int oflag, int shflag, ...);
typedef long (__cdecl *lseek_fn)(int fd, long offset, int origin);
typedef int (__cdecl *commit_fn)(int fd);
typedef int (__cdecl *eof_fn)(int fd);
typedef long (__cdecl *filelength_fn)(int fd);
typedef int (__cdecl *locking_fn)(int fd, int mode, long nbytes);
typedef int (__cdecl *chmod_fn)(const char *path, int mode);
typedef int (__cdecl *stat_fn)(const char *path, struct _stat *st);
typedef int (__cdecl *umask_fn)(int mode);

static void sec_file(void)
{
    creat_fn p_creat = (creat_fn)crt_export("_creat");
    sopen_fn p_sopen = (sopen_fn)crt_export("_sopen");
    lseek_fn p_lseek = (lseek_fn)crt_export("_lseek");
    commit_fn p_commit = (commit_fn)crt_export("_commit");
    eof_fn p_eof = (eof_fn)crt_export("_eof");
    filelength_fn p_filelength = (filelength_fn)crt_export("_filelength");
    locking_fn p_locking = (locking_fn)crt_export("_locking");
    chmod_fn p_chmod = (chmod_fn)crt_export("_chmod");
    stat_fn p_stat = (stat_fn)crt_export("_stat");
    umask_fn p_umask = (umask_fn)crt_export("_umask");
    struct _stat st;
    char buf[8];
    int fd;
    int r;
    int e;
    int got;

    line("msvcrt exports _creat %s, _sopen %s, _lseek %s, _commit %s, _eof %s, _filelength %s, _locking %s, _chmod %s, _stat %s, _umask %s",
         yesno(p_creat != NULL), yesno(p_sopen != NULL), yesno(p_lseek != NULL), yesno(p_commit != NULL),
         yesno(p_eof != NULL), yesno(p_filelength != NULL), yesno(p_locking != NULL), yesno(p_chmod != NULL),
         yesno(p_stat != NULL), yesno(p_umask != NULL));
    scratch();
    DeleteFileA(at("f.txt"));
    if (p_creat != NULL) {
        errno = 0;
        fd = p_creat(at("f.txt"), _S_IWRITE);
        e = errno;
        line("_creat(SCRATCH\\f.txt, _S_IWRITE): fd %d errno %d", fd, e);
        if (fd == -1) {
            return;
        }
        _write(fd, "abcdef", 6);
        if (p_commit != NULL) {
            line("_commit(fd): %d", p_commit(fd));
        }
        if (p_filelength != NULL) {
            line("_filelength(fd): %ld", p_filelength(fd));
        }
        if (p_lseek != NULL) {
            line("_lseek(fd, 2, SEEK_SET): %ld, (fd, 0, SEEK_CUR): %ld, (fd, -1, SEEK_END): %ld, (fd, 0, 99): %ld",
                 p_lseek(fd, 2, SEEK_SET), p_lseek(fd, 0, SEEK_CUR), p_lseek(fd, -1, SEEK_END),
                 p_lseek(fd, 0, 99));
        }
        if (p_lseek != NULL) {
            p_lseek(fd, 0, SEEK_SET);
        }
        got = _read(fd, buf, 6);
        got += _read(fd, buf, 6);
        if (p_eof != NULL) {
            line("_read to and past the end (%d bytes asked twice): _eof(fd) %d", got, p_eof(fd));
        }
        if (p_locking != NULL) {
            errno = 0;
            r = p_locking(fd, _LK_LOCK, 4);
            e = errno;
            line("_locking(fd, _LK_LOCK, 4): %d errno %d", r, e);
            errno = 0;
            r = p_locking(fd, _LK_UNLCK, 4);
            e = errno;
            line("_locking(fd, _LK_UNLCK, 4): %d errno %d", r, e);
        }
        _close(fd);
    }
    if (p_chmod != NULL) {
        errno = 0;
        r = p_chmod(at("f.txt"), _S_IREAD);
        e = errno;
        line("_chmod(SCRATCH\\f.txt, _S_IREAD): %d errno %d", r, e);
        SetFileAttributesA(at("f.txt"), FILE_ATTRIBUTE_NORMAL);
    }
    if (p_stat != NULL) {
        st.st_size = -1;
        errno = 0;
        r = p_stat(at("f.txt"), &st);
        e = errno;
        line("_stat(SCRATCH\\f.txt): %d errno %d, st_size %ld", r, e, st.st_size);
    }
    if (p_umask != NULL) {
        r = p_umask(_S_IWRITE);
        line("_umask(_S_IWRITE): the previous mode %d", r);
        p_umask(r);
    }
    if (p_sopen != NULL) {
        errno = 0;
        fd = p_sopen(at("f.txt"), _O_RDONLY | _O_BINARY, _SH_DENYNO);
        e = errno;
        line("_sopen(SCRATCH\\f.txt, _O_RDONLY|_O_BINARY, _SH_DENYNO): fd %d errno %d", fd, e);
        if (fd != -1) {
            _close(fd);
        }
    }
}

static const section_t sections[] = {
    { "path", sec_path, F2KT_ALWAYS },
    { "file", sec_file, F2KT_ALWAYS },
    { NULL, NULL, 0 }
};

int main(int argc, char **argv)
{
    return run_sections("lowio", sections, argc, argv);
}
