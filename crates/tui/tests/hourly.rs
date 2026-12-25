//! Hourly updates are switched without a terminal, as by Ansible.

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::process::Command;

#[test]
fn switches_hourly_updates_without_a_login() {
    let base = std::env::temp_dir().join(format!("angry-hourly-{}", std::process::id()));
    fs::create_dir_all(base.join("bin")).unwrap();
    // The real ones must stay as they are. This systemd only runs once the
    // user lingers, and is only found with the variable that a login sets.
    let script = |name: &str, text: &str| {
        let file = base.join("bin").join(name);
        fs::write(&file, format!("#!/bin/sh\ncd '{}'\n{text}\n", base.display())).unwrap();
        fs::set_permissions(&file, PermissionsExt::from_mode(0o755)).unwrap();
    };
    script(
        "systemctl",
        "[ -e stays ] && [ \"$XDG_RUNTIME_DIR\" = \"/run/user/$(id -u)\" ] || { echo no bus >&2; exit 1; }\n\
         case $2 in is-enabled) [ -e on ];; enable) touch on;; disable) rm on;; esac",
    );
    script(
        "loginctl",
        "case $1 in show-user) [ ! -e stays ] || echo Linger=yes;; enable-linger) touch stays;; esac",
    );
    let run = |when: &str| {
        let mut c = Command::new(env!("CARGO_BIN_EXE_angry"));
        c.args(["--hourly", when]).env_clear().env("HOME", &base);
        let o = c.env("PATH", format!("{}:/usr/bin:/bin", base.join("bin").display())).output().unwrap();
        (o.status.code().unwrap(), String::from_utf8([o.stdout, o.stderr].concat()).unwrap())
    };
    for (when, says) in [("on", "on"), ("on", "on"), ("off", "off"), ("off", "off"), ("on", "on")] {
        assert_eq!(run(when), (0, format!("hourly updates: {says}\n")));
    }
    assert_eq!(run("maybe"), (1, "angry: --hourly takes on or off\n".into()));
    fs::remove_dir_all(base).unwrap();
}
