/* The same interactive test binary source for GNU and ruline. */
#include <locale.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <readline/readline.h>

static char *snapshot;
static int point;

/* Observe the live editor. Both implementations may move point on return. */
static int finish(int count, int key) {
    (void) count;
    (void) key;
    snapshot = strdup(rl_line_buffer);
    point = rl_point;
    rl_done = 1;
    return 0;
}

int main(int argc, char **argv) {
    if (argc != 3 || !setlocale(LC_ALL, "") || strcmp(rl_library_version, "8.3"))
        return 2;
    FILE *result = fdopen(atoi(argv[1]), "w");
    if (!result || rl_initialize() ||
        rl_bind_key(30, finish) ||
        rl_bind_keyseq("\\ek", rl_kill_region) ||
        rl_bind_keyseq("\\ew", rl_copy_region_to_kill))
        return 3;
    int lines = atoi(argv[2]);
    for (int i = 0; i < lines; i++) {
        char prompt[32];
        snprintf(prompt, sizeof prompt, "ring%d> ", i);
        char *line = readline(prompt);
        if (!line)
            return 4;
        if (i == lines - 1) {
            if (!snapshot || strcmp(snapshot, line) || point < 0 ||
                (size_t)point > strlen(line))
                return 5;
            /* The dedicated descriptor keeps diagnostics out of the PTY. */
            fprintf(result, "%d\n%s", point, line);
            free(snapshot);
        }
        free(line);
    }
    return fclose(result) != 0;
}
