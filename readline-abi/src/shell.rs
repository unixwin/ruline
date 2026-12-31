//! Bash commands provided by the embedding shell. These do not belong in
//! standalone readline's default funmap: only the shell can expand words.

/// Register without a default key, just like Bash's rl_add_defun.
pub const SHELL_EXPAND_AND_REQUOTE_LINE: &str = "shell-expand-and-requote-line";

/// Finish shell-expand-and-requote-line after the shell has performed
/// expansion and field splitting. Keep each field intact on the next read.
pub fn requote_shell_words(fields: &[String]) -> String {
    let mut line = String::new();
    for (i, word) in fields.iter().enumerate() {
        if i != 0 {
            line.push(' ');
        }
        if word.chars().any(char::is_control) {
            line.push_str("$'");
            for c in word.chars() {
                match c {
                    '\n' => line.push_str("\\n"),
                    '\r' => line.push_str("\\r"),
                    '\t' => line.push_str("\\t"),
                    '\'' | '\\' => {
                        line.push('\\');
                        line.push(c);
                    }
                    c if c.is_ascii_control() => {
                        use std::fmt::Write;
                        let _ = write!(line, "\\{:03o}", c as u8);
                    }
                    c => line.push(c),
                }
            }
            line.push('\'');
        } else if word.is_empty()
            || word.starts_with(['~', '#'])
            || word.contains("=~")
            || word.contains(":~")
            || word.contains(|c| " '\"\\|&;()<>!{}*[]?^$`".contains(c))
        {
            let quoted = crate::history::sh_single_quote(word.as_bytes());
            line.push_str(std::str::from_utf8(&quoted).expect("quoting preserves UTF-8"));
        } else {
            line.push_str(word);
        }
    }
    line
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn requote_preserves_expanded_fields() {
        let fields = [
            "echo", "", "a b", "*.rs", "a'b", "$v", "a\nb", "#", "a#b", "é",
        ];
        assert_eq!(
            requote_shell_words(&fields.map(String::from)),
            r"echo '' 'a b' '*.rs' 'a'\''b' '$v' $'a\nb' '#' a#b é"
        );
    }
}
