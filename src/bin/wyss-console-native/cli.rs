//! Command line of `wyss-console`, as desktop launchers call a terminal:
//!
//! - `-e PROGRAM [ARGS…]` (or `-- PROGRAM [ARGS…]`): run it in a new tab; the tab closes when it ends.
//!   A single argument with spaces (`-e "htop -d 5"`) is taken as a shell line.
//! - `--workdir DIR`, `--working-directory DIR` (also `=DIR`): folder of the new tab.
//! - `--no-terminal`: open the window without creating a tab when there is nothing to restore.
//! - `N` (a number): tabs to open when there is nothing to restore.

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Request {
    pub tabs: Option<usize>,
    pub workdir: Option<String>,
    pub command: Option<Vec<String>>,
    pub no_terminal: bool,
}

impl Request {
    /// Whether it asks for a specific tab (folder or program) rather than just the window.
    pub fn wants_tab(&self) -> bool {
        self.workdir.is_some() || self.command.is_some()
    }
}

/// `args` without the program name.
pub fn parse<S: AsRef<str>>(args: &[S]) -> Result<Request, String> {
    let mut r = Request::default();
    let mut i = 0;
    while i < args.len() {
        let a = args[i].as_ref();
        match a {
            "-e" | "-x" | "--command" | "--" => {
                let rest: Vec<String> = args[i + 1..].iter().map(|s| s.as_ref().to_owned()).collect();
                if rest.is_empty() {
                    return Err(format!("{a} necesita un programa"));
                }
                r.command = Some(rest);
                break;
            }
            "--workdir" | "--working-directory" | "-w" => {
                i += 1;
                let dir = args.get(i).ok_or_else(|| format!("{a} necesita una carpeta"))?;
                r.workdir = Some(dir.as_ref().to_owned());
            }
            "--no-terminal" | "--sin-terminal" => r.no_terminal = true,
            _ => {
                if let Some(dir) = a.strip_prefix("--workdir=").or_else(|| a.strip_prefix("--working-directory=")) {
                    r.workdir = Some(dir.to_owned());
                } else if let Ok(n) = a.parse::<usize>() {
                    r.tabs = Some(n.max(1));
                } else {
                    return Err(format!("opción desconocida: {a}"));
                }
            }
        }
        i += 1;
    }
    Ok(r)
}

/// What is typed into the new shell so the program replaces it (`exec`), so the tab closes when the
/// program ends. Each argument is single-quoted, which POSIX shells and fish read the same way.
pub fn typed(command: &[String]) -> Vec<u8> {
    #[cfg(windows)]
    return typed_powershell(command);
    #[cfg(unix)]
    typed_posix(command)
}

/// PowerShell has no `exec`: it leaves when the program does. `&` runs a quoted name, and inside
/// single quotes only the quote itself is written twice.
#[cfg(any(windows, test))]
fn typed_powershell(command: &[String]) -> Vec<u8> {
    let line = if command.len() == 1 && command[0].contains(char::is_whitespace) && !std::path::Path::new(&command[0]).is_file() {
        command[0].clone()
    } else {
        // PowerShell takes the typographic quotes as quotes too.
        let quote = |a: &String| {
            let inside: String = a.chars().flat_map(|c| std::iter::repeat_n(c, if matches!(c, '\'' | '‘' | '’' | '‚' | '‛') { 2 } else { 1 })).collect();
            format!("'{inside}'")
        };
        format!("& {}", command.iter().map(quote).collect::<Vec<_>>().join(" "))
    };
    format!("{line}; exit\r").into_bytes()
}

#[cfg(unix)]
fn typed_posix(command: &[String]) -> Vec<u8> {
    let line = if command.len() == 1 && command[0].contains(char::is_whitespace) {
        command[0].clone()
    } else {
        command.iter().map(|a| quote(a)).collect::<Vec<_>>().join(" ")
    };
    format!("exec {line}\r").into_bytes()
}

#[cfg(unix)]
fn quote(a: &str) -> String {
    if !a.is_empty() && a.chars().all(|c| c.is_ascii_alphanumeric() || "-_./=:,+@%".contains(c)) {
        return a.to_owned();
    }
    // fish reads backslash escapes inside single quotes and sh does not: write each one outside them.
    let mut out = String::from("'");
    for c in a.chars() {
        match c {
            '\'' => out.push_str(r"'\''"),
            '\\' => out.push_str(r"'\\'"),
            c => out.push(c),
        }
    }
    out.push('\'');
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The quoted word reaches the program unchanged in the shells it is typed into.
    #[cfg(unix)]
    #[test]
    fn a_quoted_argument_reads_the_same_in_sh_and_fish() {
        for arg in [r"a\\b", r"\\server\share", r"end\", "it's", r"\'", "$HOME `id`", "two  words"] {
            let line = format!("printf %s {}", quote(arg));
            for shell in ["sh", "fish"] {
                let mut command = std::process::Command::new(shell);
                if shell == "fish" {
                    command.arg("--no-config");
                }
                // fish may not be installed where this runs; sh always is.
                let Ok(out) = command.args(["-c", &line]).output() else { continue };
                assert_eq!(String::from_utf8_lossy(&out.stdout), arg, "{shell}: {line}");
            }
        }
    }

    #[test]
    fn a_program_typed_into_powershell_keeps_its_words() {
        let typed = |words: &[&str]| String::from_utf8(typed_powershell(&words.iter().map(|w| (*w).to_owned()).collect::<Vec<_>>())).unwrap();
        assert_eq!(typed(&[r"C:\Program Files\x.exe", "it's $HOME"]), "& 'C:\\Program Files\\x.exe' 'it''s $HOME'; exit\r");
        assert_eq!(typed(&["a’; calc"]), "a’; calc; exit\r", "one word with spaces is a line of the shell");
        assert_eq!(typed(&["x", "a’; calc"]), "& 'x' 'a’’; calc'; exit\r");
    }

    #[test]
    fn nothing_is_the_default_window() {
        assert_eq!(parse::<&str>(&[]).unwrap(), Request::default());
        assert!(!Request::default().wants_tab());
    }

    #[test]
    fn dash_e_takes_the_rest_as_the_program() {
        let r = parse(&["--workdir", "/tmp", "-e", "htop", "-d", "5"]).unwrap();
        assert_eq!(r.workdir.as_deref(), Some("/tmp"));
        assert_eq!(r.command, Some(vec!["htop".into(), "-d".into(), "5".into()]));
        assert!(r.wants_tab());
        assert_eq!(parse(&["--", "ls", "-e"]).unwrap().command, Some(vec!["ls".into(), "-e".into()]));
    }

    #[test]
    fn workdir_forms_and_flags() {
        assert_eq!(parse(&["--working-directory=/a b"]).unwrap().workdir.as_deref(), Some("/a b"));
        assert_eq!(parse(&["-w", "/x"]).unwrap().workdir.as_deref(), Some("/x"));
        let r = parse(&["--no-terminal", "3"]).unwrap();
        assert!(r.no_terminal && r.tabs == Some(3));
    }

    #[test]
    fn bad_input_is_refused() {
        assert!(parse(&["-e"]).is_err());
        assert!(parse(&["--workdir"]).is_err());
        assert!(parse(&["--rara"]).is_err());
    }

    #[test]
    #[cfg_attr(windows, ignore = "a fixture of Linux: a shell script, a POSIX path or permission bits")]
    fn typed_quotes_each_argument_and_execs() {
        assert_eq!(typed(&["htop".into()]), b"exec htop\r");
        assert_eq!(typed(&["echo".into(), "it's a b".into()]), b"exec echo 'it'\\''s a b'\r");
        assert_eq!(typed(&["htop -d 5".into()]), b"exec htop -d 5\r");
        assert_eq!(typed(&["printf".into(), "".into()]), b"exec printf ''\r");
    }
}
