//! Going to what was found, in the shell or yazi that this was started from.
//!
//! A program cannot change the folder of the shell that started it. So the
//! shell gets a function that starts this one with `--cd-file`, and then goes
//! to the folder written there.

use angrysearch_core::index::Kind;
use std::ffi::OsStr;
use std::io;
use std::os::unix::ffi::OsStrExt;
use std::path::PathBuf;
use std::process::Command;

/// For bash and zsh. The builtins and `command` avoid aliases of the user. Named
/// like the program, so everything else that it can do is passed on.
const POSIX: &str = r#"function angry {
  if [ $# -gt 0 ]; then
    command angry "$@"
    return
  fi
  local file dir
  file="$(command mktemp -t angrysearch.XXXXXX)" || return
  command angry --cd-file "$file"
  IFS= builtin read -r -d '' dir < "$file"
  command rm -f -- "$file"
  [ -z "$dir" ] || builtin cd -- "$dir"
}
"#;

const FISH: &str = r#"function angry
  if count $argv > /dev/null
    command angry $argv
    return
  end
  set -l file (command mktemp -t angrysearch.XXXXXX); or return
  command angry --cd-file "$file"
  read -lz dir < "$file"
  command rm -f -- "$file"
  test -z "$dir"; or cd -- "$dir"
end
"#;

/// The line of development versions names the shell, and expects `ang`.
pub fn function(shell: &str) -> Option<String> {
    match shell {
        "bash" | "zsh" => Some(format!("{POSIX}function ang {{ angry \"$@\"; }}\n")),
        "fish" => Some(format!("{FISH}function ang; angry $argv; end\n")),
        _ => None,
    }
}

/// For the shell that asks, so that the same line works in all of them.
pub fn function_for_parent() -> &'static str {
    let parent = std::os::unix::process::parent_id();
    let name = std::fs::read_to_string(format!("/proc/{parent}/comm")).unwrap_or_default();
    if name.trim() == "fish" { FISH } else { POSIX }
}

/// What started this program and waits to be told where to go.
pub enum Caller {
    /// The function above, which reads this file.
    Shell(PathBuf),
    Yazi,
}

impl Caller {
    pub fn go_to(&self, kind: Kind, path: &[u8]) -> io::Result<()> {
        match self {
            Caller::Shell(file) => {
                let end = path.iter().rposition(|&b| b == b'/').unwrap_or(0).max(1);
                let folder = if kind == Kind::Dir { path } else { &path[..end] };
                // Ends with a zero byte, as names may contain anything else.
                std::fs::write(file, [folder, b"\0"].concat())
            }
            Caller::Yazi => {
                // Yazi tells its children which instance started them.
                let action = if kind == Kind::Dir { "cd" } else { "reveal" };
                let out = Command::new("ya").args(["emit", action]).arg(OsStr::from_bytes(path)).output();
                let out = out.map_err(|e| io::Error::other(format!("ya, which comes with yazi: {e}")))?;
                if out.status.success() {
                    return Ok(());
                }
                Err(io::Error::other(format!("yazi: {}", String::from_utf8_lossy(&out.stderr).trim())))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn shells_go_to_the_folder() {
        let dir = std::env::temp_dir().join(format!("angrysearch-shell-{}", std::process::id()));
        let odd = dir.join("-it's \"odd\" $HOME\n");
        std::fs::create_dir_all(&odd).unwrap();
        let program = dir.join("angry");
        std::fs::write(&program, "#!/bin/sh\n[ \"$1\" = --cd-file ] && cat \"$ANSWER\" > \"$2\"\n").unwrap();
        std::fs::set_permissions(&program, PermissionsExt::from_mode(0o755)).unwrap();
        let path = format!("{}:{}", dir.display(), std::env::var("PATH").unwrap());
        let answer = dir.join("answer");
        let temp = dir.join("temp");
        std::fs::create_dir_all(&temp).unwrap();
        for (shell, no_config) in [("bash", "--norc"), ("zsh", "-f"), ("fish", "--no-config")] {
            if Command::new(shell).args(["-c", ":"]).output().is_err() {
                eprintln!("{shell} is not installed, so not tested");
                continue;
            }
            let run = || {
                let script = format!("{}\nang\necho \"status $?\"; pwd", function(shell).unwrap());
                let script = if shell == "fish" { script.replace("$?", "$status") } else { script };
                let mut command = Command::new(shell);
                command.args([no_config, "-c", &script]).current_dir("/").env("PATH", &path);
                let out = command.env("ANSWER", &answer).env("TMPDIR", &temp).output().unwrap();
                assert!(out.stderr.is_empty(), "{shell}: {}", String::from_utf8_lossy(&out.stderr));
                String::from_utf8(out.stdout).unwrap()
            };
            let (caller, odd) = (Caller::Shell(answer.clone()), odd.as_path());
            caller.go_to(Kind::Dir, odd.as_os_str().as_bytes()).unwrap();
            let folder = std::fs::read(&answer).unwrap();
            caller.go_to(Kind::File, odd.join("file").as_os_str().as_bytes()).unwrap();
            assert_eq!(std::fs::read(&answer).unwrap(), folder);
            assert_eq!(run(), format!("status 0\n{}\n", odd.display()), "{shell}");
            // Quit without choosing.
            std::fs::write(&answer, "").unwrap();
            assert_eq!(run(), "status 0\n/\n", "{shell}");
            assert_eq!(std::fs::read_dir(&temp).unwrap().count(), 0);
        }
        std::fs::remove_dir_all(dir).unwrap();
    }
}
