//! Process-level helpers shared by the worker processes VFS starts (the extraction worker,
//! VFS-2 R5, and the embedding worker, VFS-29 R16): background priority, and on Windows a job
//! object with a memory limit and no console window. No extractor dependency, so any worker
//! binary can use them.

/// Lowest CPU and I/O priority available without administrator rights, for the whole
/// worker process (VFS-2 R5).
pub fn enter_background_priority() {
    #[cfg(target_os = "macos")]
    unsafe {
        // Darwin background band: throttled CPU and disk I/O for every thread.
        libc::setpriority(libc::PRIO_DARWIN_PROCESS, 0, libc::PRIO_DARWIN_BG);
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    unsafe {
        libc::setpriority(libc::PRIO_PROCESS, 0, 19);
    }
    #[cfg(windows)]
    unsafe {
        use windows_sys::Win32::System::Threading::{
            GetCurrentProcess, SetPriorityClass, IDLE_PRIORITY_CLASS, PROCESS_MODE_BACKGROUND_BEGIN,
        };
        // Background mode for I/O and memory priority, then the idle class for CPU.
        SetPriorityClass(GetCurrentProcess(), PROCESS_MODE_BACKGROUND_BEGIN);
        SetPriorityClass(GetCurrentProcess(), IDLE_PRIORITY_CLASS);
    }
}

/// Puts this process below every program in use, but not where the OS starves it: for long
/// computation that its caller already paces. The macOS background band confines a process to
/// the efficiency cores, four times slower at the same work (VFS-67), so there it takes the
/// lowest CPU priority and the throttled disk I/O of that band, and keeps every core.
pub fn enter_low_priority() {
    #[cfg(target_os = "macos")]
    // SAFETY: only changes the CPU priority and the disk policy of this process.
    unsafe {
        libc::setpriority(libc::PRIO_PROCESS, 0, LOWEST_NICE);
        setiopolicy_np(IOPOL_TYPE_DISK, IOPOL_SCOPE_PROCESS, IOPOL_THROTTLE);
    }
    #[cfg(not(target_os = "macos"))]
    enter_background_priority();
}

/// Whether the OS reports the state `enter_low_priority` sets. Only for a process that called
/// it: on Windows, asking turns background mode on (see `background_priority`).
pub fn has_low_priority() -> bool {
    #[cfg(target_os = "macos")]
    // SAFETY: plain queries of this process's own CPU priority and disk policy.
    unsafe {
        libc::getpriority(libc::PRIO_PROCESS, 0) == LOWEST_NICE
            && getiopolicy_np(IOPOL_TYPE_DISK, IOPOL_SCOPE_PROCESS) == IOPOL_THROTTLE
            && !background_priority().0
    }
    #[cfg(not(target_os = "macos"))]
    {
        background_priority().0
    }
}

// <sys/resource.h>
#[cfg(target_os = "macos")]
const LOWEST_NICE: libc::c_int = 20; // PRIO_MAX
#[cfg(target_os = "macos")]
const IOPOL_TYPE_DISK: libc::c_int = 0;
#[cfg(target_os = "macos")]
const IOPOL_SCOPE_PROCESS: libc::c_int = 0;
#[cfg(target_os = "macos")]
const IOPOL_THROTTLE: libc::c_int = 3;
#[cfg(target_os = "macos")]
extern "C" {
    fn setiopolicy_np(iotype: libc::c_int, scope: libc::c_int, policy: libc::c_int) -> libc::c_int;
    fn getiopolicy_np(iotype: libc::c_int, scope: libc::c_int) -> libc::c_int;
}

/// The OS's own report of this process's priority (VFS-2 AC-23): whether it is in the
/// background band, and the raw value read (macOS `getpriority(PRIO_DARWIN_PROCESS)`, Linux
/// nice, Windows priority class), for diagnosis. On Windows the band means the idle class
/// with background mode on; background mode is read back by asking for it again, which the
/// OS refuses with `ERROR_PROCESS_MODE_ALREADY_BACKGROUND` while it is on.
pub fn background_priority() -> (bool, i64) {
    #[cfg(target_os = "macos")]
    // SAFETY: plain query of this process's own priority.
    unsafe {
        let p = libc::getpriority(libc::PRIO_DARWIN_PROCESS, 0);
        (p != 0, p as i64)
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    // SAFETY: plain query of this process's own priority.
    unsafe {
        let p = libc::getpriority(libc::PRIO_PROCESS, 0);
        (p == 19, p as i64)
    }
    #[cfg(windows)]
    // SAFETY: plain queries of this process's own priority; the second call changes nothing
    // when background mode is already on, which is what it detects.
    unsafe {
        use windows_sys::Win32::Foundation::{GetLastError, ERROR_PROCESS_MODE_ALREADY_BACKGROUND};
        use windows_sys::Win32::System::Threading::{
            GetCurrentProcess, GetPriorityClass, SetPriorityClass, IDLE_PRIORITY_CLASS,
            PROCESS_MODE_BACKGROUND_BEGIN,
        };
        let class = GetPriorityClass(GetCurrentProcess());
        let mode_on = SetPriorityClass(GetCurrentProcess(), PROCESS_MODE_BACKGROUND_BEGIN) == 0
            && GetLastError() == ERROR_PROCESS_MODE_ALREADY_BACKGROUND;
        (class == IDLE_PRIORITY_CLASS && mode_on, class as i64)
    }
}

/// Keeps a worker from opening a black console window (#270): the workers are console
/// programs and the desktop app has no console to lend them, so Windows would open one, and
/// closing that window kills the worker.
#[cfg(windows)]
pub fn hide_console(cmd: &mut std::process::Command) {
    use std::os::windows::process::CommandExt;
    use windows_sys::Win32::System::Threading::CREATE_NO_WINDOW;
    cmd.creation_flags(CREATE_NO_WINDOW);
}

#[cfg(windows)]
pub mod job {
    //! A Windows job object that caps a child process's committed memory and kills it with
    //! the job (VFS-2 R18).
    use std::os::windows::io::AsRawHandle;
    use std::process::Child;

    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
    use windows_sys::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JobObjectExtendedLimitInformation,
        SetInformationJobObject, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
        JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE, JOB_OBJECT_LIMIT_PROCESS_MEMORY,
    };

    pub struct Job(HANDLE);

    // SAFETY: a job handle may be used and closed from any thread.
    unsafe impl Send for Job {}

    impl Job {
        /// Creates a job with the limits and puts `child` in it.
        pub fn hold(child: &Child, memory_limit: usize) -> std::io::Result<Job> {
            // SAFETY: plain Win32 calls on handles owned here or by `child`; every pointer
            // refers to a live local of the right type and size.
            unsafe {
                let h = CreateJobObjectW(std::ptr::null(), std::ptr::null());
                if h.is_null() {
                    return Err(std::io::Error::last_os_error());
                }
                let job = Job(h);
                let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
                info.BasicLimitInformation.LimitFlags =
                    JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE | JOB_OBJECT_LIMIT_PROCESS_MEMORY;
                info.ProcessMemoryLimit = memory_limit;
                if SetInformationJobObject(
                    h,
                    JobObjectExtendedLimitInformation,
                    &info as *const _ as *const _,
                    std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
                ) == 0
                {
                    return Err(std::io::Error::last_os_error());
                }
                if AssignProcessToJobObject(h, child.as_raw_handle() as HANDLE) == 0 {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(job)
            }
        }
    }

    impl Drop for Job {
        fn drop(&mut self) {
            // SAFETY: the handle was created by `hold` and is closed exactly once.
            unsafe {
                CloseHandle(self.0);
            }
        }
    }
}
