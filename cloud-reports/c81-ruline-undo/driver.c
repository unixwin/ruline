// Same one-line test binary for both static libraries. The probe key only
// observes the live state. Enter can change point, so sample before Enter.
#define _POSIX_C_SOURCE 200809L
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <locale.h>
#include <readline/readline.h>

static char *snapshot;
static int point;

static int observe(int count, int key) {
    (void)count;
    (void)key;
    if (snapshot || rl_point < 0 || rl_point > rl_end ||
        strlen(rl_line_buffer) != (size_t)rl_end)
        exit(2);
    point = rl_point;
    snapshot = strdup(rl_line_buffer);
    return 0;
}

int main(int argc, char **argv) {
    if (argc != 2 || !setlocale(LC_ALL, ""))
        return 2;
    FILE *result = fdopen(atoi(argv[1]), "w");
    if (!result || rl_initialize() || rl_bind_key(0x1d, observe))
        return 2;
    char *line = readline("u> ");
    if (!line || !snapshot || strcmp(line, snapshot))
        return 3;
    fprintf(result, "%s %d ", rl_library_version, point);
    for (const unsigned char *p = (unsigned char *)line; *p; ++p)
        fprintf(result, "%02x", *p);
    fputc('\n', result);
    free(snapshot);
    free(line);
    return fclose(result) != 0;
}
