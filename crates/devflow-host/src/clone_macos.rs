//! Share data blocks for equal files in a newly created, unpublished checkout.
//! Git still performs checkout, including filters, hooks, and LFS expansion.
use std::{
    ffi::CString,
    fs::{self, File, OpenOptions},
    io::{self, Read},
    os::unix::{ffi::OsStrExt, fs::OpenOptionsExt, io::AsRawFd},
    path::Path,
};

// <sys/clonefile.h>. Never traverse symlinks or import ownership from the source.
const CLONE_NOOWNERCOPY: u32 = 0x0002;
const CLONE_NOFOLLOW_ANY: u32 = 0x0008;

fn open(path: &Path) -> io::Result<File> {
    OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW_ANY | libc::O_NONBLOCK)
        .open(path)
}

fn plain(file: &File) -> bool {
    // Both descriptors are open. Passing a null buffer asks for the list's size.
    unsafe { libc::flistxattr(file.as_raw_fd(), std::ptr::null_mut(), 0, 0) == 0 }
}

fn identical(mut original: &File, mut copy: &File) -> io::Result<bool> {
    let mut left = [0; 32 * 1024];
    let mut right = [0; 32 * 1024];
    loop {
        let n = original.read(&mut left)?;
        if n == 0 {
            return Ok(copy.read(&mut right)? == 0);
        }
        copy.read_exact(&mut right[..n])?;
        if left[..n] != right[..n] {
            return Ok(false);
        }
    }
}

/// Only call on an isolated file before publishing its path to any worker.
/// Returns logical bytes cloned. Unsupported volumes keep the Git checkout.
pub fn share_checkout_file(source: &Path, target: &Path, scratch: &Path) -> io::Result<u64> {
    use std::os::macos::fs::MetadataExt;

    let meta = target.symlink_metadata()?;
    if !meta.is_file() || meta.len() < 4096 || meta.st_nlink() != 1 || meta.st_flags() != 0 {
        return Ok(0);
    }
    let candidate = source.symlink_metadata()?;
    if !candidate.is_file() || candidate.len() != meta.len() || candidate.st_flags() != 0 {
        return Ok(0);
    }
    let original = open(target)?;
    if !plain(&original) {
        return Ok(0);
    }
    let src = CString::new(source.as_os_str().as_bytes())?;
    let dst = CString::new(scratch.as_os_str().as_bytes())?;
    // The strings remain valid throughout the call. clonefile requires a new path.
    let flags = CLONE_NOFOLLOW_ANY | CLONE_NOOWNERCOPY;
    if unsafe { libc::clonefile(src.as_ptr(), dst.as_ptr(), flags) } != 0 {
        return Err(io::Error::last_os_error());
    }
    let result = (|| {
        // Compare the actual clone, even if the main working copy was edited
        // while Git checked out the frozen commit.
        let copy = open(scratch)?;
        if !copy.metadata()?.is_file() || !plain(&copy) || !identical(&original, &copy)? {
            return Ok(0);
        }
        copy.set_permissions(meta.permissions())?;
        copy.set_modified(meta.modified()?)?;
        let current = target.symlink_metadata()?;
        if current.st_ino() != meta.st_ino() || current.modified()? != meta.modified()? {
            return Ok(0);
        }
        fs::rename(scratch, target)?;
        Ok(meta.len())
    })();
    if !matches!(result, Ok(n) if n > 0) {
        fs::remove_file(scratch)?;
    }
    result
}
