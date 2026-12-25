//! Programs that this one leaves the terminal to for a while.

use std::io;
use std::path::Path;
use std::process::Command;

/// File managers that run in the terminal.
const FILE_MANAGERS: [&str; 13] = [
    "yazi",
    "ranger",
    "lf",
    "nnn",
    "mc",
    "vifm",
    "joshuto",
    "spf",
    "superfile",
    "broot",
    "br",
    "xplr",
    "fff",
];

/// The program of a command, if it is one of them.
pub fn file_manager(command: &str) -> Option<&str> {
    let program = command.split_whitespace().next()?.trim_matches(['"', '\'']);
    let name = program.rsplit('/').next()?;
    FILE_MANAGERS.contains(&name).then_some(name)
}

pub fn is_installed(program: &str) -> bool {
    let path = std::env::var_os("PATH").unwrap_or_default();
    std::env::split_paths(&path).any(|dir| dir.join(program).is_file())
}

/// Returns once it has ended.
pub fn run(command: &str, path: &Path) -> Result<(), String> {
    // By the shell, as it may have options and quotes.
    let status = Command::new("sh").arg("-c").arg(format!("{command} \"$1\"")).arg("sh").arg(path).status();
    match status {
        Ok(status) if status.success() => Ok(()),
        Ok(_) => Err(format!("{command} ended with an error")),
        Err(e) => Err(format!("sh: {e}")),
    }
}

/// Returns once the editor is closed.
pub fn edit(file: &Path) -> Result<(), String> {
    let chosen =
        ["VISUAL", "EDITOR"].iter().filter_map(|v| std::env::var(v).ok()).find(|v| !v.trim().is_empty());
    if let Some(editor) = chosen {
        return run(&editor, file);
    }
    for editor in ["nano", "vi"] {
        match Command::new(editor).arg(file).status() {
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(format!("{editor}: {e}")),
            Ok(_) => return Ok(()),
        }
    }
    Err("there is no editor, set $EDITOR to one".into())
}
