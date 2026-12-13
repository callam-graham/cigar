//! What happens when the editor itself fails: the terminal is restored, the
//! panic is readable, and unsaved buffers are written somewhere safe.

use std::io::Write;
use std::panic::{self, AssertUnwindSafe};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use super::*;

/// Runs `body`, holding back panic messages from every thread so they do not
/// print over the editor. Returns `None` if `body` itself panicked.
pub(super) fn catch_panics<T>(body: impl FnOnce() -> T) -> (Option<T>, Vec<String>) {
    let messages = Arc::new(Mutex::new(Vec::new()));
    let previous = panic::take_hook();
    let sink = Arc::clone(&messages);
    panic::set_hook(Box::new(move |info| {
        let thread = std::thread::current();
        let name = thread.name().unwrap_or("unnamed");
        if let Ok(mut messages) = sink.lock() {
            messages.push(format!("thread '{name}' {info}"));
        }
    }));
    let result = panic::catch_unwind(AssertUnwindSafe(body));
    panic::set_hook(previous);
    let messages = messages
        .lock()
        .map(|mut messages| std::mem::take(&mut *messages))
        .unwrap_or_default();
    (result.ok(), messages)
}

pub(super) fn recovery_dir() -> PathBuf {
    std::env::var_os("XDG_STATE_HOME")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .or_else(|| dired::home_dir().map(|home| home.join(".local").join("state")))
        .unwrap_or_else(std::env::temp_dir)
        .join("cigar")
        .join("recovered")
}

impl App {
    /// Copies every modified text buffer into `dir`, leaving the real files
    /// untouched, and describes where each one went.
    pub(super) fn recover_unsaved_buffers(&self, dir: &Path) -> Vec<String> {
        self.editor
            .buffers
            .iter()
            .filter(|buffer| buffer.dirty && buffer.is_text_mode())
            .map(|buffer| {
                let original = buffer
                    .path
                    .as_ref()
                    .map_or_else(|| buffer.name.clone(), |path| path.display().to_string());
                match write_recovery_copy(dir, buffer) {
                    Ok(copy) => format!("Unsaved changes to {original} are in {}", copy.display()),
                    Err(err) => format!("Could not recover unsaved changes to {original}: {err}"),
                }
            })
            .collect()
    }
}

fn write_recovery_copy(dir: &Path, buffer: &Buffer) -> Result<PathBuf> {
    fs::create_dir_all(dir)?;
    let name = buffer
        .path
        .as_deref()
        .and_then(Path::file_name)
        .map_or_else(
            || "scratch".to_string(),
            |name| name.to_string_lossy().into_owned(),
        );
    // Temporary files are private to the user and never overwrite each other.
    let mut file = tempfile::Builder::new()
        .prefix("unsaved-")
        .suffix(&format!("-{name}"))
        .tempfile_in(dir)?;
    for chunk in buffer.text.chunks() {
        file.write_all(chunk.as_bytes())?;
    }
    file.as_file().sync_all()?;
    Ok(file.keep()?.1)
}
