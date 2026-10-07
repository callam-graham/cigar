//! Desktop clipboard ownership lives as long as the app, including on Linux
//! where dropping the last native handle can make copied text disappear.
use super::{SystemClipboard, io};
use std::cell::RefCell;
use std::io::{Read, Seek, Write};
use std::process::{Command, Output, Stdio};
use std::time::{Duration, Instant};

type Candidates<'a> = &'a [(&'a str, &'a [&'a str])];

#[derive(Default)]
pub(super) struct DesktopSystemClipboard {
    native: RefCell<Option<arboard::Clipboard>>,
}

impl DesktopSystemClipboard {
    fn with_native<T>(
        &self,
        operation: impl FnOnce(&mut arboard::Clipboard) -> Result<T, arboard::Error>,
    ) -> io::Result<T> {
        let mut native = self.native.borrow_mut();
        if native.is_none() {
            *native = Some(arboard::Clipboard::new().map_err(io::Error::other)?);
        }
        operation(native.as_mut().expect("initialized clipboard")).map_err(io::Error::other)
    }
}

impl SystemClipboard for DesktopSystemClipboard {
    fn write_text(&self, text: &str) -> io::Result<()> {
        match self.with_native(|native| native.set_text(text)) {
            Ok(()) => Ok(()),
            Err(native_error) => write_process(text, write_candidates())
                .map_err(|helper_error| combined_error(native_error, helper_error)),
        }
    }

    fn read_text(&self) -> io::Result<String> {
        match self.with_native(arboard::Clipboard::get_text) {
            Ok(text) => Ok(text),
            Err(native_error) => read_process(read_candidates())
                .map_err(|helper_error| combined_error(native_error, helper_error)),
        }
    }

    fn shutdown(&self) {
        self.native.borrow_mut().take();
    }
}

fn combined_error(native: io::Error, helper: io::Error) -> io::Error {
    io::Error::other(format!(
        "native clipboard: {native}; clipboard helpers: {helper}"
    ))
}

// A later missing executable must not hide an earlier display/permission error.
fn remember_error(previous: &mut Option<io::Error>, next: io::Error) {
    if previous.is_none() || next.kind() != io::ErrorKind::NotFound {
        *previous = Some(next);
    }
}

fn missing_helpers() -> io::Error {
    io::Error::new(io::ErrorKind::NotFound, "no clipboard helper is installed")
}

/// Regular anonymous files avoid pipe deadlocks (including helpers that daemonize
/// to own X11 selections). A failed/unresponsive helper is always killed/reaped.
fn run_helper(
    program: &str,
    args: &[&str],
    input: Option<&str>,
    timeout: Duration,
) -> io::Result<Output> {
    let mut stdout = tempfile::tempfile()?;
    let mut stderr = tempfile::tempfile()?;
    let mut command = Command::new(program);
    command
        .args(args)
        .stdout(stdout.try_clone()?)
        .stderr(stderr.try_clone()?);
    if let Some(text) = input {
        let mut stdin = tempfile::tempfile()?;
        stdin.write_all(text.as_bytes())?;
        stdin.rewind()?;
        command.stdin(stdin);
    } else {
        command.stdin(Stdio::null());
    }
    let mut child = command.spawn()?;
    let deadline = Instant::now() + timeout;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(10)),
            result => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(match result {
                    Err(error) => error,
                    _ => io::Error::new(io::ErrorKind::TimedOut, "clipboard helper timed out"),
                });
            }
        }
    };
    stdout.rewind()?;
    stderr.rewind()?;
    let mut output = Output {
        status,
        stdout: Vec::new(),
        stderr: Vec::new(),
    };
    stdout.read_to_end(&mut output.stdout)?;
    stderr.take(4096).read_to_end(&mut output.stderr)?;
    Ok(output)
}

fn write_process(text: &str, candidates: Candidates<'_>) -> io::Result<()> {
    let mut last_error = None;
    for (program, args) in candidates {
        match run_helper(program, args, Some(text), Duration::from_secs(2)) {
            Ok(output) if output.status.success() => return Ok(()),
            Ok(output) => {
                remember_error(
                    &mut last_error,
                    io::Error::other(format!(
                        "{program} exited with {}: {}",
                        output.status,
                        String::from_utf8_lossy(&output.stderr).trim()
                    )),
                );
            }
            Err(error) => {
                remember_error(
                    &mut last_error,
                    io::Error::new(error.kind(), format!("{program}: {error}")),
                );
            }
        }
    }
    Err(last_error.unwrap_or_else(missing_helpers))
}

fn read_process(candidates: Candidates<'_>) -> io::Result<String> {
    let mut last_error = None;
    for (program, args) in candidates {
        match run_helper(program, args, None, Duration::from_secs(2)) {
            Ok(output) if output.status.success() => {
                return String::from_utf8(output.stdout)
                    .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error));
            }
            Ok(output) => remember_error(
                &mut last_error,
                io::Error::other(format!(
                    "{program} exited with {}: {}",
                    output.status,
                    String::from_utf8_lossy(&output.stderr).trim()
                )),
            ),
            Err(error) => remember_error(
                &mut last_error,
                io::Error::new(error.kind(), format!("{program}: {error}")),
            ),
        }
    }
    Err(last_error.unwrap_or_else(missing_helpers))
}

#[cfg(target_os = "macos")]
fn write_candidates() -> Candidates<'static> {
    &[("pbcopy", &[])]
}
#[cfg(target_os = "macos")]
fn read_candidates() -> Candidates<'static> {
    &[("pbpaste", &[])]
}

#[cfg(all(unix, not(target_os = "macos")))]
fn write_candidates() -> Candidates<'static> {
    &[
        ("wl-copy", &[]),
        ("xclip", &["-selection", "clipboard"]),
        ("xsel", &["--clipboard", "--input"]),
    ]
}
#[cfg(all(unix, not(target_os = "macos")))]
fn read_candidates() -> Candidates<'static> {
    &[
        ("wl-paste", &["--no-newline"]),
        ("xclip", &["-selection", "clipboard", "-o"]),
        ("xsel", &["--clipboard", "--output"]),
    ]
}

#[cfg(windows)]
fn write_candidates() -> Candidates<'static> {
    &[("clip", &[])]
}
#[cfg(windows)]
fn read_candidates() -> Candidates<'static> {
    &[(
        "powershell",
        &["-NoProfile", "-Command", "Get-Clipboard -Raw"],
    )]
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    fn test_dir() -> std::path::PathBuf {
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir =
            std::env::temp_dir().join(format!("cigar-clipboard-{}-{nonce}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        dir
    }

    #[test]
    fn process_copy_and_paste_preserve_unicode_multiline_and_trailing_newlines() {
        let dir = test_dir();
        let path = dir.join("clipboard");
        let path = path.to_str().unwrap();
        let text = "é🙂 first\nsecond\n";
        write_process(
            text,
            &[("/bin/sh", &["-c", "cat > \"$1\"", "clipboard-test", path])],
        )
        .unwrap();
        assert_eq!(
            read_process(&[("/bin/sh", &["-c", "cat \"$1\"", "clipboard-test", path])]).unwrap(),
            text
        );
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn failed_helper_errors_survive_missing_fallbacks_and_include_stderr() {
        let candidates: Candidates<'_> = &[
            (
                "/bin/sh",
                &[
                    "-c",
                    "cat >/dev/null; printf 'cannot connect to display' >&2; exit 1",
                ],
            ),
            ("/cigar-missing-clipboard-helper", &[]),
        ];
        for error in [
            write_process("text", candidates).unwrap_err(),
            read_process(candidates).unwrap_err(),
        ] {
            assert_ne!(error.kind(), io::ErrorKind::NotFound);
            assert!(error.to_string().contains("cannot connect to display"));
        }
    }

    #[test]
    fn process_helpers_fall_back_after_failure() {
        let dir = test_dir();
        let path = dir.join("clipboard");
        let path = path.to_str().unwrap();
        write_process(
            "fallback",
            &[
                ("/cigar-missing-clipboard-helper", &[]),
                ("/bin/sh", &["-c", "cat > \"$1\"", "clipboard-test", path]),
            ],
        )
        .unwrap();
        assert_eq!(std::fs::read_to_string(path).unwrap(), "fallback");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn unresponsive_helper_is_terminated_and_returns_a_timeout() {
        let start = Instant::now();
        let error = run_helper(
            "/bin/sh",
            &["-c", "exec sleep 10"],
            Some("input"),
            Duration::from_millis(30),
        )
        .unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::TimedOut);
        assert!(start.elapsed() < Duration::from_secs(2));
    }
}
