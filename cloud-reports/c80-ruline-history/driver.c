/* Compile the same interactive consumer with each library. Keep observations
 * off the PTY so its byte stream contains only editor/terminal output. */
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <unistd.h>
#include <readline/history.h>
#include <readline/readline.h>

static FILE *out;
static const char *op;

static int option(const char *name, int fallback) {
    return getenv(name) ? atoi(getenv(name)) : fallback;
}

/* All strings are hex encoded, including multiline entries. */
static void bytes(const char *s) {
    if (!s) {
        fputs("null", out);
        return;
    }
    fputc('"', out);
    for (; *s; ++s)
        fprintf(out, "%02x", (unsigned char)*s);
    fputc('"', out);
}

static void list(void) {
    HIST_ENTRY **entries = history_list();
    fprintf(out, ",\"base\":%d,\"entries\":[", history_base);
    for (int i = 0; i < history_length; ++i) {
        if (i) fputc(',', out);
        bytes(entries[i]->line);
    }
    fputc(']', out);
    if (getenv("TIMES")) {
        fputs(",\"timestamps\":[", out);
        for (int i = 0; i < history_length; ++i) {
            if (i) fputc(',', out);
            bytes(entries[i]->timestamp);
        }
        fputs("],\"seconds\":[", out);
        for (int i = 0; i < history_length; ++i) {
            if (i) fputc(',', out);
            fprintf(out, "%lld", (long long)history_get_time(entries[i]));
        }
        fputc(']', out);
    }
}

static void load(void) {
    int rc = getenv("FROM") ? read_history_range("hist", option("FROM", 0), option("TO", -1))
                            : read_history("hist");
    fprintf(out, ",\"rc\":%d,\"read\":%d,\"comment\":%d,\"multiline\":%d",
            rc, history_lines_read_from_file, history_comment_char, history_multiline_entries);
    list();
}

/* Ctrl-] runs the requested application command and accepts the line.
 * Sample point here, before accept can reset the public globals. */
static int finish(int count, int key) {
    (void)count;
    (void)key;
    if (!strcmp(op, "expand")) {
        char *result = NULL;
        int rc = history_expand(rl_line_buffer, &result);
        fprintf(out, ",\"rc\":%d,\"expansion\":", rc);
        bytes(result);
        if (rc >= 0 && result) {
            rl_replace_line(result, 0);
            rl_point = rl_end;
        }
        free(result);
    } else if (!strcmp(op, "find") || !strcmp(op, "prefix") || !strcmp(op, "pos")) {
        int dir = option("DIR", -1);
        int rc = !strcmp(op, "find") ? history_search(rl_line_buffer, dir) :
                 !strcmp(op, "prefix") ? history_search_prefix(rl_line_buffer, dir) :
                 history_search_pos(rl_line_buffer, dir, option("POS", 0));
        fprintf(out, ",\"rc\":%d,\"offset\":%d", rc, where_history());
    } else if (!strcmp(op, "stifle")) {
        stifle_history(option("N", 1));
        if (getenv("UNSTIFLE"))
            fprintf(out, ",\"previous\":%d", unstifle_history());
        if (rl_end) add_history(rl_line_buffer);
        fprintf(out, ",\"offset\":%d,\"stifled\":%d,\"max\":%d",
                where_history(), history_is_stifled(), history_max_entries);
        list();
    } else if (!strcmp(op, "time") || !strcmp(op, "write") || !strcmp(op, "append")) {
        if (rl_end) add_history(rl_line_buffer);
        if (getenv("STAMP")) add_history_time(getenv("STAMP"));
        if (!strcmp(op, "time")) {
            list();
        } else {
            int rc = !strcmp(op, "write") ? write_history("hist")
                                          : append_history(option("N", 1), "hist");
            fprintf(out, ",\"rc\":%d,\"written\":%d", rc, history_lines_written_to_file);
        }
    } else if (!strcmp(op, "truncate")) {
        fprintf(out, ",\"rc\":%d", history_truncate_file("hist", option("N", 1)));
    }
    fprintf(out, ",\"point\":%d,\"buffer\":", rl_point);
    bytes(rl_line_buffer);
    rl_done = 1;
    return 0;
}

int main(int argc, char **argv) {
    if (argc < 2 || !isatty(0) || !isatty(1)) return 2;
    op = argv[1];
    out = fopen("result", "w");
    if (!out) return 3;
    rl_initialize();
    fprintf(out, "{\"version\":\"%s\"", rl_library_version);
    if (rl_bind_key(29, finish) ||
        rl_bind_key(20, rl_history_search_backward) ||
        rl_bind_key(25, rl_history_search_forward)) return 4;
    history_comment_char = getenv("COMMENT") ? getenv("COMMENT")[0] : 0;
    history_write_timestamps = option("WRITE_TIMES", 0);
    history_multiline_entries = option("MULTI", 0);
    history_quotes_inhibit_expansion = option("QUOTES", 0);
    for (int i = 2; i < argc; ++i) add_history(argv[i]);
    if (getenv("LIMIT")) stifle_history(option("LIMIT", 0));
    if (!strcmp(op, "load")) load();
    using_history();
    char *line = readline("c80> ");
    if (!line) return 5;
    fputs(",\"accepted\":", out);
    bytes(line);
    fputs("}\n", out);
    free(line);
    return fclose(out) != 0;
}
