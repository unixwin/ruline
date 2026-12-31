//! Run alone so readline's last-file cache and the environment are private.
use std::{env, ffi::CStr, fs, ptr};

#[test]
fn missing_dotfile_uses_xdg_and_rereads_the_selected_file() {
    let home = env::temp_dir().join(format!("ruline-xdg-{}", std::process::id()));
    fs::create_dir(&home).unwrap();
    let config = home.join("alternate");
    let path = config.join("readline/inputrc");
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(&path, "set bell-style visible\n").unwrap();
    env::set_var("HOME", &home);
    env::set_var("XDG_CONFIG_HOME", &config);
    env::set_var("INPUTRC", home.join("missing"));
    // SAFETY: NULL requests default lookup. Each variable pointer is read
    // immediately, before any subsequent change to the readline store.
    unsafe {
        assert_ne!(readline::rl_read_init_file(ptr::null()), 0);
        env::remove_var("INPUTRC");
        assert_eq!(readline::rl_read_init_file(ptr::null()), 0);
        let bell =
            || CStr::from_ptr(readline::rl_variable_value(c"bell-style".as_ptr())).to_owned();
        assert_eq!(bell(), c"visible");
        fs::write(home.join(".inputrc"), "set bell-style audible\n").unwrap();
        fs::write(&path, "set bell-style none\n").unwrap();
        assert_eq!(readline::rl_re_read_init_file(0, 0), 0);
        assert_eq!(bell(), c"none");
    }
    fs::remove_dir_all(home).unwrap();
}
