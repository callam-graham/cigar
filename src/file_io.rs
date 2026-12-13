//! Reading and writing user files without losing data.
//!
//! [`DiskSnapshot`] remembers what a buffer last saw on disk, so a save can tell
//! whether something else has changed the file since. [`write_file`] replaces
//! existing files through a temporary sibling, so a full disk or a crash leaves
//! either the old contents or the new ones, never a truncated file.

use std::fs::{self, File, Metadata, OpenOptions};
use std::io::{self, Write};
use std::path::Path;
use std::time::SystemTime;

use ropey::Rope;

#[derive(Clone, Debug, PartialEq, Eq)]
struct Stamp {
    modified: Option<SystemTime>,
    len: u64,
    #[cfg(unix)]
    inode: (u64, u64),
}

impl Stamp {
    fn new(metadata: &Metadata) -> Self {
        #[cfg(unix)]
        use std::os::unix::fs::MetadataExt;
        Self {
            modified: metadata.modified().ok(),
            len: metadata.len(),
            #[cfg(unix)]
            inode: (metadata.dev(), metadata.ino()),
        }
    }
}

/// The contents a buffer last read from or wrote to its file.
#[derive(Clone, Debug)]
pub struct DiskSnapshot {
    stamp: Stamp,
    /// Shares structure with the buffer's Rope, so keeping it is cheap.
    text: Rope,
}

impl DiskSnapshot {
    /// `metadata` must have been read before `text` was.
    pub fn new(metadata: &Metadata, text: Rope) -> Self {
        Self {
            stamp: Stamp::new(metadata),
            text,
        }
    }

    pub fn text(&self) -> &Rope {
        &self.text
    }

    /// Reads a file, stamping it first: a write racing with the read then looks
    /// like an external change instead of being missed.
    pub fn read(path: &Path) -> io::Result<(Self, Rope)> {
        let metadata = fs::metadata(path)?;
        let text = Rope::from_str(&fs::read_to_string(path)?);
        Ok((Self::new(&metadata, text.clone()), text))
    }

    /// Records that `text` was just written to `path`.
    pub fn written(path: &Path, text: Rope) -> Option<Self> {
        Some(Self::new(&fs::metadata(path).ok()?, text))
    }
}

/// Whether `path` now holds something other than `known` or `current`. Contents
/// are only read when the cheap metadata comparison differs. A file that was
/// deleted has nothing left to overwrite, so it does not count.
pub fn changed_on_disk(path: &Path, known: Option<&DiskSnapshot>, current: &Rope) -> bool {
    let Ok(metadata) = fs::metadata(path) else {
        return false;
    };
    if known.is_some_and(|known| known.stamp == Stamp::new(&metadata)) {
        return false;
    }
    let Ok(contents) = fs::read(path) else {
        return true;
    };
    let same = |text: &Rope| text.len_bytes() == contents.len() && rope_equals(text, &contents);
    // An empty file has nothing to lose either.
    !contents.is_empty() && !same(current) && !known.is_some_and(|known| same(&known.text))
}

fn rope_equals(text: &Rope, mut contents: &[u8]) -> bool {
    for chunk in text.chunks() {
        match contents.strip_prefix(chunk.as_bytes()) {
            Some(rest) => contents = rest,
            None => return false,
        }
    }
    contents.is_empty()
}

/// Writes `contents` to `path`, following symlinks.
pub fn write_file(path: &Path, contents: &[u8]) -> io::Result<()> {
    let Ok(target) = fs::canonicalize(path) else {
        // Nothing exists to protect, and a plain create honours the umask.
        return fs::write(path, contents);
    };
    // Renaming over a file needs no permission on the file itself, so check
    // that this one is writable before replacing it.
    let mut existing = OpenOptions::new().write(true).open(&target)?;
    if let Some(temp) = replacement_for(&target, &existing.metadata()?) {
        let mut temp = temp;
        temp.write_all(contents)?;
        temp.as_file().sync_all()?;
        drop(existing);
        temp.persist(&target).map_err(|err| err.error)?;
        return Ok(());
    }
    existing.set_len(0).or_else(ignore_unsupported_truncate)?;
    existing.write_all(contents)?;
    existing.sync_all().or_else(ignore_unsupported_truncate)
}

/// Pipes and devices cannot be truncated or synced.
fn ignore_unsupported_truncate(err: io::Error) -> io::Result<()> {
    match err.kind() {
        io::ErrorKind::InvalidInput | io::ErrorKind::Unsupported => Ok(()),
        _ => Err(err),
    }
}

/// A temporary sibling that can stand in for `target`, or `None` when replacing
/// it would break a hard link or change its owner, or the directory is not
/// writable. Those files are written in place.
fn replacement_for(target: &Path, metadata: &Metadata) -> Option<tempfile::NamedTempFile> {
    if !metadata.is_file() {
        return None;
    }
    let temp = tempfile::Builder::new()
        .prefix(".cigar-save-")
        .tempfile_in(target.parent()?)
        .ok()?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let created = temp.as_file().metadata().ok()?;
        if metadata.nlink() > 1
            || (created.uid(), created.gid()) != (metadata.uid(), metadata.gid())
        {
            return None;
        }
    }
    File::set_permissions(temp.as_file(), metadata.permissions()).ok()?;
    Some(temp)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn change_detection_compares_contents_not_just_timestamps() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("file.txt");
        fs::write(&path, "one\n").unwrap();
        let (known, text) = DiskSnapshot::read(&path).unwrap();
        assert!(!changed_on_disk(&path, Some(&known), &text));

        // Rewritten with identical contents: a new stamp, but nothing to lose.
        fs::remove_file(&path).unwrap();
        fs::write(&path, "one\n").unwrap();
        assert!(!changed_on_disk(
            &path,
            Some(&known),
            &Rope::from_str("mine")
        ));

        fs::write(&path, "theirs\n").unwrap();
        assert!(changed_on_disk(&path, Some(&known), &text));
        assert!(!changed_on_disk(
            &path,
            Some(&known),
            &Rope::from_str("theirs\n")
        ));
        assert!(changed_on_disk(&path, None, &text));

        fs::remove_file(&path).unwrap();
        assert!(!changed_on_disk(&path, Some(&known), &text));
    }

    #[cfg(unix)]
    #[test]
    fn writes_keep_mode_symlinks_and_hard_links_and_leave_no_temp_files() {
        use std::os::unix::fs::{MetadataExt, PermissionsExt, symlink};
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("script.sh");
        fs::write(&path, "old contents").unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o750)).unwrap();
        let link = dir.path().join("link");
        symlink("script.sh", &link).unwrap();

        write_file(&link, b"new").unwrap();
        assert!(fs::symlink_metadata(&link).unwrap().is_symlink());
        assert_eq!(fs::read(&path).unwrap(), b"new");
        assert_eq!(fs::metadata(&path).unwrap().mode() & 0o777, 0o750);

        let hard = dir.path().join("hard");
        fs::hard_link(&path, &hard).unwrap();
        write_file(&path, b"x").unwrap();
        assert_eq!(fs::read(&hard).unwrap(), b"x");
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 3);
    }

    #[test]
    fn read_only_files_are_refused_and_left_alone() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("locked");
        fs::write(&path, "keep").unwrap();
        let mut permissions = fs::metadata(&path).unwrap().permissions();
        permissions.set_readonly(true);
        fs::set_permissions(&path, permissions).unwrap();
        // Root may write anything, so there is nothing to check there.
        if OpenOptions::new().write(true).open(&path).is_ok() {
            return;
        }
        assert!(write_file(&path, b"lost").is_err());
        assert_eq!(fs::read(&path).unwrap(), b"keep");
    }
}
