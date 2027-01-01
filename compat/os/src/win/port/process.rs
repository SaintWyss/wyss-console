//! Starting programs: quietly behind the window, detached from it, or shut in a box of their own;
//! and what the system says about the ones that are running.
use super::fd::{AsRawFd, FromRawFd, RawFd};
use crate::win::{nt, wide};
use std::{
    collections::HashMap,
    ffi::c_void,
    fs::File,
    io,
    os::windows::{io::AsRawHandle, process::CommandExt},
    path::{Path, PathBuf},
    process::{Child, Command},
    ptr::{null, null_mut},
};
use windows_sys::Win32::{
    Foundation::{CloseHandle, HANDLE, HANDLE_FLAG_INHERIT, INVALID_HANDLE_VALUE, SetHandleInformation, WAIT_OBJECT_0},
    Security::{
        FreeSid, GetTokenInformation, Isolation::{CreateAppContainerProfile, DeriveAppContainerSidFromAppContainerName}, PSID, SECURITY_ATTRIBUTES, SECURITY_CAPABILITIES,
        TOKEN_QUERY, TokenIsAppContainer,
    },
    System::{
        Console::SetConsoleCtrlHandler,
        Diagnostics::ToolHelp::{CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS},
        JobObjects::{
            AssignProcessToJobObject, CreateJobObjectW, IsProcessInJob, TerminateJobObject, JOB_OBJECT_LIMIT_ACTIVE_PROCESS, JOB_OBJECT_LIMIT_DIE_ON_UNHANDLED_EXCEPTION, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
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
///
/// Nor is it given what this process writes to: whoever reads that waits until every copy closes.
pub fn spawn_detached(command: &mut Command) -> io::Result<std::process::Child> {
    for own in [io::stdin().as_raw_handle(), io::stdout().as_raw_handle(), io::stderr().as_raw_handle()] {
        // SAFETY: a handle of this process, or none, which is refused.
        unsafe { SetHandleInformation(own.cast(), HANDLE_FLAG_INHERIT, 0) };
    }
    command
        .creation_flags(DETACHED_PROCESS | CREATE_BREAKAWAY_FROM_JOB)
        .spawn()
        // A job that forbids leaving it: start inside it.
        .or_else(|_| command.creation_flags(DETACHED_PROCESS).spawn())
}

/// Everything one command started, to be ended together, or when this value goes.
pub struct Group(Owned);
// SAFETY: a job handle may be used from any thread.
unsafe impl Sync for Group {}
impl Group {
    pub fn kill(&self) {
        // SAFETY: the handle is open.
        unsafe { TerminateJobObject(self.0.0, 1) };
    }
}
pub fn spawn_group(command: &mut Command) -> io::Result<(Child, Group)> {
    // SAFETY: an unnamed job, then a local structure of the size passed.
    let job = unsafe {
        let job = CreateJobObjectW(null(), null());
        if job.is_null() {
            return Err(io::Error::last_os_error());
        }
        let job = Owned(job);
        let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        if SetInformationJobObject(job.0, JobObjectExtendedLimitInformation, (&raw const limits).cast(), size_of_val(&limits) as u32) == 0 {
            return Err(io::Error::last_os_error());
        }
        job
    };
    let mut child = quiet(command).spawn()?;
    // ponytail: what it starts before this line escapes the group; CREATE_SUSPENDED if it matters.
    // SAFETY: both handles are open.
    if unsafe { AssignProcessToJobObject(job.0, child.as_raw_handle().cast()) } == 0 {
        let error = io::Error::last_os_error();
        // One that has already ended needs no group.
        if child.try_wait()?.is_none() {
            let _ = child.kill();
            let _ = child.wait();
            return Err(error);
        }
    }
    Ok((child, Group(job)))
}

/// A `.cmd` that only starts another program, as npm writes them, replaced by that program: a
/// batch file reads its arguments again as commands, so a brief or a role must never go through
/// one. A batch file of any other shape is refused.
pub fn unshim(program: &Path, mut args: Vec<String>) -> io::Result<(PathBuf, Vec<String>)> {
    let batch = program.extension().is_some_and(|e| e.eq_ignore_ascii_case("cmd") || e.eq_ignore_ascii_case("bat"));
    if !batch {
        return Ok((program.to_owned(), args));
    }
    let refuse = || io::Error::new(io::ErrorKind::Unsupported, "this command is a batch file Wyss cannot start safely");
    let folder = program.parent().ok_or_else(refuse)?;
    let text = std::fs::read_to_string(program)?;
    let target = shim_target(&text).ok_or_else(refuse)?;
    let target = folder.join(target);
    if !target.is_file() {
        return Err(io::ErrorKind::NotFound.into());
    }
    if target.extension().is_some_and(|e| e.eq_ignore_ascii_case("exe")) {
        return Ok((target, args));
    }
    let beside = folder.join("node.exe");
    let node = if beside.is_file() {
        beside
    } else {
        std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default())
            .filter(|dir| dir.is_absolute())
            .map(|dir| dir.join("node.exe"))
            .find(|exe| exe.is_file())
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "node.exe"))?
    };
    args.insert(0, target.to_string_lossy().into_owned());
    Ok((node, args))
}

/// The file of `"%dp0%\…" %*` (or `%~dp0`), when it is a program or a script for Node.
fn shim_target(text: &str) -> Option<PathBuf> {
    let line = text.lines().rfind(|line| line.trim_end().ends_with("%*"))?;
    let quoted = line.split('"').skip(1).step_by(2);
    let inside = quoted.filter_map(|word| ["%dp0%", "%~dp0"].iter().find_map(|here| word.strip_prefix(here))).last()?;
    let inside = Path::new(inside.trim_start_matches(['\\', '/']));
    let plain = inside.components().all(|c| matches!(c, std::path::Component::Normal(_) | std::path::Component::ParentDir));
    let known = inside.extension()?.to_str().is_some_and(|e| matches!(e.to_ascii_lowercase().as_str(), "js" | "mjs" | "cjs" | "exe"));
    (plain && known && !inside.to_str()?.contains('%')).then(|| inside.to_owned())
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
pub struct BoxedHandle(Owned, #[expect(dead_code, reason = "held: closing it ends the job")] Owned, u32);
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

/// The container the box runs in. Windows runs nothing in one
/// that this user has not registered (it answers "file not found"); registering twice is harmless.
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
    let (name, shown) = (wide(CONTAINER), wide("Wyss Console"));
    // SAFETY: NUL-terminated names in, no capabilities, a SID this frees out.
    if unsafe { CreateAppContainerProfile(name.as_ptr(), shown.as_ptr(), shown.as_ptr(), null(), 0, &mut sid) } >= 0 {
        return Ok(Sid(sid));
    }
    // SAFETY: a NUL-terminated name in, a SID this frees out.
    let code = unsafe { DeriveAppContainerSidFromAppContainerName(name.as_ptr(), &mut sid) };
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

/// Runs `exe` in the box. `libraries` are the files beside it that it loads: in an app container a
/// program reads nothing of the user's, its own files included, until they say so.
pub fn spawn_boxed(exe: &Path, libraries: &[&str], arguments: &[&str], memory: usize) -> io::Result<Boxed> {
    let sid = container()?;
    for file in std::iter::once(exe.to_path_buf()).chain(libraries.iter().map(|name| exe.with_file_name(name))) {
        use std::os::windows::fs::OpenOptionsExt;
        const WRITE_DAC: u32 = 0x0004_0000;
        let open = std::fs::OpenOptions::new().access_mode(nt::READ_FACTS | WRITE_DAC).open(file)?;
        crate::win::facts::let_read(nt::handle(open.as_raw_fd()), sid.0)?;
    }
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
    // Of the user's environment, only what Windows itself asks for: it points `LOCALAPPDATA` at the
    // container's own folder, and starts nothing without it.
    let local = std::env::var("LOCALAPPDATA").map_err(io::Error::other)?;
    let environment: Vec<u16> = format!("LOCALAPPDATA={local}\0SystemRoot={system}\0\0").encode_utf16().collect();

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

/// `root` and everything it started that is still running; `None` when `root` is gone.
pub fn tree(root: u32) -> Option<Vec<u32>> {
    tree_in(&running().into_iter().map(|(pid, p)| (pid, p.parent)).collect(), root)
}

/// The same over a list already taken, each process with its parent. A process number is reused,
/// so a child older than its supposed parent is not one of its own.
pub fn tree_in(parents: &HashMap<u32, u32>, root: u32) -> Option<Vec<u32>> {
    parents.contains_key(&root).then(|| {
        let mut out = vec![root];
        let mut i = 0;
        while i < out.len() {
            let parent = out[i];
            let born = times(parent).map_or(0, |t| t.0);
            let children: Vec<u32> = parents
                .iter()
                .filter(|(pid, p)| **p == parent && !out.contains(pid) && times(**pid).is_some_and(|t| t.0 >= born))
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

/// The program a process runs.
pub fn program(pid: u32) -> Option<PathBuf> {
    use std::os::windows::ffi::OsStringExt;
    use windows_sys::Win32::System::Threading::QueryFullProcessImageNameW;
    query(pid, |h| {
        let (mut path, mut size) = ([0_u16; 1024], 1024);
        // SAFETY: a local buffer and its length.
        let ok = unsafe { QueryFullProcessImageNameW(h, 0, path.as_mut_ptr(), &mut size) } != 0;
        ok.then(|| std::ffi::OsString::from_wide(&path[..size as usize]).into())
    })
}

/// The processes that have any of `files` open, as the Restart Manager of Windows tells them.
pub fn holders(files: &[PathBuf]) -> Vec<u32> {
    use windows_sys::Win32::{
        Foundation::ERROR_MORE_DATA,
        System::RestartManager::{CCH_RM_SESSION_KEY, RM_PROCESS_INFO, RmEndSession, RmGetList, RmRegisterResources, RmStartSession},
    };
    let names: Vec<Vec<u16>> = files.iter().map(wide).collect();
    let names: Vec<*const u16> = names.iter().map(|n| n.as_ptr()).collect();
    let (mut session, mut key) = (0, [0_u16; CCH_RM_SESSION_KEY as usize + 1]);
    let mut found: Vec<RM_PROCESS_INFO> = Vec::new();
    // SAFETY: texts ended in zero that outlive the calls, local buffers of the sizes passed, and a
    // session that is always ended. Nothing is asked to close.
    unsafe {
        if RmStartSession(&mut session, 0, key.as_mut_ptr()) != 0 {
            return Vec::new();
        }
        if RmRegisterResources(session, names.len() as u32, names.as_ptr(), 0, null(), 0, null()) == 0 {
            // Another look when somebody else opened one in between.
            for _ in 0..4 {
                let (mut needed, mut count, mut reasons) = (0, found.len() as u32, 0);
                match RmGetList(session, &mut needed, &mut count, found.as_mut_ptr(), &mut reasons) {
                    0 => {
                        found.truncate(count as usize);
                        break;
                    }
                    ERROR_MORE_DATA => found = vec![std::mem::zeroed(); needed as usize + 4],
                    _ => {
                        found.clear();
                        break;
                    }
                }
            }
        }
        RmEndSession(session);
    }
    found.iter().map(|p| p.Process.dwProcessId).filter(|pid| *pid != 0).collect()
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

/// The current folder of a process of this account. Windows has no call for it: it is read where
/// the loader keeps it (`PEB.ProcessParameters.CurrentDirectory`), at the offsets of 64 bits. A
/// 32-bit or finished process, or one of another account, has no answer.
#[cfg(target_pointer_width = "64")]
pub fn cwd(pid: u32) -> Option<PathBuf> {
    use std::os::windows::ffi::OsStringExt;
    use windows_sys::Win32::System::Threading::{PROCESS_QUERY_INFORMATION, PROCESS_VM_READ};
    #[link(name = "ntdll")]
    unsafe extern "system" {
        fn NtQueryInformationProcess(process: HANDLE, class: i32, out: *mut [usize; 6], size: u32, got: *mut u32) -> i32;
    }
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn ReadProcessMemory(process: HANDLE, at: usize, out: *mut std::ffi::c_void, size: usize, got: *mut usize) -> i32;
    }
    const PEB_PARAMETERS: usize = 0x20;
    const CURRENT_DIRECTORY: usize = 0x38;
    // SAFETY: the handle is owned right away; every read is into a local buffer of the size passed.
    unsafe {
        let process = OpenProcess(PROCESS_QUERY_INFORMATION | PROCESS_VM_READ, 0, pid);
        if process.is_null() {
            return None;
        }
        let process = Owned(process);
        let read = |at: usize, out: &mut [u8]| {
            let mut got = 0;
            ReadProcessMemory(process.0, at, out.as_mut_ptr().cast(), out.len(), &mut got) != 0 && got == out.len()
        };
        let word = |at: usize| {
            let mut bytes = [0u8; 8];
            read(at, &mut bytes).then(|| usize::from_le_bytes(bytes))
        };
        let (mut basic, mut got) = ([0usize; 6], 0);
        if NtQueryInformationProcess(process.0, 0, &mut basic, size_of_val(&basic) as u32, &mut got) < 0 {
            return None;
        }
        let parameters = word(basic[1].checked_add(PEB_PARAMETERS)?)?;
        let length = word(parameters.checked_add(CURRENT_DIRECTORY)?)? & 0xffff;
        let text = word(parameters.checked_add(CURRENT_DIRECTORY + 8)?)?;
        let mut bytes = vec![0u8; length];
        if length == 0 || length % 2 != 0 || !read(text, &mut bytes) {
            return None;
        }
        let wide: Vec<u16> = bytes.chunks_exact(2).map(|b| u16::from_le_bytes([b[0], b[1]])).collect();
        let folder = PathBuf::from(std::ffi::OsString::from_wide(&wide));
        // It is kept with a final `\\`; only a drive's own root needs it.
        Some(folder.components().collect())
    }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_shim_names_its_script_and_nothing_else_does() {
        let npm = "@ECHO off\r\nIF EXIST \"%dp0%\\node.exe\" (\r\n)\r\nendLocal & goto #_undefined_# 2>NUL || title %COMSPEC% & \"%_prog%\"  \"%dp0%\\node_modules\\@openai\\codex\\bin\\codex.js\" %*\r\n";
        assert_eq!(shim_target(npm).unwrap(), Path::new(r"node_modules\@openai\codex\bin\codex.js"));
        let exe = "@ECHO off\r\n\"%~dp0\\pkg\\tool.exe\"   %*\r\n";
        assert_eq!(shim_target(exe).unwrap(), Path::new(r"pkg\tool.exe"));
        for other in ["echo %*", "\"%dp0%\\run.cmd\" %*", "\"C:\\x\\a.js\" %*", "\"%dp0%\\%X%.js\" %*", ""] {
            assert_eq!(shim_target(other), None, "{other}");
        }
    }

    #[test]
    fn an_open_file_names_who_has_it() {
        let path = |n: u32| std::env::temp_dir().join(format!("wyss-held-{}-{n}", std::process::id()));
        let held = std::fs::File::create(path(0)).unwrap();
        std::fs::write(path(1), b"x").unwrap();
        let me = std::process::id();
        assert!(holders(&[path(1), path(0)]).contains(&me));
        assert!(!holders(&[path(1)]).contains(&me));
        drop(held);
        assert!(!holders(&[path(0)]).contains(&me));
        for n in 0..2 {
            std::fs::remove_file(path(n)).unwrap();
        }
    }

    #[test]
    fn a_group_ends_with_everything_it_started() {
        let mut command = Command::new("cmd.exe");
        command.args(["/c", "ping -n 30 127.0.0.1 >NUL"]);
        let (mut child, group) = spawn_group(&mut command).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(500));
        let all = tree(child.id()).unwrap();
        assert!(all.len() > 1, "cmd and ping");
        group.kill();
        child.wait().unwrap();
        std::thread::sleep(std::time::Duration::from_millis(200));
        let left = running();
        assert!(all.iter().all(|pid| !left.contains_key(pid)));
    }
}
