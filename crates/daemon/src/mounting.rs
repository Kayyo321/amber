//! The audited C shim for mount(2) and umount2(2), from `//crates/mountshim`. These are the daemon's
//! only foreign functions, apart from libsqlite3 and libzstd. Each takes a path as its bytes with their one NUL at the end, and returns 0
//! or minus Linux's error number. Their contracts are written in `crates/mountshim/mount.c`.

unsafe extern "C" {
    fn amber_mount(source: &[u8], target: &[u8], fd: u32, uid: u32, gid: u32) -> i32;
    fn amber_umount(target: &[u8]) -> i32;
}

fn terminated(path: &[u8]) -> Result<Vec<u8>, i32> {
    if path.contains(&0) {
        return Err(crate::sys::EINVAL);
    }
    let mut string = path.to_vec();
    string.push(0);
    Ok(string)
}

/// Mounts the FUSE session on `fd` at `target`, listing `source` as the mount's source.
pub fn mount(source: &[u8], target: &[u8], fd: u32, uid: u32, gid: u32) -> Result<(), i32> {
    let source = terminated(source)?;
    let string = terminated(target)?;
    let answer = unsafe { amber_mount(&source, &string, fd, uid, gid) };
    if answer == 0 { Ok(()) } else { Err(0 - answer) }
}

/// Detaches the mount at `target`.
pub fn unmount(target: &[u8]) -> Result<(), i32> {
    let string = terminated(target)?;
    let answer = unsafe { amber_umount(&string) };
    if answer == 0 { Ok(()) } else { Err(0 - answer) }
}
