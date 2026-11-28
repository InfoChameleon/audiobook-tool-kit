//! Platform differences in one place: how external tools (ffmpeg, ffprobe,
//! ffplay, curl) are found and started.
//!
//! - Tools are looked up next to the app's executable first (so a Windows
//!   install can ship ffmpeg alongside the .exe), then on PATH.
//! - On Windows they are started without a console window; otherwise every
//!   probe, save and lookup would flash a black window.

use std::ffi::OsString;
use std::path::PathBuf;

/// Windows `CREATE_NO_WINDOW` process-creation flag.
#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// The executable name for `tool` on this platform ("ffmpeg" → "ffmpeg.exe" on Windows).
fn exe_name(tool: &str) -> String {
    if cfg!(windows) {
        format!("{tool}.exe")
    } else {
        tool.to_string()
    }
}

/// Where to run `tool` from: a copy next to our executable (or in an
/// `ffmpeg/bin` folder beside it) if there is one, otherwise the bare name so
/// the OS searches PATH.
pub fn tool_path(tool: &str) -> OsString {
    let name = exe_name(tool);
    if let Some(dir) = std::env::current_exe().ok().and_then(|p| p.parent().map(PathBuf::from)) {
        for candidate in [dir.join(&name), dir.join("ffmpeg").join("bin").join(&name)] {
            if candidate.is_file() {
                return candidate.into_os_string();
            }
        }
    }
    OsString::from(name)
}

/// An async command for `tool` (found via [`tool_path`], no console window on Windows).
pub fn command(tool: &str) -> tokio::process::Command {
    #[allow(unused_mut)]
    let mut cmd = tokio::process::Command::new(tool_path(tool));
    #[cfg(windows)]
    cmd.creation_flags(CREATE_NO_WINDOW);
    cmd
}

/// A blocking command for `tool` (found via [`tool_path`], no console window on Windows).
pub fn std_command(tool: &str) -> std::process::Command {
    #[allow(unused_mut)]
    let mut cmd = std::process::Command::new(tool_path(tool));
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    cmd
}

/// Can a running player process be suspended and resumed in place?
/// On Unix we send SIGSTOP/SIGCONT. On Windows there's no clean equivalent
/// (suspending an audio process can leave the sound device looping a
/// buffer), so pausing stops the player and resuming restarts it at the
/// same position.
pub const CAN_SUSPEND_PLAYER: bool = cfg!(unix);

/// Suspends (`true`) or resumes (`false`) a process. Only meaningful when
/// [`CAN_SUSPEND_PLAYER`] is true.
pub fn set_suspended(pid: u32, suspended: bool) {
    #[cfg(unix)]
    unsafe {
        libc::kill(pid as libc::pid_t, if suspended { libc::SIGSTOP } else { libc::SIGCONT });
    }
    #[cfg(not(unix))]
    let _ = (pid, suspended);
}

/// File-name rules that only apply on Windows: characters it forbids and
/// device names it reserves (CON, NUL, COM1…), plus trailing dots/spaces.
/// Returns a short reason when `name` isn't allowed.
pub fn windows_name_problem(name: &str) -> Option<&'static str> {
    if let Some(c) = name.chars().find(|c| matches!(c, '<' | '>' | ':' | '"' | '\\' | '|' | '?' | '*') || (*c as u32) < 32) {
        return Some(match c {
            ':' => "contains “:”",
            '\\' => "contains “\\”",
            '?' | '*' => "contains a wildcard (? or *)",
            '"' => "contains a double quote",
            '<' | '>' | '|' => "contains < > or |",
            _ => "contains a control character",
        });
    }
    if name.ends_with('.') || name.ends_with(' ') {
        return Some("ends with a dot or space");
    }
    let stem = name.split('.').next().unwrap_or("").trim_end().to_ascii_uppercase();
    let reserved = matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || ((stem.starts_with("COM") || stem.starts_with("LPT"))
            && stem.len() == 4
            && stem.as_bytes()[3].is_ascii_digit()
            && stem.as_bytes()[3] != b'0');
    reserved.then_some("is a reserved Windows device name")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_name_rules() {
        assert_eq!(windows_name_problem("Chapter 01.mp3"), None);
        assert_eq!(windows_name_problem("Part 1: Intro.mp3"), Some("contains “:”"));
        assert_eq!(windows_name_problem("what?.mp3"), Some("contains a wildcard (? or *)"));
        assert_eq!(windows_name_problem("book."), Some("ends with a dot or space"));
        assert_eq!(windows_name_problem("con.mp3"), Some("is a reserved Windows device name"));
        assert_eq!(windows_name_problem("COM3.m4b"), Some("is a reserved Windows device name"));
        assert_eq!(windows_name_problem("COM0.m4b"), None);
        assert_eq!(windows_name_problem("Console.mp3"), None);
    }

    #[test]
    fn tool_names() {
        let name = tool_path("ffmpeg");
        let expected = if cfg!(windows) { "ffmpeg.exe" } else { "ffmpeg" };
        // Either the bare name (PATH lookup) or a path ending in it.
        assert!(name.to_string_lossy().ends_with(expected), "{name:?}");
    }
}
