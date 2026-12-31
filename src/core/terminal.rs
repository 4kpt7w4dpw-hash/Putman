//! Terminal of the footer: runs one command at a time in the person's shell, in the workspace
//! folder. Folder and variables carry over between commands. Programs that draw a full screen need
//! a real terminal and are not supported.

use std::collections::HashMap;
use std::io::{Read, Write};
use std::path::PathBuf;
use std::process::{ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard};

/// Characters of output kept.
const KEEP: usize = 400_000;
/// Separates what a command prints from the folder and variables it leaves behind.
const MARK: &str = "\u{1}PUTMAN-END\u{1}";

#[derive(Default)]
struct Terminal {
    output: String,
    folder: Option<PathBuf>,
    /// Variables after the last command; empty before the first one.
    env: HashMap<String, String>,
    past: Vec<String>,
    running: Option<(u32, Option<ChildStdin>)>,
    code: Option<i32>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct TerminalView {
    pub output: String,
    pub folder: String,
    pub running: bool,
    /// Exit code of the last command.
    pub code: Option<i32>,
    pub past: Vec<String>,
}

static TERMINAL: Mutex<Option<Terminal>> = Mutex::new(None);
static VERSION: AtomicU64 = AtomicU64::new(0);

fn lock() -> MutexGuard<'static, Option<Terminal>> {
    TERMINAL.lock().unwrap_or_else(|e| e.into_inner())
}

fn with<R>(f: impl FnOnce(&mut Terminal) -> R) -> R {
    let out = f(lock().get_or_insert_default());
    VERSION.fetch_add(1, Ordering::Relaxed);
    out
}

pub fn version() -> u64 {
    VERSION.load(Ordering::Relaxed)
}

pub fn view() -> TerminalView {
    lock().as_ref().map(|t| TerminalView {
        output: t.output.clone(),
        folder: t.folder.as_ref().map(|f| f.display().to_string()).unwrap_or_default(),
        running: t.running.is_some(),
        code: t.code,
        past: t.past.clone(),
    }).unwrap_or_default()
}

pub fn clear() {
    with(|t| t.output.clear());
}

/// Moves to the workspace folder, unless the person already went somewhere.
pub fn start_in(folder: &str) {
    with(|t| if t.folder.is_none() && !folder.is_empty() {
        t.folder = Some(folder.into());
    });
}

fn put(t: &mut Terminal, text: &str) {
    t.output.push_str(text);
    if t.output.len() > KEEP {
        let mut cut = t.output.len() - KEEP;
        while !t.output.is_char_boundary(cut) {
            cut += 1;
        }
        t.output.drain(..cut);
    }
}

/// Removes color and cursor codes. A carriage return starts the line over, as progress bars expect.
pub fn plain(text: &str) -> String {
    let mut out = String::new();
    let mut line = 0;
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\u{1b}' => match chars.next() {
                Some('[') => while let Some(c) = chars.next() {
                    if ('\u{40}'..='\u{7e}').contains(&c) {
                        break;
                    }
                },
                Some(']') => while let Some(c) = chars.next() {
                    if c == '\u{7}' {
                        break;
                    }
                    if c == '\u{1b}' {
                        chars.next();
                        break;
                    }
                },
                _ => {}
            },
            '\r' if chars.peek() == Some(&'\n') => {}
            '\r' => out.truncate(line),
            '\u{8}' => if out.len() > line {
                out.pop();
            },
            '\n' => {
                out.push(c);
                line = out.len();
            }
            '\u{7}' => {}
            c => out.push(c),
        }
    }
    out
}

/// Runs a command, or passes the line to the program that is running.
pub fn enter(line: &str) {
    let sent = with(|t| {
        let Some((_, input)) = &mut t.running else { return false };
        put_input(input, line);
        put(t, &format!("{line}\n"));
        true
    });
    if !sent {
        run(line.trim());
    }
}

fn put_input(input: &mut Option<ChildStdin>, line: &str) {
    if let Some(i) = input {
        let _ = i.write_all(format!("{line}\n").as_bytes());
        let _ = i.flush();
    }
}

/// No more input for the running program, as Ctrl+D.
pub fn end_input() {
    with(|t| if let Some((_, input)) = &mut t.running {
        *input = None;
    });
}

fn run(line: &str) {
    if line.is_empty() {
        return;
    }
    if line == "clear" || line == "cls" {
        clear();
        return;
    }
    let mut cmd = if cfg!(windows) {
        let mut c = crate::core::background_command("cmd");
        c.args(["/C", &format!("{line} & echo {MARK}& cd & set")]);
        c
    } else {
        let shell = std::env::var("SHELL").unwrap_or_else(|_| "/bin/sh".into());
        let mut c = crate::core::background_command(shell);
        // Aliases and functions come from the profile. The mark also comes after `exit`.
        // Bash on Linux gives 0 for a command that Stop ended, unless INT has its own trap.
        c.args(["-lc", &format!("trap 'c=$?; printf \"{MARK}%s\\n\" \"$c\"; pwd; env -0' EXIT\ntrap 'exit 130' INT\n{line}")]);
        c
    };
    let done = with(|t| {
        if t.past.last().map(String::as_str) != Some(line) {
            t.past.push(line.to_string());
        }
        let folder = t.folder.clone().filter(|f| f.is_dir()).or_else(|| std::env::var_os("HOME").map(Into::into));
        let name = folder.as_ref().and_then(|f| f.file_name()).map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        put(t, &format!("{name} $ {line}\n"));
        if let Some(f) = folder {
            cmd.current_dir(f);
        }
        if !t.env.is_empty() {
            cmd.env_clear().envs(&t.env);
        }
        cmd.env("TERM", "dumb").stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            // A group of its own, so that Stop reaches what the command started.
            cmd.process_group(0);
        }
        match cmd.spawn() {
            Ok(mut child) => {
                t.running = Some((child.id(), child.stdin.take()));
                t.code = None;
                Some(child)
            }
            Err(e) => {
                put(t, &format!("Could not start the shell: {e}\n"));
                None
            }
        }
    });
    let Some(mut child) = done else { return };
    let (out, err) = (child.stdout.take(), child.stderr.take());
    if let Some(mut err) = err {
        std::thread::spawn(move || follow(&mut err, false));
    }
    std::thread::spawn(move || {
        let rest = out.map(|mut o| follow(&mut o, true)).unwrap_or_default();
        let code = child.wait().ok().and_then(|s| s.code());
        with(|t| {
            t.running = None;
            t.code = code;
            let (code_line, rest) = rest.split_once('\n').unwrap_or_default();
            let (folder, vars) = rest.split_once('\n').unwrap_or((rest, ""));
            if let Ok(c) = code_line.trim().parse() {
                t.code = Some(c);
            }
            if !folder.trim().is_empty() && PathBuf::from(folder.trim()).is_dir() {
                t.folder = Some(folder.trim().into());
            }
            let split = if cfg!(windows) { '\n' } else { '\0' };
            let vars: HashMap<String, String> = vars.split(split).filter_map(|v| v.trim_end_matches('\r').split_once('=')).filter(|(k, _)| !k.is_empty()).map(|(k, v)| (k.to_string(), v.to_string())).collect();
            if vars.contains_key("PATH") || vars.contains_key("Path") {
                t.env = vars;
            }
            if let Some(c) = t.code.filter(|c| *c != 0) {
                put(t, &format!("[exit code {c}]\n"));
            }
        });
    });
}

/// Shows output as it comes. Gives what follows the mark.
fn follow(from: &mut impl Read, marked: bool) -> String {
    let mut buf = [0u8; 8192];
    let mut left: Vec<u8> = Vec::new();
    let mut tail: Option<Vec<u8>> = None;
    while let Ok(n) = from.read(&mut buf) {
        if n == 0 {
            break;
        }
        if let Some(t) = &mut tail {
            t.extend_from_slice(&buf[..n]);
            continue;
        }
        left.extend_from_slice(&buf[..n]);
        if marked {
            if let Some(at) = left.windows(MARK.len()).position(|w| w == MARK.as_bytes()) {
                tail = Some(left.split_off(at)[MARK.len()..].to_vec());
            }
        }
        // Holds back half a character, and what could be the start of the mark.
        let mut end = left.len();
        if tail.is_none() {
            if let Some(at) = left.iter().rposition(|b| *b == 1).filter(|at| marked && MARK.as_bytes().starts_with(&left[*at..])) {
                end = at;
            }
            if let Err(e) = std::str::from_utf8(&left[..end]) {
                if e.error_len().is_none() {
                    end = e.valid_up_to();
                }
            }
        }
        let ready: Vec<u8> = left.drain(..end).collect();
        if !ready.is_empty() {
            with(|t| put(t, &String::from_utf8_lossy(&ready)));
        }
    }
    if !left.is_empty() {
        with(|t| put(t, &String::from_utf8_lossy(&left)));
    }
    String::from_utf8_lossy(&tail.unwrap_or_default()).into_owned()
}

/// Ctrl+C. A second call ends a program that ignores the first.
pub fn stop() {
    static ASKED: AtomicU64 = AtomicU64::new(0);
    let Some(pid) = lock().as_ref().and_then(|t| t.running.as_ref()).map(|r| r.0) else { return };
    let again = ASKED.swap(pid.into(), Ordering::Relaxed) == u64::from(pid);
    let mut c: Command = if cfg!(windows) {
        let mut c = crate::core::background_command("taskkill");
        c.args(["/T", "/F", "/PID", &pid.to_string()]);
        c
    } else {
        let mut c = crate::core::background_command("/bin/kill");
        c.args([if again { "-KILL" } else { "-INT" }, "--", &format!("-{pid}")]);
        c
    };
    let _ = c.stdout(Stdio::null()).stderr(Stdio::null()).status();
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::time::Duration;

    fn wait() -> TerminalView {
        for _ in 0..500 {
            let v = view();
            if !v.running {
                return v;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        panic!("still running: {:?}", view());
    }

    #[test]
    fn codes_are_removed() {
        assert_eq!(plain("\u{1b}[31mred\u{1b}[0m\r\n10%\r100%\n\u{1b}]0;title\u{7}x"), "red\n100%\nx");
    }

    /// One test, since there is one terminal.
    #[test]
    fn folder_and_variables_stay() {
        let dir = std::env::temp_dir().canonicalize().unwrap();
        start_in(&dir.display().to_string());
        enter("echo hello; export PUTMAN_T=five");
        assert!(wait().output.contains("\nhello\n"));
        enter("cd /; echo v=$PUTMAN_T");
        let v = wait();
        assert!(v.output.contains("v=five") && !v.output.contains("PUTMAN-END"));
        assert_eq!((v.folder.as_str(), v.code), ("/", Some(0)));
        enter("exit 3");
        assert_eq!(wait().code, Some(3));
        enter("read x; echo got $x");
        std::thread::sleep(Duration::from_millis(100));
        enter("it");
        assert!(wait().output.contains("got it"));
        enter("sleep 30");
        std::thread::sleep(Duration::from_millis(300));
        stop();
        std::thread::sleep(Duration::from_millis(200));
        stop();
        assert_ne!(wait().code, Some(0));
    }
}
