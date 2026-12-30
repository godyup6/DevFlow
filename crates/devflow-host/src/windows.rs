use std::{
    io,
    mem::size_of,
    os::windows::{
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
        process::CommandExt,
    },
    path::Path,
    process::{Child, Command},
    ptr::null,
};
use windows_sys::Win32::{
    Foundation::{
        ERROR_INVALID_PARAMETER, HANDLE, INVALID_HANDLE_VALUE, WAIT_OBJECT_0, WAIT_TIMEOUT,
    },
    System::{
        Diagnostics::ToolHelp::{
            CreateToolhelp32Snapshot, TH32CS_SNAPTHREAD, THREADENTRY32, Thread32First, Thread32Next,
        },
        JobObjects::{
            AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
            JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
            SetInformationJobObject, TerminateJobObject,
        },
        Threading::{
            CREATE_NEW_PROCESS_GROUP, CREATE_NO_WINDOW, CREATE_SUSPENDED, OpenProcess, OpenThread,
            PROCESS_SYNCHRONIZE, ResumeThread, THREAD_SUSPEND_RESUME, WaitForSingleObject,
        },
    },
};

const BACKGROUND: u32 = CREATE_NO_WINDOW | CREATE_NEW_PROCESS_GROUP;

pub fn background_command(path: impl AsRef<Path>) -> Command {
    let mut command = Command::new(path.as_ref());
    command.creation_flags(BACKGROUND);
    command
}

// Call only with a newly opened, owned Win32 handle.
fn owned(handle: HANDLE) -> io::Result<OwnedHandle> {
    if handle.is_null() || handle == INVALID_HANDLE_VALUE {
        return Err(io::Error::last_os_error());
    }
    Ok(unsafe { OwnedHandle::from_raw_handle(handle) })
}

pub struct ParentWatch(OwnedHandle);

impl ParentWatch {
    pub fn new(parent: u32) -> io::Result<Self> {
        owned(unsafe { OpenProcess(PROCESS_SYNCHRONIZE, 0, parent) }).map(Self)
    }

    pub fn interrupted(&self) -> bool {
        unsafe { WaitForSingleObject(self.0.as_raw_handle(), 0) != WAIT_TIMEOUT }
    }
}

pub fn worker_alive(supervisor: u32, group: Option<u32>) -> bool {
    // Access denied is not proof of exit. Only release confirmed stale reservations.
    let alive = |pid| match ParentWatch::new(pid) {
        Ok(watch) => unsafe { WaitForSingleObject(watch.0.as_raw_handle(), 0) != WAIT_OBJECT_0 },
        Err(err) => err.raw_os_error() != Some(ERROR_INVALID_PARAMETER as i32),
    };
    alive(supervisor) || group.is_some_and(alive)
}

pub struct ManagedChild {
    pub child: Child,
    job: OwnedHandle,
}

impl ManagedChild {
    pub fn spawn(command: &mut Command) -> io::Result<Self> {
        // The supervisor holds the only job handle. If it dies, Windows closes
        // the handle and terminates the entire tree, including any CLI tools.
        let job = owned(unsafe { CreateJobObjectW(null(), null()) })?;
        let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        if unsafe {
            SetInformationJobObject(
                job.as_raw_handle(),
                JobObjectExtendedLimitInformation,
                (&raw const limits).cast(),
                size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
            )
        } == 0
        {
            return Err(io::Error::last_os_error());
        }

        // Avoid a race where a CLI spawns helpers before the job is assigned.
        let mut child = command
            .creation_flags(BACKGROUND | CREATE_SUSPENDED)
            .spawn()?;
        let result =
            if unsafe { AssignProcessToJobObject(job.as_raw_handle(), child.as_raw_handle()) } == 0
            {
                Err(io::Error::last_os_error())
            } else {
                resume_child(child.id())
            };
        if let Err(error) = result {
            let _ = child.kill();
            let _ = child.wait();
            return Err(error);
        }
        Ok(Self { child, job })
    }

    pub fn stop(&mut self) {
        unsafe {
            TerminateJobObject(self.job.as_raw_handle(), 1);
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

// std::process::Child exposes the process handle but not its initial thread.
fn resume_child(pid: u32) -> io::Result<()> {
    let snapshot = owned(unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0) })?;
    let mut entry = THREADENTRY32 {
        dwSize: size_of::<THREADENTRY32>() as u32,
        ..Default::default()
    };
    let mut found = unsafe { Thread32First(snapshot.as_raw_handle(), &mut entry) };
    while found != 0 {
        if entry.th32OwnerProcessID == pid {
            let thread =
                owned(unsafe { OpenThread(THREAD_SUSPEND_RESUME, 0, entry.th32ThreadID) })?;
            if unsafe { ResumeThread(thread.as_raw_handle()) } == u32::MAX {
                return Err(io::Error::last_os_error());
            }
            return Ok(());
        }
        found = unsafe { Thread32Next(snapshot.as_raw_handle(), &mut entry) };
    }
    Err(io::Error::last_os_error())
}
