// Stands in for a broken server: opening a folder named HANGS never returns,
// and one named BREAKS gives an input/output error, while SHIM is set.
// Opening the folder in WAKE mounts it, by putting WAKE_FROM in place of the
// list of mounts in WAKE_TO.
#define _GNU_SOURCE
#include <dirent.h>
#include <dlfcn.h>
#include <errno.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <unistd.h>

DIR *opendir(const char *path) {
    const char *name = strrchr(path, '/');
    if (getenv("SHIM") && name) {
        if (!strcmp(name, "/HANGS"))
            for (;;) pause();
        if (!strcmp(name, "/BREAKS")) {
            errno = EIO;
            return NULL;
        }
    }
    const char *wake = getenv("WAKE");
    if (wake && !strcmp(path, wake)) rename(getenv("WAKE_FROM"), getenv("WAKE_TO"));
    DIR *(*real)(const char *) = (DIR * (*)(const char *)) dlsym(RTLD_NEXT, "opendir");
    return real(path);
}
