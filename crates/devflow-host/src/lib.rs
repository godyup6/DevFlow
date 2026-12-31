//! Operating-system services shared by the desktop, CLI, and task runners.
#[cfg(target_os = "macos")]
mod clone_macos;
#[cfg(target_os = "macos")]
pub use clone_macos::share_checkout_file;
mod desktop;
mod files;
#[cfg(unix)]
#[path = "unix.rs"]
mod process;
#[cfg(windows)]
#[path = "windows.rs"]
mod process;
mod tools;

pub use desktop::*;
pub use dunce::canonicalize;
pub use files::*;
pub use process::*;
pub use tools::*;
