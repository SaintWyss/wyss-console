//! Starting programs: quietly behind the window, detached from it, or shut in a box of their own;
//! and what the system says about the ones that are running.
use super::fd::{AsRawFd, FromRawFd, RawFd};
use crate::win::{nt, wide};
use std::{
    collections::HashMap,
    ffi::c_void,
    fs::File,
    io,
    os::windows::process::CommandExt,
    path::Path,
    process::Command,
    ptr::{null, null_mut},
};
use windows_sys::Win32::{
    Foundation::{CloseHandle, HANDLE, HANDLE_FLAG_INHERIT, INVALID_HANDLE_VALUE, SetHandleInformation, WAIT_OBJECT_0},
    Security::{
        FreeSid, GetTokenInformation, Isolation::DeriveAppContainerSidFromAppContainerName, PSID, SECURITY_ATTRIBUTES, SECURITY_CAPABILITIES,
        TOKEN_QUERY, TokenIsAppContainer,
    },
    System::{
        Console::SetConsoleCtrlHandler,
        Diagnostics::ToolHelp::{CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS},
        JobObjects::{
            CreateJobObjectW, IsProcessInJob, JOB_OBJECT_LIMIT_ACTIVE_PROCESS, JOB_OBJECT_LIMIT_DIE_ON_UNHANDLED_EXCEPTION, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
            JOB_OBJECT_LIMIT_PROCESS_MEMORY, JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation, QueryInformationJobObject,
            SetInformationJobObject,
        },
        Pipes::CreatePipe,
        Threading::{
            CREATE_BREAKAWAY_FROM_JOB, CREATE_NO_WINDOW, CREATE_UNICODE_ENVIRONMENT, CreateProcessW, DETACHED_PROCESS,
            DeleteProcThreadAttributeList, EXTENDED_STARTUPINFO_PRESENT, GetCurrentProcess, GetProcessMitigationPolicy, INFINITE,
            InitializeProcThreadAttributeList, LPPROC_THREAD_ATTRIBUTE_LIST, OpenProcess, OpenProcessToken, PROC_THREAD_ATTRIBUTE_CHILD_PROCESS_POLICY,
            PROC_THREAD_ATTRIBUTE_HANDLE_LIST, PROC_THREAD_ATTRIBUTE_JOB_LIST, PROC_THREAD_ATTRIBUTE_MITIGATION_POLICY,
            PROC_THREAD_ATTRIBUTE_SECURITY_CAPABILITIES, PROCESS_INFORMATION, PROCESS_QUERY_LIMITED_INFORMATION, ProcessSystemCallDisablePolicy,
            STARTF_USESTDHANDLES, STARTUPINFOEXW, TerminateProcess, UpdateProcThreadAttribute, WaitForSingleObject,
        },
    },
};

/// A command that runs behind the window: without this every console program would flash one.
pub fn quiet(command: &mut Command) -> &mut Command {
    command.creation_flags(CREATE_NO_WINDOW)
}

/// Starts `command` so that it outlives this process and its console. It is not given a process
/// group of its own: that turns Ctrl+C off in everything it starts later.
pub fn spawn_detached(command: &mut Command) -> io::Result<std::process::Child> {
    command
        .creation_flags(DETACHED_PROCESS | CREATE_BREAKAWAY_FROM_JOB)
        .spawn()
        // A job that forbids leaving it: start inside it.
        .or_else(|_| command.creation_flags(DETACHED_PROCESS).spawn())
}

/// Turns Ctrl+C back on when whoever started this process had it off: the setting is inherited by
/// every program in every terminal.
pub fn hear_ctrl_c() {
    // SAFETY: a null handler means the flag itself.
    unsafe { SetConsoleCtrlHandler(None, 0) };
}

struct Owned(HANDLE);
// SAFETY: a process or job handle may be used from any thread.
unsafe impl Send for Owned {}
impl Drop for Owned {
    fn drop(&mut self) {
        // SAFETY: this value owns the handle.
        unsafe { CloseHandle(self.0) };
    }
}

/// A program shut in a box: no files, no network and no window system of the user (an app
/// container with no capabilities), no process of its own, a memory ceiling, and gone when this
/// process goes. The two pipes are all it is given.
pub struct Boxed {
    pub input: File,
    pub output: File,
    process: Owned,
    _job: Owned,
    pid: u32,
}
/// What is left of a [`Boxed`] once its pipes are taken.
pub struct BoxedHandle(Owned, Owned, u32);
impl Boxed {
    pub fn split(self) -> (File, File, BoxedHandle) {
        (self.input, self.output, BoxedHandle(self.process, self._job, self.pid))
    }
}
impl BoxedHandle {
    pub fn id(&self) -> u32 {
        self.2
    }
    pub fn kill(&self) {
        // SAFETY: the handle is open.
        unsafe { TerminateProcess(self.0.0, 1) };
    }
    pub fn wait(&self) {
        // SAFETY: the handle is open.
        unsafe { WaitForSingleObject(self.0.0, INFINITE) };
    }
    pub fn ended(&self) -> bool {
        // SAFETY: the handle is open.
        unsafe { WaitForSingleObject(self.0.0, 0) == WAIT_OBJECT_0 }
    }
}

/// The container the box runs in. Its identity comes from the name alone: nothing is registered.
const CONTAINER: &str = "WyssConsole.Screen";

struct Sid(PSID);
impl Drop for Sid {
    fn drop(&mut self) {
        // SAFETY: allocated by the system for this caller.
        unsafe { FreeSid(self.0) };
    }
}
fn container() -> io::Result<Sid> {
    let mut sid: PSID = null_mut();
    // SAFETY: a NUL-terminated name in, a SID this frees out.
    let code = unsafe { DeriveAppContainerSidFromAppContainerName(wide(CONTAINER).as_ptr(), &mut sid) };
    if code < 0 { Err(io::Error::other(format!("app container: {code:#x}"))) } else { Ok(Sid(sid)) }
}

const BOX_LIMITS: u32 =
    JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE | JOB_OBJECT_LIMIT_ACTIVE_PROCESS | JOB_OBJECT_LIMIT_PROCESS_MEMORY | JOB_OBJECT_LIMIT_DIE_ON_UNHANDLED_EXCEPTION;

fn job(memory: usize) -> io::Result<Owned> {
    // SAFETY: an unnamed job, then a local structure of the size passed.
    unsafe {
        let job = CreateJobObjectW(null(), null());
        if job.is_null() {
            return Err(io::Error::last_os_error());
        }
        let job = Owned(job);
        let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        limits.BasicLimitInformation.LimitFlags = BOX_LIMITS;
        limits.BasicLimitInformation.ActiveProcessLimit = 1;
        limits.ProcessMemoryLimit = memory;
        if SetInformationJobObject(job.0, JobObjectExtendedLimitInformation, (&raw const limits).cast(), size_of_val(&limits) as u32) == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(job)
    }
}

/// (read end, write end); the end the child gets is the one that can be inherited.
fn pipe(child_reads: bool) -> io::Result<(File, File)> {
    let (mut r, mut w): (HANDLE, HANDLE) = (null_mut(), null_mut());
    let inherit = SECURITY_ATTRIBUTES { nLength: size_of::<SECURITY_ATTRIBUTES>() as u32, lpSecurityDescriptor: null_mut(), bInheritHandle: 0 };
    // SAFETY: out pointers to locals; both handles are owned right away.
    unsafe {
        if CreatePipe(&mut r, &mut w, &inherit, 256 * 1024) == 0 {
            return Err(io::Error::last_os_error());
        }
        SetHandleInformation(if child_reads { r } else { w }, HANDLE_FLAG_INHERIT, HANDLE_FLAG_INHERIT);
        let own = |h: HANDLE| File::from_raw_fd(h as isize as RawFd);
        Ok((own(r), own(w)))
    }
}

static WIN32K_DISABLED: u64 = 1 << 28;
static CHILD_PROCESS_RESTRICTED: u32 = 1;

pub fn spawn_boxed(exe: &Path, arguments: &[&str], memory: usize) -> io::Result<Boxed> {
    let sid = container()?;
    let job = job(memory)?;
    let (child_in, input) = pipe(true)?;
    let (output, child_out) = pipe(false)?;
    let handles = [nt::handle(child_in.as_raw_fd()), nt::handle(child_out.as_raw_fd())];
    let capabilities = SECURITY_CAPABILITIES { AppContainerSid: sid.0, ..SECURITY_CAPABILITIES::default() };
    // The program is ours and the arguments are words without spaces or quotes.
    if arguments.iter().any(|a| a.is_empty() || a.contains([' ', '"', '\\'])) {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let mut line = wide(format!("wyss-screen {}", arguments.join(" ")));
    let system = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into());
    // Nothing of the user's environment; the system folder is what the loader itself needs.
    let environment: Vec<u16> = format!("SystemRoot={system}\0\0").encode_utf16().collect();

    let mut size = 0;
    // SAFETY: the first call only reports the size; the list is then built in a buffer of that
    // size and every value it points to outlives `CreateProcessW`.
    unsafe {
        InitializeProcThreadAttributeList(null_mut(), 5, 0, &mut size);
        let mut buffer = vec![0_u64; size.div_ceil(8)];
        let list: LPPROC_THREAD_ATTRIBUTE_LIST = buffer.as_mut_ptr().cast();
        if InitializeProcThreadAttributeList(list, 5, 0, &mut size) == 0 {
            return Err(io::Error::last_os_error());
        }
        let result = (|| {
            let set = |what: u32, value: *const c_void, size: usize| {
                if UpdateProcThreadAttribute(list, 0, what as usize, value, size, null_mut(), null()) == 0 {
                    Err(io::Error::last_os_error())
                } else {
                    Ok(())
                }
            };
            set(PROC_THREAD_ATTRIBUTE_SECURITY_CAPABILITIES, (&raw const capabilities).cast(), size_of_val(&capabilities))?;
            set(PROC_THREAD_ATTRIBUTE_HANDLE_LIST, handles.as_ptr().cast(), size_of_val(&handles))?;
            set(PROC_THREAD_ATTRIBUTE_JOB_LIST, (&raw const job.0).cast(), size_of::<HANDLE>())?;
            set(PROC_THREAD_ATTRIBUTE_MITIGATION_POLICY, (&raw const WIN32K_DISABLED).cast(), 8)?;
            set(PROC_THREAD_ATTRIBUTE_CHILD_PROCESS_POLICY, (&raw const CHILD_PROCESS_RESTRICTED).cast(), 4)?;
            let mut start = STARTUPINFOEXW { lpAttributeList: list, ..STARTUPINFOEXW::default() };
            start.StartupInfo.cb = size_of::<STARTUPINFOEXW>() as u32;
            start.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
            start.StartupInfo.hStdInput = handles[0];
            start.StartupInfo.hStdOutput = handles[1];
            let mut made = PROCESS_INFORMATION::default();
            let ok = CreateProcessW(
                wide(exe).as_ptr(),
                line.as_mut_ptr(),
                null(),
                null(),
                1,
                DETACHED_PROCESS | EXTENDED_STARTUPINFO_PRESENT | CREATE_UNICODE_ENVIRONMENT,
                environment.as_ptr().cast(),
                wide(format!(r"{system}\System32")).as_ptr(),
                (&raw const start).cast(),
                &mut made,
            );
            if ok == 0 {
                return Err(io::Error::last_os_error());
            }
            CloseHandle(made.hThread);
            Ok((Owned(made.hProcess), made.dwProcessId))
        })();
        DeleteProcThreadAttributeList(list);
        let (process, pid) = result?;
        Ok(Boxed { input, output, process, _job: job, pid })
    }
}

/// What this process can prove about the box it is in, asked of the system itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Shut {
    /// In an app container: no file, network or object of the user is reachable.
    pub container: bool,
    /// In a job with a memory ceiling.
    pub limits: bool,
    /// May not have a second process.
    pub alone: bool,
    /// The window system's calls are off.
    pub no_window_calls: bool,
}
pub fn shut() -> Shut {
    let mut out = Shut::default();
    // SAFETY: local buffers of the sizes passed; the token is closed.
    unsafe {
        let mut token: HANDLE = null_mut();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) != 0 {
            let (mut inside, mut n) = (0_u32, 0_u32);
            out.container = GetTokenInformation(token, TokenIsAppContainer, (&raw mut inside).cast(), 4, &mut n) != 0 && inside != 0;
            CloseHandle(token);
        }
        let mut in_job = 0;
        let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        if IsProcessInJob(GetCurrentProcess(), null_mut(), &mut in_job) != 0
            && in_job != 0
            && QueryInformationJobObject(null_mut(), JobObjectExtendedLimitInformation, (&raw mut limits).cast(), size_of_val(&limits) as u32, null_mut()) != 0
        {
            let flags = limits.BasicLimitInformation.LimitFlags;
            out.limits = flags & JOB_OBJECT_LIMIT_PROCESS_MEMORY != 0 && limits.ProcessMemoryLimit > 0;
            out.alone = flags & JOB_OBJECT_LIMIT_ACTIVE_PROCESS != 0 && limits.BasicLimitInformation.ActiveProcessLimit == 1;
        }
        let mut policy = 0_u32;
        out.no_window_calls =
            GetProcessMitigationPolicy(GetCurrentProcess(), ProcessSystemCallDisablePolicy, (&raw mut policy).cast(), 4) != 0 && policy & 1 != 0;
    }
    out
}

/// One running process.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Running {
    pub parent: u32,
    pub name: String,
}
/// Every running process by its number.
pub fn running() -> HashMap<u32, Running> {
    let mut out = HashMap::new();
    // SAFETY: the snapshot is closed; the entry is a local with its size set.
    unsafe {
        let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snapshot == INVALID_HANDLE_VALUE {
            return out;
        }
        let snapshot = Owned(snapshot);
        let mut entry = PROCESSENTRY32W { dwSize: size_of::<PROCESSENTRY32W>() as u32, ..PROCESSENTRY32W::default() };
        let mut more = Process32FirstW(snapshot.0, &mut entry) != 0;
        while more {
            let len = entry.szExeFile.iter().position(|c| *c == 0).unwrap_or(entry.szExeFile.len());
            let name = String::from_utf16_lossy(&entry.szExeFile[..len]);
            out.insert(entry.th32ProcessID, Running { parent: entry.th32ParentProcessID, name });
            more = Process32NextW(snapshot.0, &mut entry) != 0;
        }
    }
    out
}

/// `root` and everything it started that is still running; `None` when `root` is gone. A process
/// number is reused, so a child older than its supposed parent is not one of its own.
pub fn tree(root: u32) -> Option<Vec<u32>> {
    let all = running();
    all.contains_key(&root).then(|| {
        let mut out = vec![root];
        let mut i = 0;
        while i < out.len() {
            let parent = out[i];
            let born = times(parent).map_or(0, |t| t.0);
            let children: Vec<u32> = all
                .iter()
                .filter(|(pid, p)| p.parent == parent && !out.contains(pid) && times(**pid).is_some_and(|t| t.0 >= born))
                .map(|(pid, _)| *pid)
                .collect();
            out.extend(children);
            i += 1;
        }
        out
    })
}

fn query<T>(pid: u32, ask: impl FnOnce(HANDLE) -> Option<T>) -> Option<T> {
    // SAFETY: the handle is owned right away.
    let process = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
    if process.is_null() {
        return None;
    }
    let process = Owned(process);
    ask(process.0)
}

/// (created, processor time used), in 100 ns units.
pub fn times(pid: u32) -> Option<(u64, u64)> {
    use windows_sys::Win32::{Foundation::FILETIME, System::Threading::GetProcessTimes};
    query(pid, |h| {
        let mut t = [FILETIME::default(); 4];
        let [created, exited, kernel, user] = &mut t;
        // SAFETY: four local structures.
        if unsafe { GetProcessTimes(h, created, exited, kernel, user) } == 0 {
            return None;
        }
        let n = |t: &FILETIME| u64::from(t.dwHighDateTime) << 32 | u64::from(t.dwLowDateTime);
        Some((n(created), n(kernel) + n(user)))
    })
}

/// Resident memory in bytes.
pub fn memory(pid: u32) -> Option<u64> {
    #[repr(C)]
    #[derive(Default)]
    struct Counters {
        size: u32,
        faults: u32,
        peak: usize,
        resident: usize,
        rest: [usize; 6],
    }
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn K32GetProcessMemoryInfo(process: HANDLE, counters: *mut Counters, size: u32) -> i32;
    }
    query(pid, |h| {
        let mut c = Counters { size: size_of::<Counters>() as u32, ..Counters::default() };
        let size = c.size;
        // SAFETY: a local structure of the size passed.
        (unsafe { K32GetProcessMemoryInfo(h, &mut c, size) } != 0).then_some(c.resident as u64)
    })
}

/// Ends one process.
pub fn end(pid: u32) -> bool {
    use windows_sys::Win32::System::Threading::PROCESS_TERMINATE;
    // SAFETY: the handle is owned right away.
    unsafe {
        let process = OpenProcess(PROCESS_TERMINATE, 0, pid);
        if process.is_null() {
            return false;
        }
        let process = Owned(process);
        TerminateProcess(process.0, 1) != 0
    }
}
