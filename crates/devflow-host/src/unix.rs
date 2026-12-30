use std::{
    io,
    os::unix::process::CommandExt,
    path::Path,
    process::{Child, Command},
    sync::atomic::{AtomicBool, Ordering},
};

pub fn background_command(path: impl AsRef<Path>) -> Command {
    let mut command = Command::new(path.as_ref());
    command.process_group(0);
    command
}

pub struct ManagedChild {
    pub child: Child,
}

impl ManagedChild {
    pub fn spawn(command: &mut Command) -> io::Result<Self> {
        Ok(Self {
            child: command.process_group(0).spawn()?,
        })
    }

    pub fn stop(&mut self) {
        // Tools may still hold our pipes after the group leader exits. An
        // already-reaped PID that now exists belongs to a different process.
        let pid = self.child.id() as i32;
        let running = matches!(self.child.try_wait(), Ok(None));
        if running || !exists(pid) {
            unsafe {
                libc::kill(-pid, libc::SIGKILL);
            }
        }
        if running {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
}

pub fn user_id() -> u32 {
    unsafe { libc::geteuid() }
}

pub fn owned_by_user(meta: &std::fs::Metadata) -> bool {
    use std::os::unix::fs::MetadataExt;
    meta.uid() == user_id()
}

fn exists(pid: i32) -> bool {
    unsafe {
        libc::kill(pid, 0) == 0 || io::Error::last_os_error().raw_os_error() != Some(libc::ESRCH)
    }
}

pub fn worker_alive(supervisor: u32, group: Option<u32>) -> bool {
    i32::try_from(supervisor).is_ok_and(|pid| pid > 0 && exists(pid))
        || group
            .and_then(|id| i32::try_from(id).ok())
            .is_some_and(|pid| pid > 1 && exists(-pid))
}

#[cfg(target_os = "macos")]
pub fn group_start(pid: u32) -> Option<u64> {
    let mut info = std::mem::MaybeUninit::<libc::proc_bsdinfo>::uninit();
    let size = std::mem::size_of::<libc::proc_bsdinfo>() as i32;
    let read = unsafe {
        libc::proc_pidinfo(
            pid as i32,
            libc::PROC_PIDTBSDINFO,
            0,
            info.as_mut_ptr().cast(),
            size,
        )
    };
    if read != size {
        return None;
    }
    let info = unsafe { info.assume_init() };
    (info.pbi_pgid == pid && info.pbi_pid == pid)
        .then_some(info.pbi_start_tvsec * 1_000_000 + info.pbi_start_tvusec)
}

#[cfg(target_os = "linux")]
pub fn group_start(pid: u32) -> Option<u64> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    // comm can contain spaces and closing parentheses. The suffix starts at field 3.
    let (_, rest) = stat.rsplit_once(')')?;
    let mut fields = rest.split_whitespace();
    let group: u32 = fields.nth(2)?.parse().ok()?;
    if group != pid {
        return None;
    }
    fields.nth(16)?.parse().ok()
}

pub fn stop_orphan(group: u32, start: u64) {
    if group > 1 && group <= i32::MAX as u32 && group_start(group) == Some(start) {
        unsafe {
            libc::kill(-(group as i32), libc::SIGKILL);
        }
    }
}

static STOP: AtomicBool = AtomicBool::new(false);

extern "C" fn request_stop(_: libc::c_int) {
    STOP.store(true, Ordering::Relaxed);
}

pub struct ParentWatch(u32);

impl ParentWatch {
    pub fn new(parent: u32) -> io::Result<Self> {
        for signal in [libc::SIGINT, libc::SIGTERM, libc::SIGHUP] {
            if unsafe { libc::signal(signal, request_stop as *const () as libc::sighandler_t) }
                == libc::SIG_ERR
            {
                return Err(io::Error::last_os_error());
            }
        }
        Ok(Self(parent))
    }

    pub fn interrupted(&self) -> bool {
        STOP.load(Ordering::Relaxed) || unsafe { libc::getppid() } as u32 != self.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cancel_closes_pipes_held_by_tools_after_cli_exit() {
        use std::{io::Read, process::Stdio, sync::mpsc, time::Duration};
        let mut agent = ManagedChild::spawn(
            Command::new("/bin/sh")
                .args(["-c", "sleep 10 &"])
                .stdout(Stdio::piped()),
        )
        .unwrap();
        let mut stdout = agent.child.stdout.take().unwrap();
        assert!(agent.child.wait().unwrap().success());
        let (sender, receiver) = mpsc::channel();
        std::thread::spawn(move || {
            let _ = sender.send(stdout.read(&mut [0u8]));
        });
        agent.stop();
        assert_eq!(
            receiver
                .recv_timeout(Duration::from_secs(2))
                .unwrap()
                .unwrap(),
            0
        );
    }

    #[test]
    fn cleanup_requires_same_process_instance() {
        let mut agent = ManagedChild::spawn(Command::new("/bin/sleep").arg("15")).unwrap();
        let pid = agent.child.id();
        let start = group_start(pid).unwrap();
        stop_orphan(pid, start.wrapping_add(1));
        assert!(agent.child.try_wait().unwrap().is_none());
        stop_orphan(pid, start);
        assert!(!agent.child.wait().unwrap().success());
    }
}
