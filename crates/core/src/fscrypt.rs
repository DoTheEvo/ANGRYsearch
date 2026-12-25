//! Whether folders encrypted with fscrypt are unlocked. Without its key such a
//! folder can still be listed, but with scrambled names.

use rustix::fs::{AtFlags, CWD, Mode, OFlags, StatxAttributes, StatxFlags};
use rustix::ioctl::{Opcode, Updater, ioctl};
use std::path::Path;

// From linux/fscrypt.h.
const GET_POLICY: Opcode = 0xc009_6616;
const GET_KEY_STATUS: Opcode = 0xc080_661a;
const POLICY_V2: u8 = 2;
const BY_IDENTIFIER: u32 = 2;
const PRESENT: u32 = 2;

#[repr(C)]
struct PolicyArg {
    size: u64,
    version: u8,
    modes: [u8; 7],
    key: [u8; 16],
}

#[repr(C)]
struct KeyStatusArg {
    by: u32,
    reserved: u32,
    key: [u8; 16],
    rest: [u8; 40],
    status: u32,
    out: [u32; 15],
}

const _: () = assert!(size_of::<PolicyArg>() == 32 && size_of::<KeyStatusArg>() == 128);

/// Whether the names in a directory are encrypted, locked or not.
pub fn is_encrypted(dir: &Path) -> bool {
    // Setting up real encryption takes root.
    #[cfg(test)]
    if dir.components().any(|c| c.as_os_str() == "ENCRYPTED") {
        return true;
    }
    // It was just looked at, so there is no need to ask a server again.
    let flags = AtFlags::SYMLINK_NOFOLLOW | AtFlags::STATX_DONT_SYNC;
    rustix::fs::statx(CWD, dir, flags, StatxFlags::BASIC_STATS)
        .is_ok_and(|s| s.stx_attributes.contains(StatxAttributes::ENCRYPTED))
}

/// Whether the key of an encrypted directory is missing. If that cannot be
/// told, as with the first version of fscrypt's policies, it is not.
pub fn is_locked(dir: &Path) -> bool {
    #[cfg(test)]
    if dir.ancestors().any(|a| a.join("LOCKED").exists()) {
        return true;
    }
    key_is_present(dir) == Some(false)
}

fn key_is_present(dir: &Path) -> Option<bool> {
    let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    let fd = rustix::fs::open(dir, flags, Mode::empty()).ok()?;
    let mut policy = PolicyArg { size: 24, version: 0, modes: [0; 7], key: [0; 16] };
    // SAFETY: the kernel writes at most `size` bytes behind `size` itself.
    unsafe { ioctl(&fd, Updater::<GET_POLICY, _>::new(&mut policy)) }.ok()?;
    if policy.version != POLICY_V2 {
        return None;
    }
    let mut key = KeyStatusArg {
        by: BY_IDENTIFIER,
        reserved: 0,
        key: policy.key,
        rest: [0; 40],
        status: 0,
        out: [0; 15],
    };
    // SAFETY: the struct is laid out like the kernel's, which has a fixed size.
    unsafe { ioctl(&fd, Updater::<GET_KEY_STATUS, _>::new(&mut key)) }.ok()?;
    Some(key.status == PRESENT)
}

/// Whether something is only missing because a folder above it is locked.
pub fn is_behind_lock(path: &Path) -> bool {
    let there = path.ancestors().skip(1).find(|a| a.symlink_metadata().is_ok());
    there.is_some_and(|dir| is_encrypted(dir) && is_locked(dir))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_folders_are_neither() {
        let dir = std::env::temp_dir();
        assert!(!is_encrypted(&dir) && !is_locked(&dir));
        assert_eq!(key_is_present(&dir), None);
        assert!(!is_behind_lock(&dir.join("no/such/file")));
    }
}
