//! Installer and uninstaller of Wyss Console, for one user and without an administrator.
//!
//!   WyssConsole-<version>-setup.exe [--quiet]
//!   uninstall.exe --uninstall [--quiet]
//!
//! Each build lives in a folder of its own, because Windows does not let anyone replace a program
//! that runs and the host of the terminals outlives the window. The Start menu names the last one.
#![windows_subsystem = "windows"]

#[cfg(not(windows))]
fn main() {}

#[cfg(windows)]
fn main() {
    let has = |word: &str| std::env::args().any(|a| a == word);
    let quiet = has("--quiet");
    let done = if has("--uninstall") { setup::uninstall(quiet) } else { setup::install(quiet) };
    if let Err(error) = done {
        if !quiet {
            setup::say(&format!("{}\n\n{error}", setup::text("It could not be completed.", "No se pudo completar.")), setup::Kind::Error);
        }
        std::process::exit(1);
    }
}

#[cfg(windows)]
mod setup {
    use std::{
        ffi::c_void,
        fs, io,
        os::windows::{ffi::{OsStrExt, OsStringExt}, process::CommandExt},
        path::{Path, PathBuf},
        process::Command,
        ptr::{null, null_mut},
    };
    use sha2::{Digest, Sha256};
    use windows_sys::{
        Win32::{
            Foundation::{CloseHandle, INVALID_HANDLE_VALUE},
            Globalization::GetUserDefaultUILanguage,
            Security::Isolation::DeleteAppContainerProfile,
            System::{
                Com::{CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree},
                Diagnostics::ToolHelp::{CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS},
                Registry::{HKEY_CURRENT_USER, REG_DWORD, REG_SZ, RegDeleteTreeW, RegSetKeyValueW},
                Threading::{
                    OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE, PROCESS_TERMINATE, QueryFullProcessImageNameW,
                    TerminateProcess, WaitForSingleObject,
                },
            },
            UI::{
                Shell::{FOLDERID_LocalAppData, FOLDERID_Profile, FOLDERID_ProgramFiles, FOLDERID_Programs, SHGetKnownFolderPath},
                WindowsAndMessaging::{IDYES, MB_ICONERROR, MB_ICONINFORMATION, MB_ICONQUESTION, MB_SETFOREGROUND, MB_YESNO, MessageBoxW},
            },
        },
        core::{GUID, HRESULT, PCWSTR},
    };

    /// `bin` and `share` as `package.sh` leaves them, in one file that `tar` of Windows reads.
    static PAYLOAD: &[u8] = include_bytes!(env!("WYSS_PAYLOAD"));
    const VERSION: &str = env!("WYSS_VERSION");
    /// Version and fingerprint of the payload: the name of its folder.
    const BUILD: &str = env!("WYSS_BUILD");
    const NAME: &str = "Wyss Console";
    /// Without a space: agents get paths in here inside command lines.
    const FOLDER: &str = "WyssConsole";
    const KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Uninstall\WyssConsole";
    /// The installer of Handy, which turns into text the voice a phone sends, and its sum: what is
    /// downloaded is that one or nothing. Both change together.
    const HANDY: &str = "https://github.com/cjpais/Handy/releases/download/v0.10.3/Handy_0.10.3_x64-setup.exe";
    const HANDY_SUM: &str = "aefe94ed92b2caa89813827fbc08e230b2809edda9c381a0f7e576353d7d437a";
    const NO_WINDOW: u32 = 0x0800_0000;

    type Result<T> = std::result::Result<T, String>;

    pub enum Kind {
        Info,
        Error,
        Ask,
    }

    pub fn text(english: &'static str, spanish: &'static str) -> &'static str {
        // SAFETY: takes nothing. The low ten bits are the language, 0x0A is Spanish.
        if unsafe { GetUserDefaultUILanguage() } & 0x3ff == 0x0a { spanish } else { english }
    }

    fn wide(s: impl AsRef<std::ffi::OsStr>) -> Vec<u16> {
        s.as_ref().encode_wide().chain([0]).collect()
    }

    /// True for "yes".
    pub fn say(message: &str, kind: Kind) -> bool {
        let style = match kind {
            Kind::Info => MB_ICONINFORMATION,
            Kind::Error => MB_ICONERROR,
            Kind::Ask => MB_ICONQUESTION | MB_YESNO,
        };
        // SAFETY: two texts ended in zero.
        unsafe { MessageBoxW(null_mut(), wide(message).as_ptr(), wide(NAME).as_ptr(), style | MB_SETFOREGROUND) == IDYES }
    }

    fn folder(id: &GUID) -> Result<PathBuf> {
        let mut at = null_mut();
        // SAFETY: out pointer to a local; the text ends in zero and is freed once copied.
        unsafe {
            let code = SHGetKnownFolderPath(id, 0, null_mut(), &mut at);
            let path = (code >= 0).then(|| {
                let length = (0..).take_while(|&i| *at.add(i) != 0).count();
                PathBuf::from(std::ffi::OsString::from_wide(std::slice::from_raw_parts(at, length)))
            });
            CoTaskMemFree(at.cast());
            path.ok_or_else(|| format!("known folder: {code:#x}"))
        }
    }

    fn base() -> Result<PathBuf> {
        Ok(folder(&FOLDERID_LocalAppData)?.join("Programs").join(FOLDER))
    }
    fn shortcut() -> Result<PathBuf> {
        Ok(folder(&FOLDERID_Programs)?.join(format!("{NAME}.lnk")))
    }

    fn at<T>(place: &Path, r: io::Result<T>) -> Result<T> {
        r.map_err(|e| format!("{}: {e}", place.display()))
    }

    /// Removes a folder of a build, unless something in it runs: then nothing in it changes. Its
    /// name goes first, so that a removal cut short never passes for a whole build.
    fn discard(build: &Path) -> io::Result<()> {
        if !running(build).is_empty() {
            return Err(io::ErrorKind::ResourceBusy.into());
        }
        let mut aside = build.as_os_str().to_owned();
        aside.push(".old");
        fs::rename(build, &aside)?;
        fs::remove_dir_all(aside)
    }

    pub fn install(quiet: bool) -> Result<()> {
        let question = format!("{NAME} {VERSION}\n\n{}", text("Install it for your user?", "¿Instalarla para tu usuario?"));
        if !quiet && !say(&question, Kind::Ask) {
            return Ok(());
        }
        let base = base()?;
        at(&base, fs::create_dir_all(&base))?;
        // Only this user changes what is in here, whoever may write in the folders above.
        at(&base, nix::port::fs::set_mode(&base, 0o700))?;
        let program = place(&base)?;
        let own = std::env::current_exe().map_err(|e| e.to_string())?;
        let uninstaller = base.join("uninstall.exe");
        if own != uninstaller {
            at(&uninstaller, fs::copy(&own, &uninstaller))?;
        }
        link(&shortcut()?, &program, &folder(&FOLDERID_Profile)?).map_err(|code| format!("shortcut: {code:#x}"))?;
        register(&base, &program, &uninstaller)?;
        // What an earlier version left, except what still runs: the next install tries again.
        for entry in at(&base, fs::read_dir(&base))?.flatten() {
            if entry.path().is_dir() && entry.file_name() != BUILD {
                let _ = discard(&entry.path());
            }
        }
        if quiet {
            return Ok(());
        }
        // Wyss Console is already in its place: nothing of this takes it away.
        if let Err(error) = handy(&base) {
            say(
                &format!("{}\n\n{error}", text("Handy could not be installed. The rest works without it; you can get it at handy.computer.", "No se pudo instalar Handy. Lo demás anda igual; podés bajarlo de handy.computer.")),
                Kind::Error,
            );
        }
        if running(&base).iter().any(|(_, exe)| exe.ends_with(r"\wyss-console.exe")) {
            say(
                text(
                    "Installed. Close the window that is open and open it again to use this version.",
                    "Instalada. Cerrá la ventana que está abierta y volvé a abrirla para usar esta versión.",
                ),
                Kind::Info,
            );
        } else if say(text("Installed. It is in the Start menu.\n\nOpen it now?", "Instalada. Está en el menú Inicio.\n\n¿Abrirla ahora?"), Kind::Ask) {
            at(&program, Command::new(&program).current_dir(folder(&FOLDERID_Profile)?).spawn())?;
        }
        Ok(())
    }

    /// Offers the speech program when there is none: see `inbox::handy` in `remote/`, which looks in the same places.
    fn handy(base: &Path) -> Result<()> {
        let own = folder(&FOLDERID_LocalAppData)?.join("Handy").join("handy.exe");
        if own.is_file() || folder(&FOLDERID_ProgramFiles)?.join("Handy").join("handy.exe").is_file() {
            return Ok(());
        }
        let question = text(
            "Install Handy too?\n\nIt is a free program that turns into text, on this computer, the voice you send from your phone. Photos and files do not need it.\n\n17 MB are downloaded now, and the voice model you choose afterwards.",
            "¿Instalar también Handy?\n\nEs un programa gratis que pasa a texto, en esta PC, los audios que mandás desde el celular. Las fotos y los archivos no lo necesitan.\n\nSe descargan 17 MB ahora, y después el modelo de voz que elijas.",
        );
        if !say(question, Kind::Ask) {
            return Ok(());
        }
        // In the folder only this user changes, so nobody puts another in its place once checked.
        let file = base.join("handy-setup.exe");
        let done = fetch(&file).and_then(|()| {
            let code = at(&file, Command::new(&file).arg("/S").status())?;
            if code.success() && own.is_file() { Ok(()) } else { Err(format!("Handy: {code}")) }
        });
        let _ = fs::remove_file(&file);
        done?;
        say(
            text(
                "Handy is installed and opens now. Choose a voice model there and wait for it to download: without one, voice does not work.",
                "Handy quedó instalado y se abre ahora. Elegí ahí un modelo de voz que entienda español y esperá a que se descargue: sin modelo, los audios no andan.",
            ),
            Kind::Info,
        );
        at(&own, Command::new(&own).current_dir(folder(&FOLDERID_Profile)?).spawn())?;
        Ok(())
    }

    fn fetch(file: &Path) -> Result<()> {
        let system = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into());
        let curl = Path::new(&system).join(r"System32\curl.exe");
        // With its window: it shows how much is left. Without the owner's settings for it (-q).
        let code = at(&curl, Command::new(&curl).args(["-q", "-fL", "--proto", "=https", "--progress-bar", "--connect-timeout", "20", "--max-time", "900", "-o"]).arg(file).arg(HANDY).status())?;
        if !code.success() {
            return Err(format!("curl: {code}"));
        }
        let sum: String = Sha256::digest(at(file, fs::read(file))?).iter().map(|b| format!("{b:02x}")).collect();
        if sum == HANDY_SUM { Ok(()) } else { Err(text("What was downloaded is not the file expected.", "Lo que se descargó no es el archivo esperado.").into()) }
    }

    /// Leaves this build in its folder, whole or not at all, and says where its window is.
    fn place(base: &Path) -> Result<PathBuf> {
        let home = base.join(BUILD);
        let program = home.join("bin").join("wyss-console.exe");
        if home.exists() && discard(&home).is_err() && program.exists() {
            // This same build is running, so its files are the right ones.
            return Ok(program);
        }
        let (new, packed) = (base.join(format!("{BUILD}.new")), base.join("payload.tar.gz"));
        if new.exists() {
            at(&new, fs::remove_dir_all(&new))?;
        }
        at(&new, fs::create_dir(&new))?;
        at(&packed, fs::write(&packed, PAYLOAD))?;
        let system = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into());
        let tar = Path::new(&system).join(r"System32\tar.exe");
        // Relative names: this `tar` loses the letters outside the code page of the system.
        let out = Command::new(&tar).args(["-xzf", r"..\payload.tar.gz"]).current_dir(&new).creation_flags(NO_WINDOW).output();
        let _ = fs::remove_file(&packed);
        let out = at(&tar, out)?;
        if !out.status.success() {
            let _ = fs::remove_dir_all(&new);
            return Err(format!("tar: {}", String::from_utf8_lossy(&out.stderr).trim()));
        }
        at(&home, fs::rename(&new, &home))?;
        Ok(program)
    }

    fn register(base: &Path, program: &Path, uninstaller: &Path) -> Result<()> {
        let set = |name: &str, kind: u32, data: *const c_void, size: usize| {
            // SAFETY: names ended in zero and `size` bytes at `data`.
            match unsafe { RegSetKeyValueW(HKEY_CURRENT_USER, wide(KEY).as_ptr(), wide(name).as_ptr(), kind, data, size as u32) } {
                0 => Ok(()),
                code => Err(format!("registry: {}", io::Error::from_raw_os_error(code as i32))),
            }
        };
        let remove = format!("\"{}\" --uninstall", uninstaller.display());
        for (name, value) in [
            ("DisplayName", NAME.into()),
            ("DisplayVersion", VERSION.into()),
            ("Publisher", "SaintWyss".into()),
            ("DisplayIcon", program.display().to_string()),
            ("InstallLocation", base.display().to_string()),
            ("QuietUninstallString", format!("{remove} --quiet")),
            ("UninstallString", remove),
        ] {
            let value = wide(value);
            set(name, REG_SZ, value.as_ptr().cast(), value.len() * 2)?;
        }
        let one = 1_u32;
        for name in ["NoModify", "NoRepair"] {
            set(name, REG_DWORD, (&raw const one).cast(), 4)?;
        }
        Ok(())
    }

    /// Processes of any build under `base`, this one apart: number and program in small letters.
    fn running(base: &Path) -> Vec<(u32, String)> {
        let inside = format!("{}\\", base.display()).to_lowercase();
        let mut found = Vec::new();
        // SAFETY: local buffers of the sizes passed; every handle is closed.
        unsafe {
            let all = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
            if all == INVALID_HANDLE_VALUE {
                return found;
            }
            let mut entry = PROCESSENTRY32W { dwSize: size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
            let mut more = Process32FirstW(all, &mut entry);
            while more != 0 {
                let id = entry.th32ProcessID;
                let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, id);
                if !process.is_null() {
                    let (mut path, mut size) = ([0_u16; 1024], 1024);
                    if QueryFullProcessImageNameW(process, 0, path.as_mut_ptr(), &mut size) != 0 {
                        let exe = String::from_utf16_lossy(&path[..size as usize]).to_lowercase();
                        if exe.starts_with(&inside) && id != std::process::id() {
                            found.push((id, exe));
                        }
                    }
                    CloseHandle(process);
                }
                more = Process32NextW(all, &mut entry);
            }
            CloseHandle(all);
        }
        found
    }

    pub fn uninstall(quiet: bool) -> Result<()> {
        let question = text(
            "Remove Wyss Console?\n\nIts open terminals are closed. Your settings and credentials stay.",
            "¿Quitar Wyss Console?\n\nSe cierran sus terminales abiertas. Tus ajustes y credenciales quedan.",
        );
        if !quiet && !say(question, Kind::Ask) {
            return Ok(());
        }
        let base = base()?;
        // More than one look: a window whose host ends starts another.
        for _ in 0..10 {
            let all = running(&base);
            if all.is_empty() {
                break;
            }
            for (id, _) in all {
                // SAFETY: a process of this program; the handle is closed.
                unsafe {
                    let process = OpenProcess(PROCESS_TERMINATE | PROCESS_SYNCHRONIZE, 0, id);
                    if !process.is_null() {
                        TerminateProcess(process, 0);
                        WaitForSingleObject(process, 5000);
                        CloseHandle(process);
                    }
                }
            }
        }
        for entry in at(&base, fs::read_dir(&base))?.flatten() {
            if entry.path().is_dir() {
                at(&entry.path(), discard(&entry.path()))?;
            }
        }
        let link = shortcut()?;
        if link.exists() {
            at(&link, fs::remove_file(&link))?;
        }
        // SAFETY: names ended in zero. The container is the one of `nix::port::process`.
        unsafe {
            DeleteAppContainerProfile(wide("WyssConsole.Screen").as_ptr());
            RegDeleteTreeW(HKEY_CURRENT_USER, wide(KEY).as_ptr());
        }
        if !quiet {
            say(text("Wyss Console was removed.", "Se quitó Wyss Console."), Kind::Info);
        }
        // This program cannot delete itself: a shell does it once it ends. Fixed words only.
        let above = base.parent().ok_or("no folder")?;
        let script = r#"/d /c ping -n 3 127.0.0.1 >nul & del WyssConsole\uninstall.exe & rmdir WyssConsole"#;
        at(above, Command::new("cmd.exe").raw_arg(script).current_dir(above).creation_flags(NO_WINDOW).spawn())?;
        Ok(())
    }

    const SHELL_LINK: GUID = GUID::from_u128(0x00021401_0000_0000_c000_000000000046);
    const I_SHELL_LINK: GUID = GUID::from_u128(0x000214f9_0000_0000_c000_000000000046);
    const I_PERSIST_FILE: GUID = GUID::from_u128(0x0000010b_0000_0000_c000_000000000046);

    /// Method `index` of a COM object, as its header orders them.
    ///
    /// # Safety
    /// `object` is alive and `F` is the type of that method.
    unsafe fn method<F: Copy>(object: *mut c_void, index: usize) -> F {
        // SAFETY: an object starts with the pointer to its table of functions.
        unsafe { (*object.cast::<*const *const c_void>()).add(index).cast::<F>().read() }
    }

    /// Writes a shortcut to `program`, which starts in `start`.
    fn link(place: &Path, program: &Path, start: &Path) -> std::result::Result<(), HRESULT> {
        type Text = unsafe extern "system" fn(*mut c_void, PCWSTR) -> HRESULT;
        type Query = unsafe extern "system" fn(*mut c_void, *const GUID, *mut *mut c_void) -> HRESULT;
        type Save = unsafe extern "system" fn(*mut c_void, PCWSTR, i32) -> HRESULT;
        type Release = unsafe extern "system" fn(*mut c_void) -> u32;
        let ok = |code: HRESULT| if code < 0 { Err(code) } else { Ok(()) };
        // SAFETY: IShellLinkW (SetWorkingDirectory 9, SetPath 20) and IPersistFile (Save 6), both
        // released (2); every text ends in zero.
        unsafe {
            CoInitializeEx(null(), COINIT_APARTMENTTHREADED as u32);
            let (mut link, mut file) = (null_mut(), null_mut());
            ok(CoCreateInstance(&SHELL_LINK, null_mut(), CLSCTX_INPROC_SERVER, &I_SHELL_LINK, &mut link))?;
            let result = ok(method::<Text>(link, 20)(link, wide(program).as_ptr()))
                .and_then(|()| ok(method::<Text>(link, 9)(link, wide(start).as_ptr())))
                .and_then(|()| ok(method::<Query>(link, 0)(link, &I_PERSIST_FILE, &mut file)))
                .and_then(|()| ok(method::<Save>(file, 6)(file, wide(place).as_ptr(), 1)));
            if !file.is_null() {
                method::<Release>(file, 2)(file);
            }
            method::<Release>(link, 2)(link);
            result
        }
    }
}
