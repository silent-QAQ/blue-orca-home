#include <dlfcn.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <unistd.h>
#include <limits.h>

// Also works when invoked by an MCP subprocess with a minimal environment.
int main(int argc, char **argv) {
    char path[PATH_MAX];
    ssize_t n = readlink("/proc/self/exe", path, sizeof(path)-1);
    if (n <= 0 || n >= sizeof(path)-1) return 126;
    path[n] = 0;
    char *slash = strrchr(path, '/');
    if (!slash) return 126;
    *slash = 0;
    if (!getenv("ORCA_LIBS_READY")) {
        setenv("LD_LIBRARY_PATH", path, 1);
        setenv("ORCA_LIBS_READY", "1", 1);
        execv("/proc/self/exe", argv);
        return 126;
    }
    void *lib = dlopen("libpython3.11.so", RTLD_NOW | RTLD_GLOBAL);
    int (*run)(int, char **) = lib ? dlsym(lib, "Py_BytesMain") : NULL;
    if (!run) { fprintf(stderr, "%s\n", dlerror()); return 126; }
    const char *prefix = getenv("PREFIX");
    if (!prefix) return 126;
    setenv("PYTHONHOME", prefix, 1);
    setenv("PYTHONUTF8", "1", 1);
    setenv("PYTHONDONTWRITEBYTECODE", "1", 1);
    const char *name = strrchr(argv[0], '/');
    name = name ? name+1 : argv[0];
    if (!strcmp(name, "git")) {
        if (argc == 2 && !strcmp(argv[1], "--version")) {
            puts("Dulwich 0.22.8 (Git subset)"); return 0;
        }
        char **args = calloc(argc+3, sizeof(char *));
        if (!args) return 1;
        args[0] = "python3";
        args[1] = "-m";
        args[2] = "dulwich.cli";
        for (int i=1; i<argc; ++i) args[i+2] = argv[i];
        return run(argc+2, args);
    }
    return run(argc, argv);
}
