/* Blocking readline on redirected stdin and an application-owned stream. */
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <readline/readline.h>

static int check(const char *expected) {
    char *line = readline(NULL);
    int ok = expected ? line && !strcmp(line, expected)
                        && !strcmp(rl_line_buffer, expected)
                        && rl_end == (int)strlen(expected)
                      : line == NULL;
    if (!ok)
        fprintf(stderr, "expected <%s>, got <%s>\n",
                expected ? expected : "EOF", line ? line : "EOF");
    free(line);
    return ok;
}

int main(void) {
    /* The shell supplies "first\n\nlast" on stdin. */
    if (!check("first") || !check(""))
        return 1;
    FILE *other = tmpfile();
    if (!other || fputs("other\n", other) < 0)
        return 1;
    rewind(other);
    rl_instream = other;
    int ok = check("other") && check(NULL);
    rl_instream = stdin;
    fclose(other);
    return ok && check("last") && check(NULL) ? 0 : 1;
}
