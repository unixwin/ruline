//! File records, offsets and timestamps observed with GNU History 8.3.
//! One process owns the history globals for the duration of the test.

use std::ffi::{CStr, CString};
use std::fs;

use readline::*;

fn lines() -> Vec<String> {
    // SAFETY: no mutation until the lines have been copied.
    unsafe {
        (0..history_length)
            .map(|i| {
                let entry = history_get(history_base + i);
                assert!(!entry.is_null());
                CStr::from_ptr((*entry).line).to_str().unwrap().to_owned()
            })
            .collect()
    }
}

#[test]
fn file_ranges_count_consumed_records_and_preserve_multiline_entries() {
    let dir = std::env::temp_dir().join(format!("ruline-read-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let path = dir.join("history");
    let filename = CString::new(path.to_str().unwrap()).unwrap();
    let file = filename.as_ptr();

    // SAFETY: file remains a valid C string throughout. All entries are read
    // while owned by history, before the next mutation.
    unsafe {
        fs::write(&path, b"a\r\n\nb\nc\npartial").unwrap();
        assert_eq!(read_history_range(file, 1, 3), 0);
        assert_eq!(lines(), ["b"]);
        assert_eq!({ history_lines_read_from_file }, 3);
        clear_history();
        assert_eq!(read_history(file), 0);
        assert_eq!(lines(), ["a", "b", "c"]);
        assert_eq!({ history_lines_read_from_file }, 4);
        clear_history();

        stifle_history(0);
        assert_eq!(read_history(file), 0);
        assert!(lines().is_empty());
        assert_eq!({ history_lines_read_from_file }, 4);
        unstifle_history();

        fs::write(&path, b"#1\na\n#2\nb\n").unwrap();
        assert_eq!(read_history_range(file, 1, 2), 0);
        assert_eq!(lines(), ["b"]);
        assert_eq!({ history_comment_char }, 0);
        assert_eq!(CStr::from_ptr((*history_get(1)).timestamp), c"#2");
        clear_history();

        history_comment_char = b'@' as _;
        history_write_timestamps = 1;
        fs::write(&path, b"@1\r\na\r\n\nb\n@2\n#3\n").unwrap();
        assert_eq!(read_history(file), 0);
        assert_eq!({ history_multiline_entries }, 1);
        assert_eq!(lines(), ["a\n\nb", "#3"]);
        assert_eq!({ history_lines_read_from_file }, 4);
        fs::write(&path, b"more\n").unwrap();
        assert_eq!(read_history(file), 0);
        assert_eq!(lines(), ["a\n\nb", "#3\nmore"]);
        assert_eq!(CStr::from_ptr((*history_get(2)).timestamp), c"@2");
        clear_history();
    }
    fs::remove_file(path).unwrap();
    fs::remove_dir(dir).unwrap();
}
