use std::{
    fs::{self, File, OpenOptions},
    io,
    path::{Path, PathBuf},
};

#[cfg(unix)]
pub fn available_bytes(dir: &Path) -> io::Result<u64> {
    use std::{ffi::CString, mem::MaybeUninit, os::unix::ffi::OsStrExt};
    let path = CString::new(dir.as_os_str().as_bytes())?;
    let mut stats = MaybeUninit::uninit();
    // statvfs initializes the struct only on success. The path lives across the call.
    if unsafe { libc::statvfs(path.as_ptr(), stats.as_mut_ptr()) } != 0 {
        return Err(io::Error::last_os_error());
    }
    let stats = unsafe { stats.assume_init() };
    let bytes = u128::from(stats.f_bavail) * u128::from(stats.f_frsize);
    Ok(bytes.try_into().unwrap_or(u64::MAX))
}

#[cfg(windows)]
pub fn available_bytes(dir: &Path) -> io::Result<u64> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
    let path: Vec<_> = dir.as_os_str().encode_wide().chain([0]).collect();
    let mut bytes = 0;
    // The API accepts null pointers for the unused volume totals.
    if unsafe {
        GetDiskFreeSpaceExW(
            path.as_ptr(),
            &mut bytes,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    Ok(bytes)
}

pub fn data_directory() -> io::Result<PathBuf> {
    dirs::data_local_dir()
        .filter(|dir| dir.is_absolute())
        .map(|dir| dir.join("DevFlow"))
        .ok_or_else(|| io::Error::other("无法确定本机数据目录"))
}

#[cfg(target_os = "macos")]
pub fn prototype_directory() -> io::Result<PathBuf> {
    dirs::home_dir()
        .map(|home| home.join("Library/WebKit/local.devflow.preview/WebsiteData/Default"))
        .ok_or_else(|| io::Error::other("无法确定本机用户目录"))
}

// The supervisor and the desktop can inherit different temporary directories.
pub fn artifact_root() -> io::Result<PathBuf> {
    #[cfg(unix)]
    let root = PathBuf::from("/tmp");
    #[cfg(windows)]
    let root = data_directory()?;
    #[cfg(windows)]
    fs::create_dir_all(&root)?;
    crate::canonicalize(root)
}

pub fn create_private_dir(path: &Path) -> io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        fs::DirBuilder::new().mode(0o700).create(path)
    }
    #[cfg(windows)]
    fs::create_dir(path)
}

pub fn make_readonly(path: &Path) -> io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o444))
    }
    #[cfg(windows)]
    {
        let mut permissions = path.metadata()?.permissions();
        permissions.set_readonly(true);
        fs::set_permissions(path, permissions)
    }
}

#[cfg(unix)]
pub use std::os::unix::fs::symlink as symlink_file;
#[cfg(windows)]
pub use std::os::windows::fs::symlink_file;

// Only fall back when the OS explicitly denies the symlink privilege.
pub fn link_files(
    source: &Path,
    current: &Path,
    archive: &Path,
    snapshot: &Path,
) -> io::Result<bool> {
    match symlink_file(source, current) {
        Ok(()) => symlink_file(archive, snapshot).map(|_| true),
        #[cfg(windows)]
        Err(error)
            if error.raw_os_error()
                == Some(windows_sys::Win32::Foundation::ERROR_PRIVILEGE_NOT_HELD as i32) =>
        {
            Ok(false)
        }
        Err(error) => Err(error),
    }
}

pub fn valid_filename(name: &str) -> bool {
    #[cfg(windows)]
    {
        // Exclude alternate data streams and DOS devices, including e.g. CON.txt.
        let stem = name
            .split('.')
            .next()
            .unwrap_or_default()
            .trim_end()
            .to_uppercase();
        if name.contains([':', '<', '>', '"', '|', '?', '*'])
            || name.ends_with([' ', '.'])
            || matches!(
                stem.as_str(),
                "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
            )
            || ["COM", "LPT"].iter().any(|prefix| {
                stem.strip_prefix(prefix)
                    .is_some_and(|n| n.chars().count() == 1 && "123456789¹²³".contains(n))
            })
        {
            return false;
        }
    }
    !name.is_empty()
        && !matches!(name, "." | "..")
        && !name.contains(['/', '\\'])
        && !name.chars().any(char::is_control)
}

// Check the opened handle so swapping a file for a link cannot change what we read.
fn open_regular(path: &Path) -> io::Result<(File, bool)> {
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    let (file, ordinary, links) = {
        use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
        let file = options
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(path)?;
        let meta = file.metadata()?;
        (file, meta.is_file(), meta.nlink())
    };
    #[cfg(windows)]
    let (file, ordinary, links) = {
        use std::os::windows::{fs::OpenOptionsExt, io::AsRawHandle};
        use windows_sys::Win32::Storage::FileSystem::{
            BY_HANDLE_FILE_INFORMATION, FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_OPEN_REPARSE_POINT,
            GetFileInformationByHandle,
        };
        let file = options
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
            .open(path)?;
        let mut info = BY_HANDLE_FILE_INFORMATION::default();
        if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } == 0 {
            return Err(io::Error::last_os_error());
        }
        let ordinary =
            file.metadata()?.is_file() && info.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT == 0;
        (file, ordinary, info.nNumberOfLinks)
    };
    if !ordinary {
        return Err(io::Error::other("请选择普通文件"));
    }
    Ok((file, links == 1))
}

pub fn open_source(path: &Path) -> io::Result<File> {
    open_regular(path).map(|(file, _)| file)
}

pub fn open_attachment(path: &Path) -> io::Result<File> {
    let (file, independent) = open_regular(path)?;
    if !independent {
        return Err(io::Error::other("验收附件必须是独立普通文件"));
    }
    Ok(file)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn attachments_require_a_single_regular_file() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("日志.txt");
        fs::write(&file, b"ok").unwrap();
        open_attachment(&file).unwrap();
        assert!(open_attachment(dir.path()).is_err());
        let alias = dir.path().join("alias.txt");
        if symlink_file(&file, &alias).is_ok() {
            assert!(open_attachment(&alias).is_err());
        }
        fs::hard_link(&file, dir.path().join("other.txt")).unwrap();
        assert!(open_attachment(&file).is_err());
        for name in ["", "..", "./log", r"sub\log"] {
            assert!(!valid_filename(name));
        }
        #[cfg(windows)]
        for name in ["nul.txt", "COM1", "log:stream", "trailing."] {
            assert!(!valid_filename(name));
        }
    }
}
