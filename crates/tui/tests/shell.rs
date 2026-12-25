//! The line for the startup file, which is the same for every shell.

use std::process::Command;

const LINE: &str = "eval \"$(angry --shell)\"";

fn run(shell: &str, args: &[&str]) -> Option<String> {
    let program = std::path::Path::new(env!("CARGO_BIN_EXE_angry"));
    let path = format!("{}:{}", program.parent().unwrap().display(), std::env::var("PATH").unwrap());
    let out = Command::new(shell).args(args).env("PATH", path).output().ok()?;
    assert!(out.stderr.is_empty(), "{shell}: {}", String::from_utf8_lossy(&out.stderr));
    Some(String::from_utf8(out.stdout).unwrap())
}

#[test]
fn one_line_works_in_every_shell() {
    for (shell, no_config) in [("bash", "--norc"), ("zsh", "-f"), ("fish", "--no-config")] {
        match run(shell, &[no_config, "-c", &format!("{LINE}\ntype angry\nangry --version")]) {
            Some(text) => assert!(
                text.contains("angry is a") && text.contains("function") && text.contains("angry 2."),
                "{shell}: {text}"
            ),
            None => eprintln!("{shell} is not installed, so not tested"),
        }
    }
}

/// Also where fish is not installed: a shell that only has its name.
#[test]
fn fish_is_told_apart() {
    let dir = std::env::temp_dir().join(format!("angry-fish-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let fish = dir.join("fish");
    std::os::unix::fs::symlink("/bin/bash", &fish).unwrap();
    let asked = |shell: &str| run(shell, &["-c", "text=$(angry --shell); echo \"$text\""]).unwrap();
    assert!(asked(fish.to_str().unwrap()).contains("set -l file"));
    assert!(asked("bash").contains("local file"));
    std::fs::remove_dir_all(dir).unwrap();
}
