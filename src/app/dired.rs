use std::collections::HashSet;
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use crate::keys::{Key, KeyModifiers, KeyPress};
use anyhow::Result;
use flate2::Compression;
use flate2::read::GzDecoder;
use flate2::write::GzEncoder;
use ropey::Rope;
use tar::{Archive as TarArchive, Builder as TarBuilder};
use zip::CompressionMethod;
use zip::ZipArchive;
use zip::write::{ExtendedFileOptions, FileOptions, ZipWriter};

use super::*;
use crate::editor::{Buffer, DiredEntry, DiredState, MajorMode};

const DIRED_PREVIEW_MAX_BYTES: u64 = 2 * 1024 * 1024;
const DIRED_PREVIEW_MAX_ROWS: usize = 200;
const DIRED_PREVIEW_MAX_LINE_CHARS: usize = 1024;
const DIRED_PREVIEW_DIRECTORY_BUDGET: usize = 1000;
const IMAGE_EXTENSIONS: &[&str] = &[
    "avif", "bmp", "gif", "jpeg", "jpg", "png", "svg", "tif", "tiff", "webp",
];
const VIDEO_EXTENSIONS: &[&str] = &["avi", "m4v", "mkv", "mov", "mp4", "mpeg", "mpg", "webm"];
const PDF_EXTENSIONS: &[&str] = &["pdf"];

fn external_media_program(path: &Path) -> Option<&'static str> {
    let extension = path.extension()?.to_str()?.to_ascii_lowercase();
    if IMAGE_EXTENSIONS.contains(&extension.as_str()) {
        Some("feh")
    } else if VIDEO_EXTENSIONS.contains(&extension.as_str()) {
        Some("mpv")
    } else if cfg!(target_os = "linux") && PDF_EXTENSIONS.contains(&extension.as_str()) {
        Some("evince")
    } else {
        None
    }
}

fn sort_dired_entries(entries: &mut [DiredEntry], mode: DiredSortMode) {
    entries.sort_by(|a, b| match (a.is_dir, b.is_dir) {
        (true, true) => a.name.cmp(&b.name),
        (true, false) => std::cmp::Ordering::Less,
        (false, true) => std::cmp::Ordering::Greater,
        (false, false) => match mode {
            DiredSortMode::ModifiedDesc => b
                .modified_unix_secs
                .cmp(&a.modified_unix_secs)
                .then_with(|| a.name.cmp(&b.name)),
            DiredSortMode::Alphabetical => a.name.cmp(&b.name),
        },
    });
}

fn read_dired_entries_from(
    fs: &dyn FileSystem,
    cwd: &Path,
    show_dotfiles: bool,
    sort_mode: DiredSortMode,
) -> io::Result<Vec<DiredEntry>> {
    let mut entries = fs.read_dired_entries(cwd, show_dotfiles)?;
    sort_dired_entries(&mut entries, sort_mode);
    Ok(entries)
}

/// One step of dired's visit history: the directory that was left, plus the
/// entry that was selected in it, so returning lands the cursor where it was.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DiredCrumb {
    pub cwd: PathBuf,
    pub selected: Option<PathBuf>,
}

/// Upper bound on remembered directories. Deep browsing sessions should not
/// grow the trail without limit; the oldest crumb is dropped past this.
pub(crate) const DIRED_HISTORY_LIMIT: usize = 64;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PendingInput {
    None,
    Leader,
    LeaderHelp,
    LeaderExpand,
    ShowKeybinds,
    GitCommitPopup,
    GitBranchPopup,
    GitRemotePopup,
    DiredGoto,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DiredStyleKey {
    Directory,
    Rust,
    Python,
    Markdown,
    JsTs,
    Data,
    Markup,
    Default,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DiredRow {
    pub mark: char,
    pub icon: &'static str,
    pub name: String,
    pub details: Option<String>,
    pub style_key: DiredStyleKey,
}

pub trait FileSystem {
    fn read_dired_entries(&self, cwd: &Path, show_dotfiles: bool) -> io::Result<Vec<DiredEntry>>;
    fn copy_path_recursive(&self, source: &Path, destination: &Path) -> io::Result<()>;
    fn remove_path_recursive(&self, path: &Path) -> io::Result<()>;
    fn move_path(&self, source: &Path, destination: &Path) -> io::Result<()>;
    fn create_file(&self, path: &Path) -> io::Result<()>;
    fn create_dir_all(&self, path: &Path) -> io::Result<()>;
    fn path_exists(&self, path: &Path) -> bool;
}

#[derive(Default)]
pub struct RealFileSystem;

impl FileSystem for RealFileSystem {
    fn read_dired_entries(&self, cwd: &Path, show_dotfiles: bool) -> io::Result<Vec<DiredEntry>> {
        let mut out = Vec::new();
        for entry in fs::read_dir(cwd)? {
            let Ok(entry) = entry else {
                continue;
            };
            let path = entry.path();
            let name = entry.file_name().to_string_lossy().to_string();
            if !show_dotfiles && name.starts_with('.') {
                continue;
            }
            let is_dir = path.is_dir();
            let metadata = entry.metadata().ok();
            let size_bytes = metadata
                .as_ref()
                .map(|m| if m.is_file() { m.len() } else { 0 })
                .unwrap_or(0);
            let modified_unix_secs = metadata
                .as_ref()
                .and_then(|m| m.modified().ok())
                .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
                .map(|d| d.as_secs());
            let extension = path
                .extension()
                .and_then(|ext| ext.to_str())
                .map(|s| s.to_ascii_lowercase());
            out.push(DiredEntry {
                path,
                name,
                is_dir,
                marked: false,
                extension,
                size_bytes,
                modified_unix_secs,
            });
        }
        sort_dired_entries(&mut out, DiredSortMode::ModifiedDesc);
        Ok(out)
    }

    fn copy_path_recursive(&self, source: &Path, destination: &Path) -> io::Result<()> {
        if source.is_dir() {
            fs::create_dir_all(destination)?;
            for entry in fs::read_dir(source)? {
                let entry = entry?;
                let src = entry.path();
                let dst = destination.join(entry.file_name());
                self.copy_path_recursive(&src, &dst)?;
            }
            Ok(())
        } else {
            if let Some(parent) = destination.parent() {
                fs::create_dir_all(parent)?;
            }
            fs::copy(source, destination)?;
            Ok(())
        }
    }

    fn remove_path_recursive(&self, path: &Path) -> io::Result<()> {
        if path.is_dir() {
            fs::remove_dir_all(path)
        } else {
            fs::remove_file(path)
        }
    }

    fn move_path(&self, source: &Path, destination: &Path) -> io::Result<()> {
        if let Some(parent) = destination.parent() {
            fs::create_dir_all(parent)?;
        }
        match fs::rename(source, destination) {
            Ok(()) => Ok(()),
            Err(_) => {
                self.copy_path_recursive(source, destination)?;
                self.remove_path_recursive(source)
            }
        }
    }

    fn create_file(&self, path: &Path) -> io::Result<()> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(path)?;
        Ok(())
    }

    fn create_dir_all(&self, path: &Path) -> io::Result<()> {
        fs::create_dir_all(path)
    }

    fn path_exists(&self, path: &Path) -> bool {
        path.exists()
    }
}

pub fn build_rows(entries: &[DiredEntry], show_details: bool) -> Vec<DiredRow> {
    let name_width = if show_details {
        DiredState::entry_name_width(entries)
    } else {
        0
    };
    build_rows_window(entries, show_details, name_width, 0, entries.len())
}

/// Format only a visible window, using the directory's cached global alignment.
pub(crate) fn build_rows_window(
    entries: &[DiredEntry],
    show_details: bool,
    name_width: usize,
    top: usize,
    count: usize,
) -> Vec<DiredRow> {
    entries
        .iter()
        .skip(top)
        .take(count)
        .map(|entry| {
            let mark = if entry.marked { '*' } else { ' ' };
            let icon = if entry.is_dir { "📁" } else { "📄" };
            let mut name = entry.name.clone();
            if entry.is_dir {
                name.push('/');
            }
            let details = if show_details {
                let name_len = name.chars().count();
                let pad = " ".repeat(name_width.saturating_sub(name_len) + 2);
                let size = format_size(entry.size_bytes);
                let modified = entry
                    .modified_unix_secs
                    .map(format_unix_date)
                    .unwrap_or_else(|| "-".to_string());
                Some(format!("{pad}{size:>8}  {modified}"))
            } else {
                None
            };
            DiredRow {
                mark,
                icon,
                name,
                details,
                style_key: style_key_for_entry(entry),
            }
        })
        .collect()
}

pub fn render_text(rows: &[DiredRow]) -> String {
    if rows.is_empty() {
        return "(empty)".to_string();
    }
    rows.iter()
        .map(|row| {
            if let Some(details) = &row.details {
                format!("{} {} {}{}", row.mark, row.icon, row.name, details)
            } else {
                format!("{} {} {}", row.mark, row.icon, row.name)
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

pub fn style_key_for_entry(entry: &DiredEntry) -> DiredStyleKey {
    if entry.is_dir {
        return DiredStyleKey::Directory;
    }
    match entry.extension.as_deref() {
        Some("rs") => DiredStyleKey::Rust,
        Some("py") => DiredStyleKey::Python,
        Some("md") | Some("markdown") => DiredStyleKey::Markdown,
        Some("js") | Some("jsx") | Some("ts") | Some("tsx") => DiredStyleKey::JsTs,
        Some("json") | Some("toml") | Some("yaml") | Some("yml") => DiredStyleKey::Data,
        Some("html") | Some("xml") => DiredStyleKey::Markup,
        _ => DiredStyleKey::Default,
    }
}

fn bounded_preview_line(line: &str) -> String {
    let mut chars = line.chars();
    let mut result = chars
        .by_ref()
        .take(DIRED_PREVIEW_MAX_LINE_CHARS)
        .collect::<String>();
    if chars.next().is_some() {
        result.push('…');
    }
    result
}

/// Called only by the preview worker (inline in deterministic tests). Directory
/// enumeration, metadata, reads, sorting and formatting never run during draw.
pub(super) fn load_preview(entry: &DiredEntry) -> String {
    let load = || -> Result<String> {
        if entry.is_dir {
            let mut names = fs::read_dir(&entry.path)?
                .take(DIRED_PREVIEW_DIRECTORY_BUDGET)
                .filter_map(|result| result.ok())
                .map(|child| {
                    let mut name = bounded_preview_line(&child.file_name().to_string_lossy());
                    let is_dir = child.file_type().map_or_else(
                        |_| child.path().is_dir(),
                        |kind| kind.is_dir() || (kind.is_symlink() && child.path().is_dir()),
                    );
                    if is_dir {
                        name.push('/');
                    }
                    name
                })
                .collect::<Vec<_>>();
            names.sort();
            let mut preview = vec![
                bounded_preview_line(&entry.path.display().to_string()),
                String::new(),
            ];
            if names.is_empty() {
                preview.push("(empty directory)".to_string());
            } else {
                let limited = names.len() > DIRED_PREVIEW_MAX_ROWS - 3;
                preview.extend(names.into_iter().take(DIRED_PREVIEW_MAX_ROWS - 3));
                if limited {
                    preview.push("(directory preview limited)".to_string());
                }
            }
            return Ok(preview.join("\n"));
        }
        if !should_preview_file(entry) {
            return Ok(format!(
                "{}\n\n(preview skipped)",
                bounded_preview_line(&entry.path.display().to_string())
            ));
        }
        let metadata = fs::metadata(&entry.path)?;
        if !metadata.is_file() || metadata.len() > DIRED_PREVIEW_MAX_BYTES {
            return Ok("(preview skipped: not a regular file or exceeds 2 MiB)".to_string());
        }
        let mut bytes = Vec::new();
        File::open(&entry.path)?
            .take(DIRED_PREVIEW_MAX_BYTES + 1)
            .read_to_end(&mut bytes)?;
        if bytes.len() as u64 > DIRED_PREVIEW_MAX_BYTES {
            return Ok("(preview skipped: file exceeds 2 MiB)".to_string());
        }
        if bytes.iter().take(4096).any(|byte| *byte == 0) {
            return Ok("(binary preview skipped)".to_string());
        }
        let content = String::from_utf8_lossy(&bytes);
        let preview = content
            .lines()
            .take(DIRED_PREVIEW_MAX_ROWS)
            .map(bounded_preview_line)
            .collect::<Vec<_>>()
            .join("\n");
        Ok(if preview.is_empty() {
            "(empty file)".to_string()
        } else {
            preview
        })
    };
    load().unwrap_or_else(|error| bounded_preview_line(&format!("(preview unavailable: {error})")))
}

fn should_preview_file(entry: &DiredEntry) -> bool {
    if entry.size_bytes > DIRED_PREVIEW_MAX_BYTES {
        return false;
    }
    !matches!(
        entry.extension.as_deref(),
        Some(
            "iso"
                | "zip"
                | "gz"
                | "tar"
                | "xz"
                | "7z"
                | "png"
                | "jpg"
                | "jpeg"
                | "gif"
                | "webp"
                | "mp3"
                | "mp4"
                | "mkv"
                | "mov"
                | "avi"
                | "pdf"
                | "woff"
                | "woff2"
                | "ttf"
                | "otf"
        )
    )
}

pub fn validate_transfer(source: &Path, destination: &Path) -> bool {
    source.exists() && source != destination && !destination.exists()
}

fn duplicate_destination(fs: &dyn FileSystem, source: &Path, target_dir: &Path) -> PathBuf {
    let stem = source
        .file_stem()
        .or_else(|| source.file_name())
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| "copy".to_string());
    let extension = source.extension().map(|ext| ext.to_string_lossy());
    (1usize..)
        .map(|copy_number| {
            let suffix = if copy_number == 1 {
                "_copy".to_string()
            } else {
                format!("_copy_{copy_number}")
            };
            let mut name = format!("{stem}{suffix}");
            if let Some(extension) = &extension {
                name.push('.');
                name.push_str(extension);
            }
            target_dir.join(name)
        })
        .find(|path| !fs.path_exists(path))
        .unwrap_or_else(|| target_dir.join(format!("{stem}_copy")))
}

#[cfg(windows)]
fn home_dir() -> Option<PathBuf> {
    std::env::var_os("USERPROFILE")
        .map(PathBuf::from)
        .or_else(|| {
            let drive = std::env::var_os("HOMEDRIVE")?;
            let path = std::env::var_os("HOMEPATH")?;
            Some(PathBuf::from(drive).join(path))
        })
}

#[cfg(not(windows))]
fn home_dir() -> Option<PathBuf> {
    std::env::var_os("HOME").map(PathBuf::from)
}

pub fn goto_destination_from_key(key: KeyPress) -> Option<Option<PathBuf>> {
    let home = home_dir();
    match (key.code, key.modifiers) {
        #[cfg(windows)]
        (Key::Char('h'), _) => Some(home),
        #[cfg(not(windows))]
        (Key::Char('.'), _) => Some(home.map(|p| p.join(".dotfiles"))),
        #[cfg(not(windows))]
        (Key::Char('p'), _) => Some(home.map(|p| p.join("Projects"))),
        #[cfg(not(windows))]
        (Key::Char('d'), _) => Some(home.map(|p| p.join("Documents"))),
        #[cfg(not(windows))]
        (Key::Char('o'), _) => Some(home.map(|p| p.join("Documents/Obsidian"))),
        #[cfg(not(windows))]
        (Key::Char('h'), _) => Some(home),
        #[cfg(not(windows))]
        (Key::Char('s'), _) => Some(Some(PathBuf::from("/mnt/ssd1"))),
        #[cfg(not(windows))]
        (Key::Char('n'), _) => Some(home.map(|p| p.join("Documents").join("Notes"))),
        #[cfg(not(windows))]
        (Key::Char(ch), m) if m.contains(KeyModifiers::SHIFT) && ch.eq_ignore_ascii_case(&'n') => {
            Some(Some(PathBuf::from("/mnt/data1")))
        }
        #[cfg(not(windows))]
        (Key::Char(ch), m) if m.contains(KeyModifiers::SHIFT) && ch.eq_ignore_ascii_case(&'d') => {
            Some(home.map(|p| p.join("Downloads")))
        }
        #[cfg(not(windows))]
        (Key::Char('c'), _) => Some(home.map(|p| p.join("Projects/cigar"))),
        #[cfg(not(windows))]
        (Key::Char('t'), _) => Some(home.map(|p| p.join("Projects/project"))),
        _ => None,
    }
}

fn archive_relative_paths(paths: &[PathBuf], cwd: &Path) -> Vec<PathBuf> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for path in paths {
        let relative = path
            .strip_prefix(cwd)
            .map(|rel| rel.to_path_buf())
            .unwrap_or_else(|_| {
                path.file_name()
                    .map(PathBuf::from)
                    .unwrap_or_else(|| path.to_path_buf())
            });
        if seen.insert(relative.clone()) {
            out.push(relative);
        }
    }
    out
}

fn create_zip_archive(output_path: &Path, cwd: &Path, entries: &[PathBuf]) -> io::Result<()> {
    let file = File::create(output_path)?;
    let mut zip = ZipWriter::new(file);
    for relative in entries {
        let source = cwd.join(relative);
        write_zip_entry(&mut zip, &source, relative)?;
    }
    zip.finish()?;
    Ok(())
}

fn write_zip_entry(zip: &mut ZipWriter<File>, source: &Path, relative: &Path) -> io::Result<()> {
    let options: FileOptions<'_, ExtendedFileOptions> = FileOptions::default()
        .compression_method(CompressionMethod::Deflated)
        .unix_permissions(if source.is_dir() { 0o755 } else { 0o644 });

    if source.is_dir() {
        let dir_name = format!("{}/", relative.to_string_lossy().replace('\\', "/"));
        zip.add_directory(dir_name, options.clone())?;
        for entry in fs::read_dir(source)? {
            let entry = entry?;
            let child_source = entry.path();
            let child_relative = relative.join(entry.file_name());
            write_zip_entry(zip, &child_source, &child_relative)?;
        }
        return Ok(());
    }

    zip.start_file(relative.to_string_lossy().replace('\\', "/"), options)?;
    let mut file = File::open(source)?;
    io::copy(&mut file, zip)?;
    zip.flush()?;
    Ok(())
}

fn create_tar_gz_archive(output_path: &Path, cwd: &Path, entries: &[PathBuf]) -> io::Result<()> {
    let file = File::create(output_path)?;
    let encoder = GzEncoder::new(file, Compression::default());
    let mut tar = TarBuilder::new(encoder);
    for relative in entries {
        let source = cwd.join(relative);
        if source.is_dir() {
            tar.append_dir_all(relative, &source)?;
        } else {
            tar.append_path_with_name(&source, relative)?;
        }
    }
    tar.finish()?;
    Ok(())
}

pub fn format_size(size: u64) -> String {
    const KB: u64 = 1024;
    const MB: u64 = KB * 1024;
    const GB: u64 = MB * 1024;
    if size >= GB {
        format!("{:.1}G", size as f64 / GB as f64)
    } else if size >= MB {
        format!("{:.1}M", size as f64 / MB as f64)
    } else if size >= KB {
        format!("{:.1}K", size as f64 / KB as f64)
    } else {
        format!("{size}B")
    }
}

pub fn format_unix_date(secs: u64) -> String {
    let days = (secs / 86_400) as i64;
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = mp + if mp < 10 { 3 } else { -9 };
    let year = y + if m <= 2 { 1 } else { 0 };
    format!("{year:04}-{m:02}-{d:02}")
}

fn archive_output_name(format: DiredArchiveFormat, index: usize) -> String {
    match format {
        DiredArchiveFormat::Zip if index == 0 => "archive.zip".to_string(),
        DiredArchiveFormat::Zip => format!("archive-{index}.zip"),
        DiredArchiveFormat::TarGz if index == 0 => "archive.tar.gz".to_string(),
        DiredArchiveFormat::TarGz => format!("archive-{index}.tar.gz"),
    }
}

fn dired_extractable_format(path: &Path) -> Option<DiredExtractFormat> {
    let name = path.file_name()?.to_string_lossy().to_ascii_lowercase();
    if name.ends_with(".tar.gz") {
        Some(DiredExtractFormat::TarGz)
    } else if name.ends_with(".zip") {
        Some(DiredExtractFormat::Zip)
    } else {
        None
    }
}

fn archive_extract_dir_name(path: &Path) -> String {
    let name = path
        .file_name()
        .map(|name| name.to_string_lossy().to_string())
        .unwrap_or_else(|| "archive".to_string());
    let lower = name.to_ascii_lowercase();
    if lower.ends_with(".tar.gz") {
        return name[..name.len().saturating_sub(7)].to_string();
    }
    path.file_stem()
        .map(|stem| stem.to_string_lossy().to_string())
        .filter(|stem| !stem.is_empty())
        .unwrap_or(name)
}

fn next_extract_output_dir(fs: &dyn FileSystem, cwd: &Path, archive_path: &Path) -> PathBuf {
    let base = archive_extract_dir_name(archive_path);
    (0usize..)
        .map(|idx| {
            if idx == 0 {
                cwd.join(&base)
            } else {
                cwd.join(format!("{base}-{idx}"))
            }
        })
        .find(|path| !fs.path_exists(path))
        .unwrap_or_else(|| cwd.join(base))
}

fn extract_zip_archive(archive_path: &Path, output_dir: &Path) -> io::Result<()> {
    fs::create_dir_all(output_dir)?;
    let file = File::open(archive_path)?;
    let mut archive = ZipArchive::new(file)?;
    for idx in 0..archive.len() {
        let mut entry = archive.by_index(idx)?;
        let Some(relative) = entry.enclosed_name().map(|path| path.to_path_buf()) else {
            continue;
        };
        let output_path = output_dir.join(relative);
        if entry.is_dir() {
            fs::create_dir_all(&output_path)?;
            continue;
        }
        if let Some(parent) = output_path.parent() {
            fs::create_dir_all(parent)?;
        }
        let mut output = File::create(&output_path)?;
        io::copy(&mut entry, &mut output)?;
    }
    Ok(())
}

fn extract_tar_gz_archive(archive_path: &Path, output_dir: &Path) -> io::Result<()> {
    fs::create_dir_all(output_dir)?;
    let file = File::open(archive_path)?;
    let decoder = GzDecoder::new(file);
    let mut archive = TarArchive::new(decoder);
    for entry in archive.entries()? {
        let mut entry = entry?;
        entry.unpack_in(output_dir)?;
    }
    Ok(())
}

impl App {
    pub fn dired_show_details(&self) -> bool {
        self.dired_show_details
    }

    pub(super) fn open_dired(&mut self, dir: impl AsRef<Path>, focus_editor: bool) -> Result<()> {
        self.open_dired_inner(dir, focus_editor, true)
    }

    /// `record_history` is false only when navigating the trail itself, so
    /// stepping back cannot push the directory it just left and trap the user
    /// bouncing between two entries.
    fn open_dired_inner(
        &mut self,
        dir: impl AsRef<Path>,
        focus_editor: bool,
        record_history: bool,
    ) -> Result<()> {
        let cwd = normalize_path(dir.as_ref(), &self.root_dir);
        if !self.fs.path_exists(&cwd) || !cwd.is_dir() {
            anyhow::bail!("directory does not exist: {}", cwd.display());
        }
        self.dired_filter_query = None;
        self.dired_filter_preview_origin = None;
        let dired_ids = self
            .editor
            .buffers
            .iter()
            .filter(|buffer| buffer.is_dired_mode())
            .map(|buffer| buffer.id)
            .collect::<Vec<_>>();

        if let Some(primary_id) = dired_ids.first().copied() {
            // Read the crumb from the dired buffer itself, not the focused one:
            // dired keeps a single buffer, so its cwd is the directory being
            // left even when the command was issued from a text buffer.
            let crumb = record_history
                .then(|| self.dired_crumb_for_buffer_id(primary_id))
                .flatten()
                .filter(|crumb| crumb.cwd != cwd);
            if let Some(idx) = self.editor.find_buffer_index_by_id(primary_id) {
                self.switch_current_buffer(idx, true);
            }
            for id in dired_ids.into_iter().skip(1) {
                let _ = self.remove_buffer_with_cleanup(id);
            }
            self.normalize_panes_after_buffer_change();
            self.replace_current_with_dired(cwd.clone())?;
            self.request_dired_directory_load(primary_id, cwd.clone(), None, Vec::new());
            // Only a navigation that actually happened belongs in the trail.
            if let Some(crumb) = crumb {
                self.push_dired_crumb(crumb);
            }
            self.set_active_viewport_top(0);
            self.set_active_viewport_left(0);
            self.clear_selection();
            if focus_editor {
                self.focus = Focus::Editor;
            }
            #[cfg(test)]
            {
                self.status = format!("Dired {}", cwd.display());
            }
            #[cfg(not(test))]
            {
                self.status = format!("Loading {}…", cwd.display());
            }
            return Ok(());
        }

        let id = self.editor.alloc_id();
        let buffer = self.build_dired_buffer(id, cwd.clone())?;
        let idx = self.editor.add_buffer(buffer);
        self.switch_current_buffer(idx, true);
        self.request_dired_directory_load(id, cwd.clone(), None, Vec::new());
        self.set_active_viewport_top(0);
        self.set_active_viewport_left(0);
        self.clear_selection();
        if focus_editor {
            self.focus = Focus::Editor;
        }
        #[cfg(test)]
        {
            self.status = format!("Dired {}", cwd.display());
        }
        #[cfg(not(test))]
        {
            self.status = format!("Loading {}…", cwd.display());
        }
        Ok(())
    }

    fn build_dired_buffer(&self, id: usize, cwd: PathBuf) -> Result<Buffer> {
        Ok(Buffer::dired(id, cwd, Vec::new(), String::new()))
    }

    fn request_dired_directory_load(
        &mut self,
        buffer_id: usize,
        cwd: PathBuf,
        selected: Option<PathBuf>,
        marked_paths: Vec<PathBuf>,
    ) {
        self.dired_load_generation = self.dired_load_generation.wrapping_add(1);
        let generation = self.dired_load_generation;
        let show_dotfiles = self.dired_show_dotfiles;
        let sort_mode = self.dired_sort_mode;

        #[cfg(test)]
        {
            let result = read_dired_entries_from(
                self.fs.as_ref(),
                &cwd,
                show_dotfiles,
                sort_mode,
            )
            .map_err(|error| error.to_string());
            self.apply_dired_directory_result(
                generation,
                buffer_id,
                cwd,
                selected,
                marked_paths,
                result,
            );
        }

        #[cfg(not(test))]
        {
            let tx = self.app_event_tx.clone();
            std::thread::spawn(move || {
                let result = read_dired_entries_from(
                    &RealFileSystem,
                    &cwd,
                    show_dotfiles,
                    sort_mode,
                )
                .map_err(|error| error.to_string());
                let _ = tx.send(AppEvent::DiredDirectoryReady {
                    generation,
                    buffer_id,
                    cwd,
                    selected,
                    marked_paths,
                    result,
                });
            });
        }
    }

    fn launch_dired_operation<F>(
        &mut self,
        cwd: PathBuf,
        selected: Option<PathBuf>,
        operation: F,
    )
    where
        F: FnOnce() -> std::result::Result<String, String> + Send + 'static,
    {
        self.dired_operation_generation = self.dired_operation_generation.wrapping_add(1);
        let generation = self.dired_operation_generation;
        self.status = "Working…".to_string();

        #[cfg(test)]
        {
            let result = operation();
            self.apply_dired_operation_result(generation, cwd, selected, result);
        }

        #[cfg(not(test))]
        {
            let tx = self.app_event_tx.clone();
            std::thread::spawn(move || {
                let result = operation();
                let _ = tx.send(AppEvent::DiredOperationReady {
                    generation,
                    cwd,
                    selected,
                    result,
                });
            });
        }
    }

    pub(super) fn apply_dired_operation_result(
        &mut self,
        generation: u64,
        cwd: PathBuf,
        selected: Option<PathBuf>,
        result: std::result::Result<String, String>,
    ) -> bool {
        if generation != self.dired_operation_generation {
            return false;
        }
        match result {
            Ok(status) => {
                self.invalidate_project_search_cache();
                if self
                    .current_dired_state()
                    .is_some_and(|state| state.cwd == cwd)
                {
                    let _ = self.refresh_current_dired_buffer_with_selection(selected.as_deref());
                }
                self.status = status;
            }
            Err(error) => self.status = error,
        }
        true
    }

    pub(super) fn apply_dired_directory_result(
        &mut self,
        generation: u64,
        buffer_id: usize,
        cwd: PathBuf,
        selected: Option<PathBuf>,
        marked_paths: Vec<PathBuf>,
        result: std::result::Result<Vec<DiredEntry>, String>,
    ) -> bool {
        if generation != self.dired_load_generation {
            return false;
        }
        let Some(index) = self.editor.find_buffer_index_by_id(buffer_id) else {
            return false;
        };
        if !matches!(
            &self.editor.buffers[index].major_mode,
            MajorMode::Dired(state) if state.cwd == cwd
        ) {
            return false;
        }
        let mut entries = match result {
            Ok(entries) => entries,
            Err(error) => {
                self.status = format!("Dired {}: {error}", cwd.display());
                return true;
            }
        };
        sort_dired_entries(&mut entries, self.dired_sort_mode);
        let marks = marked_paths.into_iter().collect::<HashSet<_>>();
        for entry in &mut entries {
            entry.marked = marks.contains(&entry.path);
        }
        if let Some(pattern) = self
            .dired_filter_query
            .as_deref()
            .map(str::trim)
            .filter(|pattern| !pattern.is_empty())
            && let Ok(regex) = RegexBuilder::new(pattern).build()
        {
            entries.retain(|entry| regex.is_match(&entry.name));
        }
        let selected_index = selected
            .as_ref()
            .and_then(|path| entries.iter().position(|entry| &entry.path == path))
            .unwrap_or(0);
        let text = self.render_dired_text(&entries);
        let buffer = &mut self.editor.buffers[index];
        if let MajorMode::Dired(state) = &mut buffer.major_mode {
            state.replace_entries(entries);
        }
        buffer.text = Rope::from_str(&text);
        let selected_row = Self::dired_entry_row_for_index(selected_index);
        buffer.cursor = buffer
            .text
            .line_to_char(selected_row.min(buffer.text.len_lines().saturating_sub(1)));
        buffer.clear_selection();
        buffer.clear_secondary_cursors();
        buffer.text_revision = buffer.text_revision.saturating_add(1);
        buffer.dirty = false;
        if self.editor.current().id == buffer_id {
            self.ensure_cursor_visible();
            self.status = format!("Dired {}", cwd.display());
        }
        true
    }

    pub(super) fn render_dired_text(&self, entries: &[DiredEntry]) -> String {
        let rows = build_rows(entries, self.dired_show_details);
        render_text(&rows)
    }

    fn dired_entry_row_for_index(index: usize) -> usize {
        index
    }

    fn dired_entry_index_from_row(row: usize) -> Option<usize> {
        Some(row)
    }

    fn replace_current_with_dired(&mut self, cwd: PathBuf) -> Result<()> {
        let entries = Vec::new();
        let buffer = self.editor.current_mut();
        buffer.name = format!("*dired:{}*", cwd.display());
        buffer.path = Some(cwd.clone());
        buffer.major_mode = MajorMode::Dired(DiredState::new(cwd, entries));
        buffer.text = Rope::new();
        buffer.cursor = 0;
        buffer.clear_selection();
        buffer.clear_secondary_cursors();
        buffer.dirty = false;
        buffer.text_revision = buffer.text_revision.saturating_add(1);
        Ok(())
    }

    pub(super) fn current_dired_state(&self) -> Option<&DiredState> {
        match &self.editor.current().major_mode {
            MajorMode::Dired(state) => Some(state),
            _ => None,
        }
    }

    fn current_dired_state_mut(&mut self) -> Option<&mut DiredState> {
        match &mut self.editor.current_mut().major_mode {
            MajorMode::Dired(state) => Some(state),
            _ => None,
        }
    }

    pub(super) fn active_working_dir(&self) -> PathBuf {
        if let Some(state) = self.current_dired_state() {
            state.cwd.clone()
        } else {
            self.root_dir.clone()
        }
    }

    pub(super) fn dired_command_dir(&self) -> PathBuf {
        if let Some(state) = self.current_dired_state() {
            return state.cwd.clone();
        }

        let buffer = self.editor.current();
        if buffer.is_text_mode()
            && let Some(path) = buffer.path.as_ref()
            && let Some(parent) = path.parent()
        {
            return parent.to_path_buf();
        }

        self.root_dir.clone()
    }

    fn current_dired_entry_index(&self) -> Option<usize> {
        let row = self.editor.current().line_col().0;
        let index = Self::dired_entry_index_from_row(row)?;
        let state = self.current_dired_state()?;
        if index < state.entries.len() {
            Some(index)
        } else {
            None
        }
    }

    fn refresh_current_dired_buffer_with_selection(
        &mut self,
        preferred_selected: Option<&Path>,
    ) -> Result<()> {
        let Some(state) = self.current_dired_state() else {
            return Ok(());
        };
        let cwd = state.cwd.clone();
        let selected = preferred_selected.map(Path::to_path_buf).or_else(|| {
            self.current_dired_entry_index()
                .and_then(|idx| state.entries.get(idx).map(|entry| entry.path.clone()))
        });
        let marks = state
            .entries
            .iter()
            .filter(|entry| entry.marked)
            .map(|entry| entry.path.clone())
            .collect::<HashSet<_>>();

        let buffer_id = self.editor.current().id;
        self.request_dired_directory_load(
            buffer_id,
            cwd,
            selected,
            marks.into_iter().collect(),
        );
        Ok(())
    }

    pub(super) fn refresh_current_dired_buffer(&mut self) -> Result<()> {
        self.refresh_current_dired_buffer_with_selection(None)
    }

    pub(super) fn dired_toggle_mark(&mut self) {
        let Some(index) = self.current_dired_entry_index() else {
            self.status = "No dired entry selected".to_string();
            return;
        };
        let target_index = self
            .current_dired_state()
            .map(|state| {
                if index + 1 < state.entries.len() {
                    index + 1
                } else {
                    index
                }
            })
            .unwrap_or(index);
        let marked = if let Some(state) = self.current_dired_state_mut() {
            if let Some(entry) = state.entries.get_mut(index) {
                entry.marked = !entry.marked;
                entry.marked
            } else {
                self.status = "No dired entry selected".to_string();
                return;
            }
        } else {
            return;
        };
        if self.refresh_current_dired_buffer().is_err() {
            self.status = "Failed to refresh dired buffer".to_string();
            return;
        }
        let row = Self::dired_entry_row_for_index(target_index);
        let buffer = self.editor.current_mut();
        let row = row.min(buffer.text.len_lines().saturating_sub(1));
        buffer.cursor = buffer.text.line_to_char(row);
        self.ensure_cursor_visible();
        self.status = if marked {
            "Marked entry".to_string()
        } else {
            "Unmarked entry".to_string()
        };
    }

    pub(super) fn dired_toggle_dotfiles(&mut self) {
        self.dired_show_dotfiles = !self.dired_show_dotfiles;
        let _ = self.refresh_current_dired_buffer();
        self.status = if self.dired_show_dotfiles {
            "Dired: showing dotfiles".to_string()
        } else {
            "Dired: hiding dotfiles".to_string()
        };
    }

    pub(super) fn dired_toggle_details(&mut self) {
        self.dired_show_details = !self.dired_show_details;
        let _ = self.refresh_current_dired_buffer();
        self.status = if self.dired_show_details {
            "Dired: details on".to_string()
        } else {
            "Dired: details off".to_string()
        };
    }

    pub(super) fn dired_toggle_sort(&mut self) {
        self.dired_sort_mode = match self.dired_sort_mode {
            DiredSortMode::ModifiedDesc => DiredSortMode::Alphabetical,
            DiredSortMode::Alphabetical => DiredSortMode::ModifiedDesc,
        };
        let _ = self.refresh_current_dired_buffer();
        self.status = match self.dired_sort_mode {
            DiredSortMode::ModifiedDesc => {
                "Dired sort: directories A-Z, files by modified date".to_string()
            }
            DiredSortMode::Alphabetical => "Dired sort: directories A-Z, files A-Z".to_string(),
        };
    }

    pub(crate) fn dired_sort_label(&self) -> &'static str {
        match self.dired_sort_mode {
            DiredSortMode::ModifiedDesc => "modified",
            DiredSortMode::Alphabetical => "alpha",
        }
    }

    fn dired_crumb_for_buffer_id(&self, buffer_id: usize) -> Option<DiredCrumb> {
        let idx = self.editor.find_buffer_index_by_id(buffer_id)?;
        let buffer = self.editor.buffers.get(idx)?;
        let MajorMode::Dired(state) = &buffer.major_mode else {
            return None;
        };
        let row = buffer.line_col().0;
        Some(DiredCrumb {
            cwd: state.cwd.clone(),
            selected: Self::dired_entry_index_from_row(row)
                .and_then(|index| state.entries.get(index))
                .map(|entry| entry.path.clone()),
        })
    }

    fn push_dired_crumb(&mut self, crumb: DiredCrumb) {
        self.dired_history.push(crumb);
        if self.dired_history.len() > DIRED_HISTORY_LIMIT {
            self.dired_history.remove(0);
        }
    }

    /// Steps back through the directories dired has visited this session,
    /// restoring the entry that was selected in each. Directories that have
    /// since disappeared are skipped rather than reported.
    pub(super) fn dired_history_back(&mut self) {
        if self.current_dired_state().is_none() {
            self.status_warn("Not in a dired buffer");
            return;
        }
        while let Some(crumb) = self.dired_history.pop() {
            if self.open_dired_inner(&crumb.cwd, true, false).is_err() {
                continue;
            }
            if let Some(selected) = crumb.selected.as_deref() {
                let _ = self.refresh_current_dired_buffer_with_selection(Some(selected));
            }
            self.status_info(format!("Dired back to {}", crumb.cwd.display()));
            return;
        }
        self.status_warn("No earlier dired directory");
    }

    pub(super) fn dired_move_to_parent(&mut self) {
        let Some(state) = self.current_dired_state() else {
            return;
        };
        let Some(parent) = state.cwd.parent() else {
            self.status = "Already at filesystem root".to_string();
            return;
        };
        let _ = self.open_dired(parent.to_path_buf(), true);
    }

    pub(super) fn dired_open_current_entry(&mut self) {
        let Some(index) = self.current_dired_entry_index() else {
            self.status = "No dired entry selected".to_string();
            return;
        };
        let Some((path, is_dir)) = self.current_dired_state().and_then(|state| {
            state
                .entries
                .get(index)
                .map(|entry| (entry.path.clone(), entry.is_dir))
        }) else {
            return;
        };
        if !is_dir && let Some(format) = dired_extractable_format(&path) {
            self.dired_prompt_extract_confirmation(path, format);
            return;
        }
        if !is_dir && let Some(program) = external_media_program(&path) {
            self.open_external_path(program, &path);
            return;
        }
        let _ = self.open_path(path);
    }

    fn open_external_path(&mut self, program: &str, path: &Path) {
        match self.external_launcher.open(program, path) {
            Ok(()) => {
                self.status_info(format!("Opened {} in {program}", path.display()));
            }
            Err(err) if err.kind() == io::ErrorKind::NotFound => {
                self.status_error(format!("{program} is not installed"));
            }
            Err(err) => {
                self.status_error(format!(
                    "Failed to open {} in {program}: {err}",
                    path.display()
                ));
            }
        }
    }

    fn dired_selected_paths(&self) -> Vec<PathBuf> {
        let Some(state) = self.current_dired_state() else {
            return Vec::new();
        };
        let mut paths = state
            .entries
            .iter()
            .filter(|entry| entry.marked)
            .map(|entry| entry.path.clone())
            .collect::<Vec<_>>();
        if paths.is_empty()
            && let Some(index) = self.current_dired_entry_index()
            && let Some(entry) = state.entries.get(index)
        {
            paths.push(entry.path.clone());
        }
        paths
    }

    pub(super) fn dired_copy_names_to_clipboard(&mut self, full_path: bool) {
        let paths = self.dired_selected_paths();
        if paths.is_empty() {
            self.status = "No dired entry selected".to_string();
            return;
        }
        let copied = if full_path {
            paths
                .iter()
                .map(|path| path.display().to_string())
                .collect::<Vec<_>>()
        } else {
            paths
                .iter()
                .map(|path| {
                    path.file_name()
                        .map(|name| name.to_string_lossy().to_string())
                        .unwrap_or_else(|| path.display().to_string())
                })
                .collect::<Vec<_>>()
        };
        self.clipboard.text.set_plain(copied.join("\n"));
        self.status = if full_path {
            format!("Copied {} full path(s)", copied.len())
        } else {
            format!("Copied {} file name(s)", copied.len())
        };
    }

    pub(super) fn start_dired_goto_leader(&mut self) {
        self.pending_input = PendingInput::DiredGoto;
        self.status_info("Dired goto: press target key");
    }

    pub(super) fn open_dired_filter_prompt(&mut self) {
        let Some(_) = self.current_dired_state() else {
            return;
        };
        if self.dired_filter_preview_origin.is_none() {
            self.dired_filter_preview_origin = Some(self.dired_filter_query.clone());
        }
        self.focus = Focus::Minibuffer(MinibufferMode::DiredFilter);
        self.minibuffer.prompt = "dired-filter ".to_string();
        self.minibuffer
            .set_input(self.dired_filter_query.clone().unwrap_or_default());
        self.minibuffer.candidates.clear();
        self.minibuffer.selected = 0;
        self.status = "Type regex to filter dired entries".to_string();
    }

    pub(super) fn update_dired_filter_preview(&mut self) {
        let next = self.minibuffer.input.trim().to_string();
        if !next.is_empty() && RegexBuilder::new(&next).build().is_err() {
            self.status = "Invalid dired filter regex".to_string();
            return;
        }
        self.dired_filter_query = if next.is_empty() { None } else { Some(next) };
        if self.refresh_current_dired_buffer().is_ok() {
            self.status = self
                .dired_filter_query
                .as_ref()
                .map(|query| format!("Dired filter: {query}"))
                .unwrap_or_else(|| "Dired filter cleared".to_string());
        } else {
            self.status = "Failed to refresh dired filter".to_string();
        }
    }

    pub(super) fn resolve_dired_filter_submit(&mut self) {
        self.update_dired_filter_preview();
        self.dired_filter_preview_origin = None;
        self.focus = Focus::Editor;
    }

    pub(super) fn restore_dired_filter_preview(&mut self) {
        let Some(origin) = self.dired_filter_preview_origin.take() else {
            return;
        };
        self.dired_filter_query = origin;
        let _ = self.refresh_current_dired_buffer();
    }

    pub(crate) fn dired_filter_indicator(&self) -> Option<&str> {
        self.current_dired_state()
            .and(self.dired_filter_query.as_deref())
    }

    pub(super) fn dired_goto_from_leader_key(&mut self, key: KeyPress) {
        if key.code == Key::Esc {
            self.status_warn("Dired goto cancelled");
            return;
        }

        let Some(target) = goto_destination_from_key(key) else {
            self.status_warn("Unknown dired goto key");
            return;
        };
        let Some(target) = target else {
            self.status_error("Home directory is not available");
            return;
        };
        if !self.fs.path_exists(&target) {
            self.status_warn(format!("Path does not exist: {}", target.display()));
            return;
        }
        let _ = self.open_dired(target, true);
    }

    pub(super) fn dired_copy_entries(&mut self) {
        let paths = self.dired_selected_paths();
        if paths.is_empty() {
            self.status = "No entries selected to copy".to_string();
            return;
        }
        let count = paths.len();
        self.clipboard.files.paths = paths;
        self.clipboard.files.mode = Some(FileClipboardMode::Copy);
        self.status = format!("Staged {count} entries for copy");
    }

    pub(super) fn dired_cut_entries(&mut self) {
        let paths = self.dired_selected_paths();
        if paths.is_empty() {
            self.status = "No entries selected to cut".to_string();
            return;
        }
        let count = paths.len();
        self.clipboard.files.paths = paths;
        self.clipboard.files.mode = Some(FileClipboardMode::Cut);
        self.status = format!("Staged {count} entries for move");
    }

    pub(super) fn dired_paste_entries(&mut self) {
        let Some(mode) = self.clipboard.files.mode else {
            self.status = "No staged file entries".to_string();
            return;
        };
        if self.clipboard.files.paths.is_empty() {
            self.status = "No staged file entries".to_string();
            return;
        }
        let Some(target_dir) = self.current_dired_state().map(|state| state.cwd.clone()) else {
            return;
        };

        let sources = std::mem::take(&mut self.clipboard.files.paths);
        self.clipboard.files.mode = None;
        self.launch_dired_operation(target_dir.clone(), None, move || {
            let filesystem = RealFileSystem;
            let mut ok = 0usize;
            let mut skipped = 0usize;
            for source in sources {
                let Some(name) = source.file_name() else {
                    skipped += 1;
                    continue;
                };
                let mut destination = target_dir.join(name);
                if mode == FileClipboardMode::Copy && destination == source {
                    destination = duplicate_destination(&filesystem, &source, &target_dir);
                }
                if !validate_transfer(&source, &destination) {
                    skipped += 1;
                    continue;
                }
                let result = match mode {
                    FileClipboardMode::Copy => {
                        filesystem.copy_path_recursive(&source, &destination)
                    }
                    FileClipboardMode::Cut => filesystem.move_path(&source, &destination),
                };
                if result.is_ok() {
                    ok += 1;
                } else {
                    skipped += 1;
                }
            }
            Ok(match mode {
                FileClipboardMode::Copy => format!("Copied {ok} entries ({skipped} skipped)"),
                FileClipboardMode::Cut => format!("Moved {ok} entries ({skipped} skipped)"),
            })
        });
    }

    pub(super) fn dired_delete_entries(&mut self) {
        let paths = self.dired_selected_paths();
        if paths.is_empty() {
            self.status = "No entries selected to delete".to_string();
            return;
        }
        let count = paths.len();
        self.pending_dired = Some(PendingDiredAction::Delete { paths });
        self.focus = Focus::Minibuffer(MinibufferMode::ConfirmDiredDelete);
        self.minibuffer.prompt = format!("Delete {count} entries? (y/n) ");
        self.minibuffer.input.clear();
        self.minibuffer.candidates.clear();
        self.minibuffer.selected = 0;
        self.status = "Type y to delete or n to cancel".to_string();
    }

    pub(super) fn resolve_dired_delete_confirmation(&mut self, confirm: bool) {
        let Some(PendingDiredAction::Delete { paths }) = self.pending_dired.take() else {
            self.status = "No pending dired delete".to_string();
            self.focus = Focus::Editor;
            return;
        };
        if !confirm {
            self.focus = Focus::Editor;
            self.status = "Delete cancelled".to_string();
            return;
        }
        self.focus = Focus::Editor;
        let cwd = self
            .current_dired_state()
            .map(|state| state.cwd.clone())
            .unwrap_or_else(|| self.root_dir.clone());
        self.launch_dired_operation(cwd, None, move || {
            let filesystem = RealFileSystem;
            let mut deleted = 0usize;
            let mut failed = 0usize;
            for path in paths {
                if filesystem.remove_path_recursive(&path).is_ok() {
                    deleted += 1;
                } else {
                    failed += 1;
                }
            }
            Ok(format!("Deleted {deleted} entries ({failed} failed)"))
        });
    }

    pub(super) fn dired_prompt_rename(&mut self) {
        let Some(index) = self.current_dired_entry_index() else {
            self.status = "No dired entry selected".to_string();
            return;
        };
        let Some((entry_path, entry_name)) = self.current_dired_state().and_then(|state| {
            state
                .entries
                .get(index)
                .map(|entry| (entry.path.clone(), entry.name.clone()))
        }) else {
            self.status = "No dired entry selected".to_string();
            return;
        };

        self.pending_dired = Some(PendingDiredAction::Rename { source: entry_path });
        self.focus = Focus::Minibuffer(MinibufferMode::DiredRename);
        self.minibuffer.prompt = format!("Rename {} to: ", entry_name);
        self.minibuffer.set_input(entry_name);
        self.minibuffer.candidates.clear();
        self.minibuffer.selected = 0;
        self.status = "Type new file name and press Enter".to_string();
    }

    pub(super) fn resolve_dired_rename_submit(&mut self) {
        let Some(PendingDiredAction::Rename { source }) = self.pending_dired.take() else {
            self.status = "No pending dired rename".to_string();
            self.focus = Focus::Editor;
            return;
        };
        let Some(cwd) = self.current_dired_state().map(|state| state.cwd.clone()) else {
            self.status = "Rename failed: not in dired".to_string();
            self.focus = Focus::Editor;
            return;
        };
        let input = self.minibuffer.input.trim();
        if input.is_empty() {
            self.pending_dired = Some(PendingDiredAction::Rename { source });
            self.status = "Expected new file name".to_string();
            return;
        }

        let destination = normalize_path(Path::new(input), &cwd);
        if destination == source {
            self.focus = Focus::Editor;
            self.status = "Rename skipped: name unchanged".to_string();
            return;
        }
        if self.fs.path_exists(&destination) {
            self.pending_dired = Some(PendingDiredAction::Rename { source });
            self.status = format!("Rename failed: {} already exists", destination.display());
            return;
        }

        self.focus = Focus::Editor;
        let cwd = cwd.clone();
        let selected = destination.clone();
        self.launch_dired_operation(cwd, Some(selected), move || {
            RealFileSystem
                .move_path(&source, &destination)
                .map(|()| format!("Renamed to {}", destination.display()))
                .map_err(|error| format!("Rename failed: {error}"))
        });
    }

    pub(super) fn dired_prompt_add(&mut self) {
        let Some(cwd) = self.current_dired_state().map(|state| state.cwd.clone()) else {
            return;
        };
        self.pending_dired = Some(PendingDiredAction::Add { cwd });
        self.focus = Focus::Minibuffer(MinibufferMode::DiredAdd);
        self.minibuffer.prompt = "Add file (or dir ending with /): ".to_string();
        self.minibuffer.input.clear();
        self.minibuffer.candidates.clear();
        self.minibuffer.selected = 0;
        self.status = "Type path and press Enter".to_string();
    }

    pub(super) fn resolve_dired_add_submit(&mut self) {
        let Some(PendingDiredAction::Add { cwd }) = self.pending_dired.clone() else {
            self.status = "No pending dired add".to_string();
            self.focus = Focus::Editor;
            return;
        };
        let raw_input = self.minibuffer.input.trim();
        if raw_input.is_empty() {
            self.status = "Expected file or directory name".to_string();
            return;
        }

        let create_dir = raw_input.ends_with('/');
        let normalized_input = if create_dir {
            raw_input.trim_end_matches('/')
        } else {
            raw_input
        };
        if normalized_input.is_empty() {
            self.status = "Expected file or directory name".to_string();
            return;
        }
        let target = normalize_path(Path::new(normalized_input), &cwd);
        if self.fs.path_exists(&target) {
            self.status = format!("Path already exists: {}", target.display());
            return;
        }

        let result = if create_dir {
            self.fs.create_dir_all(&target)
        } else {
            self.fs.create_file(&target)
        };
        match result {
            Ok(()) => {
                self.pending_dired = None;
                self.focus = Focus::Editor;
                self.invalidate_project_search_cache();
                let _ = self.refresh_current_dired_buffer_with_selection(Some(&target));
                self.status = if create_dir {
                    format!("Created directory {}", target.display())
                } else {
                    format!("Created file {}", target.display())
                };
            }
            Err(err) => {
                self.status = format!("Create failed: {err}");
            }
        }
    }

    pub(super) fn dired_prompt_archive_confirmation(&mut self, format: DiredArchiveFormat) {
        let Some(cwd) = self.current_dired_state().map(|state| state.cwd.clone()) else {
            return;
        };
        let paths = self.dired_selected_paths();
        if paths.is_empty() {
            self.status = "No entries selected to archive".to_string();
            return;
        }

        let output_path = (0usize..)
            .map(|idx| cwd.join(archive_output_name(format, idx)))
            .find(|path| !self.fs.path_exists(path))
            .unwrap_or_else(|| cwd.join(archive_output_name(format, 0)));
        let entry_count = paths.len();
        let display_name = output_path
            .file_name()
            .map(|name| name.to_string_lossy().to_string())
            .unwrap_or_else(|| output_path.display().to_string());

        self.pending_dired = Some(PendingDiredAction::Archive(PendingDiredArchive {
            paths,
            output_path,
            format,
        }));
        self.focus = Focus::Minibuffer(MinibufferMode::ConfirmDiredArchive);
        self.minibuffer.prompt =
            format!("Create {display_name} from {entry_count} entries? (y/n) ");
        self.minibuffer.input.clear();
        self.minibuffer.candidates.clear();
        self.minibuffer.selected = 0;
        self.status = "Type y to archive or n to cancel".to_string();
    }

    pub(super) fn resolve_dired_archive_confirmation(&mut self, confirm: bool) {
        let Some(PendingDiredAction::Archive(pending)) = self.pending_dired.take() else {
            self.status = "No pending dired archive".to_string();
            self.focus = Focus::Editor;
            return;
        };
        if !confirm {
            self.focus = Focus::Editor;
            self.status = "Archive cancelled".to_string();
            return;
        }
        let Some(cwd) = self.current_dired_state().map(|state| state.cwd.clone()) else {
            self.status = "Archive failed: not in dired".to_string();
            self.focus = Focus::Editor;
            return;
        };
        let archive_paths = archive_relative_paths(&pending.paths, &cwd);
        if archive_paths.is_empty() {
            self.status = "Archive failed: no valid entries".to_string();
            self.focus = Focus::Editor;
            return;
        }

        self.focus = Focus::Editor;
        let output_path = pending.output_path;
        let destination = output_path.clone();
        let format = pending.format;
        self.launch_dired_operation(cwd.clone(), None, move || {
            let result = match format {
                DiredArchiveFormat::Zip => create_zip_archive(&output_path, &cwd, &archive_paths),
                DiredArchiveFormat::TarGz => {
                    create_tar_gz_archive(&output_path, &cwd, &archive_paths)
                }
            };
            result
                .map(|()| format!("Created {}", destination.display()))
                .map_err(|error| format!("Archive failed: {error}"))
        });
    }

    pub(super) fn dired_prompt_extract_confirmation(
        &mut self,
        archive_path: PathBuf,
        format: DiredExtractFormat,
    ) {
        let Some(cwd) = self.current_dired_state().map(|state| state.cwd.clone()) else {
            return;
        };
        let output_dir = next_extract_output_dir(self.fs.as_ref(), &cwd, &archive_path);
        let archive_name = archive_path
            .file_name()
            .map(|name| name.to_string_lossy().to_string())
            .unwrap_or_else(|| archive_path.display().to_string());
        let output_name = output_dir
            .file_name()
            .map(|name| name.to_string_lossy().to_string())
            .unwrap_or_else(|| output_dir.display().to_string());

        self.pending_dired = Some(PendingDiredAction::Extract(PendingDiredExtract {
            archive_path,
            output_dir,
            format,
        }));
        self.focus = Focus::Minibuffer(MinibufferMode::ConfirmDiredExtract);
        self.minibuffer.prompt = format!("Extract {archive_name} to {output_name}/? (y/n) ");
        self.minibuffer.input.clear();
        self.minibuffer.candidates.clear();
        self.minibuffer.selected = 0;
        self.status = "Type y to extract or n to cancel".to_string();
    }

    pub(super) fn resolve_dired_extract_confirmation(&mut self, confirm: bool) {
        let Some(PendingDiredAction::Extract(pending)) = self.pending_dired.take() else {
            self.status = "No pending dired extract".to_string();
            self.focus = Focus::Editor;
            return;
        };
        if !confirm {
            self.focus = Focus::Editor;
            self.status = "Extract cancelled".to_string();
            return;
        }

        self.focus = Focus::Editor;
        let archive_path = pending.archive_path;
        let output_dir = pending.output_dir;
        let cwd = self
            .current_dired_state()
            .map(|state| state.cwd.clone())
            .unwrap_or_else(|| self.root_dir.clone());
        let format = pending.format;
        self.launch_dired_operation(cwd, None, move || {
            let result = match format {
                DiredExtractFormat::Zip => extract_zip_archive(&archive_path, &output_dir),
                DiredExtractFormat::TarGz => extract_tar_gz_archive(&archive_path, &output_dir),
            };
            result
                .map(|()| format!("Extracted to {}", output_dir.display()))
                .map_err(|error| format!("Extract failed: {error}"))
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn row_builder_and_renderer_include_details() {
        let rows = build_rows(
            &[DiredEntry {
                path: PathBuf::from("/tmp/a.rs"),
                name: "a.rs".to_string(),
                is_dir: false,
                marked: true,
                extension: Some("rs".to_string()),
                size_bytes: 42,
                modified_unix_secs: Some(1_704_067_200),
            }],
            true,
        );
        let rendered = render_text(&rows);
        assert!(rendered.contains("* 📄 a.rs"));
        assert!(rendered.contains("2024-01-01"));
    }

    #[test]
    fn row_windows_use_cached_global_alignment_including_offscreen_directories() {
        let entry = |name: &str, is_dir| DiredEntry {
            path: PathBuf::from(name),
            name: name.to_string(),
            is_dir,
            marked: false,
            extension: None,
            size_bytes: 42,
            modified_unix_secs: Some(1_704_067_200),
        };
        let mut state = DiredState::new(
            PathBuf::from("/tmp"),
            vec![
                entry("a", false),
                entry("目录-long-name", true),
                entry("b", false),
            ],
        );
        assert_eq!(
            state.details_name_width(),
            "目录-long-name/".chars().count()
        );
        let full = build_rows(&state.entries, true);
        for top in [0, 2] {
            let window =
                build_rows_window(&state.entries, true, state.details_name_width(), top, 1);
            assert_eq!(window.len(), 1);
            assert_eq!(render_text(&window), render_text(&full[top..top + 1]));
        }
        assert!(
            build_rows_window(&state.entries, true, state.details_name_width(), 0, 0).is_empty()
        );
        assert!(
            build_rows_window(
                &state.entries,
                true,
                state.details_name_width(),
                usize::MAX,
                1
            )
            .is_empty()
        );

        state.replace_entries(vec![entry("a", false)]);
        assert_eq!(state.details_name_width(), 1);
        let window = build_rows_window(&state.entries, true, state.details_name_width(), 0, 1);
        assert_eq!(
            render_text(&window),
            render_text(&build_rows(&state.entries, true))
        );
        state.replace_entries(Vec::new());
        assert_eq!(state.details_name_width(), 0);
    }

    #[test]
    fn goto_destination_mapping_resolves_known_keys() {
        #[cfg(windows)]
        let event = KeyPress::new(Key::Char('h'), KeyModifiers::NONE);
        #[cfg(not(windows))]
        let event = KeyPress::new(Key::Char('s'), KeyModifiers::NONE);

        let target = goto_destination_from_key(event)
            .expect("known key")
            .expect("resolved path");

        #[cfg(windows)]
        assert!(target.is_absolute());
        #[cfg(not(windows))]
        assert_eq!(target, PathBuf::from("/mnt/ssd1"));
    }

    #[test]
    #[cfg(not(windows))]
    fn goto_destination_mapping_uses_notes_and_shift_n_on_linux() {
        let home = std::env::var_os("HOME").map(PathBuf::from).expect("home");
        let notes = goto_destination_from_key(KeyPress::new(Key::Char('n'), KeyModifiers::NONE))
            .expect("notes key")
            .expect("notes path");
        let nvme = goto_destination_from_key(KeyPress::new(Key::Char('N'), KeyModifiers::SHIFT))
            .expect("nvme key")
            .expect("nvme path");

        assert_eq!(notes, home.join("Documents").join("Notes"));
        assert_eq!(nvme, PathBuf::from("/mnt/data1"));
    }
}
