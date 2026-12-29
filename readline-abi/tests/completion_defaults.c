/* Run each initialization scenario in a fresh process. This test also builds
   unchanged against GNU Readline 8.3 headers and libreadline. */
#include <assert.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <readline/readline.h>

static void check_defaults(void) {
    assert(rl_basic_word_break_characters != NULL);
    assert(strcmp(rl_basic_word_break_characters, " \t\n\"\\'`@$><=;|&{(") == 0);
    assert(rl_basic_quote_characters != NULL);
    assert(strcmp(rl_basic_quote_characters, "\"'") == 0);
    assert(rl_completer_quote_characters == NULL);
    assert(rl_filename_quote_characters == NULL);
    assert(rl_filename_quoting_function != NULL);
}

int main(int argc, char **argv) {
    check_defaults();
    assert(rl_completer_word_break_characters == NULL);

    if (argc > 1) {
        rl_basic_word_break_characters = "!";
        const char *expected = rl_basic_word_break_characters;
        if (strcmp(argv[1], "override") == 0) {
            rl_completer_word_break_characters = ":";
            expected = rl_completer_word_break_characters;
        }
        rl_initialize();
        assert(rl_completer_word_break_characters == expected);
        return 0;
    }

    rl_initialize();
    check_defaults();
    assert(rl_completer_word_break_characters == rl_basic_word_break_characters);
    rl_completer_word_break_characters = NULL;
    rl_initialize();
    assert(rl_completer_word_break_characters == NULL);

    char name[] = "a b";
    char quote = '?';
    rl_completer_quote_characters = "'\"";
    char *result = rl_filename_quoting_function(name, SINGLE_MATCH, &quote);
    assert(result != NULL && result != name && strcmp(result, "'a b") == 0);
    assert(quote == '\'');
    free(result);

    result = rl_filename_quoting_function(name, MULT_MATCH, NULL);
    assert(result != NULL && strcmp(result, "'a b") == 0);
    free(result);

    rl_completer_quote_characters = "";
    result = rl_filename_quoting_function(name, SINGLE_MATCH, &quote);
    assert(result != NULL && result[0] == '\0' && quote == '\0');
    free(result);
    return 0;
}
