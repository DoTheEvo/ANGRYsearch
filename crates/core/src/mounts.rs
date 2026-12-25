//! Which mounts the scanner should stay out of.

use std::collections::HashMap;
use std::ffi::OsString;
use std::os::unix::ffi::OsStringExt;
use std::path::{Path, PathBuf};
use std::process::Command;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MountKind {
    Local,
    Network,
    /// Kernel interfaces, never worth indexing.
    Pseudo,
    /// Not mounted now, but will be as soon as somebody opens it.
    Asleep,
}

pub fn classify(fstype: &str) -> MountKind {
    match fstype {
        "proc" | "sysfs" | "devtmpfs" | "devpts" | "cgroup" | "cgroup2" | "securityfs" | "debugfs"
        | "tracefs" | "configfs" | "pstore" | "bpf" | "efivarfs" | "mqueue" | "hugetlbfs" | "fusectl"
        | "binfmt_misc" | "rpc_pipefs" | "nsfs" | "autofs" | "fuse.gvfsd-fuse" | "fuse.portal" => {
            MountKind::Pseudo
        }
        "nfs" | "nfs4" | "cifs" | "smb3" | "smbfs" | "9p" | "afs" | "ceph" | "davfs" | "fuse.sshfs"
        | "fuse.rclone" | "fuse.davfs2" | "fuse.glusterfs" | "fuse.ceph" | "fuse.s3fs" | "fuse.curlftpfs" => {
            MountKind::Network
        }
        _ => MountKind::Local,
    }
}

pub type Mounts = HashMap<PathBuf, MountKind>;

pub const MOUNTINFO: &str = "/proc/self/mountinfo";

/// Asks the kernel's list only, never the drives, so it cannot hang.
pub fn read(mountinfo: &Path) -> std::io::Result<Mounts> {
    Ok(parse(&std::fs::read(mountinfo)?))
}

fn parse(text: &[u8]) -> Mounts {
    let mut out = HashMap::new();
    for line in text.split(|b| *b == b'\n') {
        let fields: Vec<&[u8]> = line.split(|b| *b == b' ').collect();
        let Some(sep) = fields.iter().position(|f| *f == b"-") else { continue };
        let (Some(point), Some(fstype)) = (fields.get(4), fields.get(sep + 1)) else { continue };
        // An indirect one is a folder in which drives appear, not a drive.
        let direct = fields.last().is_some_and(|o| o.split(|b| *b == b',').any(|o| o == b"direct"));
        let kind = match *fstype {
            b"autofs" if direct => MountKind::Asleep,
            _ => classify(&String::from_utf8_lossy(fstype)),
        };
        // A later mount on the same point hides the earlier one.
        out.insert(PathBuf::from(OsString::from_vec(unescape(point))), kind);
    }
    out
}

/// What a sleeping drive will be, without waking it. `None` if systemd does not
/// know, as with other automounters.
pub fn kind_asleep(path: &Path) -> Option<MountKind> {
    let mut command = Command::new("systemctl");
    let answer = command.args(["show", "-p", "Type", "--value", "--"]).arg(path).output().ok()?;
    let fstype = String::from_utf8(answer.stdout).ok()?;
    let fstype = fstype.trim();
    (!fstype.is_empty() && fstype != "auto").then(|| classify(fstype))
}

/// The kernel writes space, tab, newline and backslash as `\ooo`.
fn unescape(s: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(s.len());
    let mut i = 0;
    while i < s.len() {
        if s[i] == b'\\'
            && let Some(oct) = s.get(i + 1..i + 4)
            && oct.iter().all(|b| (b'0'..=b'7').contains(b))
        {
            out.push(oct.iter().fold(0u8, |a, b| a.wrapping_mul(8).wrapping_add(b - b'0')));
            i += 4;
        } else {
            out.push(s[i]);
            i += 1;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_mountinfo() {
        let m = parse(
            b"22 1 0:20 / / rw - ext4 /dev/sda1 rw\n\
              23 22 0:21 / /proc rw shared:5 - proc proc rw\n\
              24 22 0:22 / /mnt/my\\040nas rw shared:6 master:1 - nfs4 host:/x rw\n",
        );
        assert_eq!(m[&PathBuf::from("/")], MountKind::Local);
        assert_eq!(m[&PathBuf::from("/proc")], MountKind::Pseudo);
        assert_eq!(m[&PathBuf::from("/mnt/my nas")], MountKind::Network);
    }

    #[test]
    fn tells_sleeping_drives() {
        let asleep = "41 1 0:41 / /mnt/disk rw - autofs systemd-1 rw,timeout=900,direct,pipe_ino=1\n";
        let awake = "99 41 8:17 / /mnt/disk rw - ext4 /dev/sdb1 rw\n";
        let disk = PathBuf::from("/mnt/disk");
        assert_eq!(parse(asleep.as_bytes())[&disk], MountKind::Asleep);
        assert_eq!(parse(format!("{asleep}{awake}").as_bytes())[&disk], MountKind::Local);
        assert_eq!(parse(asleep.replace("direct", "indirect").as_bytes())[&disk], MountKind::Pseudo);
    }
}
