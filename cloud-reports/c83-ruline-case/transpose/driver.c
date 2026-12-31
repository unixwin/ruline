/* Compile twice. Only C-] is rebound, to observe point before accept-line. */
#include <locale.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <readline/readline.h>

static FILE *observations;

static void record(const char *label, int point, const char *line)
{
    fprintf(observations, "%s %d ", label, point);
    for (; *line; ++line)
        fprintf(observations, "%02x", (unsigned char)*line);
    fputc('\n', observations);
    fflush(observations);
}

static int snapshot(int count, int key)
{
    (void)count;
    (void)key;
    if (rl_end != (int)strlen(rl_line_buffer) || rl_point < 0 || rl_point > rl_end)
        abort();
    record("live", rl_point, rl_line_buffer);
    return 0;
}

int main(int argc, char **argv)
{
    if (!setlocale(LC_ALL, "") || argc != 2)
        return 2;
    rl_initialize();
    if (!strcmp(argv[1], "--info")) {
        printf("%s %x\n", rl_library_version, rl_readline_version);
        const char *names[] = {"upcase-word", "downcase-word", "capitalize-word",
                               "upcase-line", "downcase-line", "capitalize-line"};
        for (size_t i = 0; i < sizeof names / sizeof names[0]; ++i)
            printf("%s %d\n", names[i], rl_named_function(names[i]) != NULL);
        return 0;
    }
    observations = fdopen(atoi(argv[1]), "w");
    if (!observations || rl_bind_key(0x1d, snapshot))
        return 3;
    char *line = readline("probe> ");
    if (!line)
        return 4;
    record("accepted", -1, line);
    free(line);
    return 0;
}
