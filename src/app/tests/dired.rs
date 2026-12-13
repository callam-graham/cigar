use super::*;
use crate::app::dired::DIRED_HISTORY_LIMIT;
use flate2::read::GzDecoder;
use flate2::write::GzEncoder;
use std::cell::RefCell;
use std::io::{self, Write};
use std::rc::Rc;
use tar::Archive as TarArchive;
use tar::Builder as TarBuilder;
use zip::CompressionMethod;
use zip::ZipArchive;
use zip::write::{ExtendedFileOptions, FileOptions, ZipWriter};

struct StubExternalLauncher {
    launches: Rc<RefCell<Vec<(String, PathBuf)>>>,
    result: io::Result<()>,
}

impl ExternalLauncher for StubExternalLauncher {
    fn open(&self, program: &str, path: &Path) -> io::Result<()> {
        self.launches
            .borrow_mut()
            .push((program.to_string(), path.to_path_buf()));
        self.result
            .as_ref()
            .map(|_| ())
            .map_err(|err| io::Error::new(err.kind(), err.to_string()))
    }
}

fn test_home_dir() -> PathBuf {
    #[cfg(windows)]
    {
        std::env::var_os("USERPROFILE")
            .map(PathBuf::from)
            .or_else(|| {
                let drive = std::env::var_os("HOMEDRIVE")?;
                let path = std::env::var_os("HOMEPATH")?;
                Some(PathBuf::from(drive).join(path))
            })
            .expect("home")
    }

    #[cfg(not(windows))]
    {
        std::env::var_os("HOME").map(PathBuf::from).expect("home")
    }
}

#[test]
fn opening_directory_creates_dired_buffer() {
    let tmp = unique_tmp_dir();
    let dir = tmp.join("docs");
    fs::create_dir_all(&dir).expect("mkdir");
    fs::write(dir.join("note.md"), "hello\n").expect("write");

    let app = App::new_with_initial_path(Some(dir.clone())).expect("app");
    assert!(matches!(
        app.editor.current().major_mode,
        MajorMode::Dired(_)
    ));
    assert_eq!(app.editor.current().path.as_deref(), Some(dir.as_path()));
    assert!(app.editor.current().text.to_string().contains("note.md"));
    let _ = fs::remove_dir_all(tmp);
}

#[test]
fn ctrl_alt_shift_d_opens_dired_mode() {
    let tmp = unique_tmp_dir();
    fs::write(tmp.join("a.txt"), "x\n").expect("write");

    let mut app = App::new().expect("app");
    app.root_dir = tmp.clone();
    app.handle_key(key(
        Key::Char('D'),
        KeyModifiers::CONTROL | KeyModifiers::ALT | KeyModifiers::SHIFT,
    ));

    assert!(matches!(
        app.editor.current().major_mode,
        MajorMode::Dired(_)
    ));
    let _ = fs::remove_dir_all(tmp);
}

#[test]
fn ctrl_alt_shift_d_from_file_opens_parent_directory() {
    let tmp = unique_tmp_dir();
    let nested = tmp.join("workspace/src");
    fs::create_dir_all(&nested).expect("mkdir");
    let file = nested.join("main.rs");
    fs::write(&file, "fn main() {}\n").expect("write");

    let mut app = App::new_with_initial_path(Some(file)).expect("app");
    assert!(matches!(app.editor.current().major_mode, MajorMode::Text));

    app.handle_key(key(
        Key::Char('D'),
        KeyModifiers::CONTROL | KeyModifiers::ALT | KeyModifiers::SHIFT,
    ));

    assert!(matches!(
        app.editor.current().major_mode,
        MajorMode::Dired(_)
    ));
    assert_eq!(app.editor.current().path.as_deref(), Some(nested.as_path()));
    let _ = fs::remove_dir_all(tmp);
}

#[test]
fn dired_question_opens_mode_help_popup() {
    let tmp = unique_tmp_dir();
    fs::write(tmp.join("a.txt"), "x\n").expect("write");

    let mut app = App::new_with_initial_path(Some(tmp.clone())).expect("app");
    app.handle_key(key(Key::Char('?'), KeyModifiers::NONE));

    assert!(app.is_leader_popup_visible());
    assert!(
        app.leader_popup_entries()
            .iter()
            .any(|entry| entry.contains("dotfiles"))
    );
    assert!(
        app.leader_popup_entries()
            .iter()
            .any(|entry| entry.contains("dired goto"))
    );

    let _ = fs::remove_dir_all(tmp);
}

#[test]
fn dired_reuses_single_dired_buffer() {
    let tmp = unique_tmp_dir();
    let dir_a = tmp.join("a");
    let dir_b = tmp.join("b");
    fs::create_dir_all(&dir_a).expect("mkdir a");
    fs::create_dir_all(&dir_b).expect("mkdir b");

    let mut app = App::new_with_initial_path(Some(dir_a.clone())).expect("app");
    app.open_dired(dir_b.clone(), true).expect("open b");
    let dired_count = app
        .editor
        .buffers
        .iter()
        .filter(|buffer| matches!(buffer.major_mode, MajorMode::Dired(_)))
        .count();
    assert_eq!(dired_count, 1);
    assert_eq!(app.editor.current().path.as_deref(), Some(dir_b.as_path()));

    let _ = fs::remove_dir_all(tmp);
}

#[test]
fn stale_dired_directory_results_cannot_replace_a_newer_location() {
    let tmp = unique_tmp_dir();
    let dir_a = tmp.join("a");
    let dir_b = tmp.join("b");
    fs::create_dir_all(&dir_a).expect("mkdir a");
    fs::create_dir_all(&dir_b).expect("mkdir b");
    fs::write(dir_b.join("current.txt"), "current\n").expect("write current");

    let mut app = App::new_with_initial_path(Some(dir_a.clone())).expect("app");
    let buffer_id = app.editor.current().id;
    let stale_generation = app.dired_load_generation;
    app.open_dired(dir_b.clone(), true).expect("open b");

    let stale = DiredEntry {
        path: dir_a.join("stale.txt"),
        name: "stale.txt".into(),
        is_dir: false,
        marked: false,
        extension: Some("txt".into()),
        size_bytes: 0,
        modified_unix_secs: None,
    };
    assert!(!app.apply_dired_directory_result(
        stale_generation,
        buffer_id,
        dir_a.clone(),
        None,
        Vec::new(),
        Ok(vec![stale]),
    ));
    assert_eq!(app.current_dired_state().unwrap().cwd, dir_b);
    assert!(app.editor.current().text.to_string().contains("current.txt"));
    assert!(!app.editor.current().text.to_string().contains("stale.txt"));

    let _ = fs::remove_dir_all(tmp);
}

#[test]
fn dired_dotfiles_toggle_controls_visibility() {
    let tmp = unique_tmp_dir();
    let dir = tmp.join("dir");
    fs::create_dir_all(&dir).expect("mkdir");
    fs::write(dir.join(".hidden"), "h\n").expect("write hidden");
    fs::write(dir.join("shown"), "s\n").expect("write shown");

    let mut app = App::new_with_initial_path(Some(dir.clone())).expect("app");
    let initial = app.editor.current().text.to_string();
    assert!(initial.contains("shown"));
    assert!(!initial.contains(".hidden"));

    app.handle_key(key(Key::Char('.'), KeyModifiers::NONE));
    let toggled = app.editor.current().text.to_string();
    assert!(toggled.contains(".hidden"));

    let _ = fs::remove_dir_all(tmp);
}

#[test]
fn dired_sort_toggle_keeps_directories_first_and_reorders_files() {
    let tmp = unique_tmp_dir();
    let dir = tmp.join("dir");
    let subdir = dir.join("aaa");
    fs::create_dir_all(&subdir).expect("mkdir");
    fs::write(dir.join("z-last.txt"), "z\n").expect("write z");
    std::thread::sleep(std::time::Duration::from_millis(5));
    fs::write(dir.join("a-first.txt"), "a\n").expect("write a");

    let mut app = App::new_with_initial_path(Some(dir.clone())).expect("app");
    let initial = app.editor.current().text.to_string();
    let dir_pos = initial.find("aaa/").expect("dir row");
    let newer_file_pos = initial.find("a-first.txt").expect("newer file row");
    let older_file_pos = initial.find("z-last.txt").expect("older file row");
    assert!(dir_pos < newer_file_pos);
    assert!(newer_file_pos < older_file_pos);

    app.handle_key(key(Key::Char('s'), KeyModifiers::NONE));

    let sorted = app.editor.current().text.to_string();
    let dir_pos = sorted.find("aaa/").expect("dir row");
    let alpha_a = sorted.find("a-first.txt").expect("a row");
    let alpha_z = sorted.find("z-last.txt").expect("z row");
    assert!(dir_pos < alpha_a);
    assert!(alpha_a < alpha_z);
    assert!(app.status.contains("files A-Z"));

    let _ = fs::remove_dir_all(tmp);
}

#[test]
fn dired_details_toggle_changes_rendered_line() {
    let tmp = unique_tmp_dir();
    let dir = tmp.join("dir");
    fs::create_dir_all(&dir).expect("mkdir");
    fs::write(dir.join("data.bin"), "1234567890\n").expect("write");

    let mut app = App::new_with_initial_path(Some(dir.clone())).expect("app");
    let before = app.editor.current().text.to_string();
    app.handle_key(key(Key::Char('t'), KeyModifiers::NONE));
    let after = app.editor.current().text.to_string();

    assert_ne!(before, after);
    assert!(after.contains("B"));
    assert!(after.contains('-'));

    let _ = fs::remove_dir_all(tmp);
}

#[test]
fn dired_copy_name_and_path_to_clipboard() {
    let tmp = unique_tmp_dir();
    let dir = tmp.join("dir");
    fs::create_dir_all(&dir).expect("mkdir");
    let file = dir.join("file.txt");
    fs::write(&file, "x\n").expect("write");

    let mut app = App::new_with_initial_path(Some(dir.clone())).expect("app");
    app.handle_key(key(Key::Char('c'), KeyModifiers::NONE));
    assert_eq!(app.clipboard.text.text, "file.txt");

    app.handle_key(key(Key::Char('C'), KeyModifiers::SHIFT));
    assert_eq!(app.clipboard.text.text, file.display().to_string());
    let _ = fs::remove_dir_all(tmp);
}

#[test]
fn dired_goto_home_shortcut_navigates() {
    let home = test_home_dir();
    let mut app = App::new().expect("app");
    app.root_dir = home.clone();
    app.open_dired(home.clone(), true).expect("open dired");

    app.handle_key(key(Key::Char('g'), KeyModifiers::NONE));
    assert!(matches!(app.pending_input, PendingInput::DiredGoto));
    app.handle_key(key(Key::Char('h'), KeyModifiers::NONE));

    assert!(matches!(
        app.editor.current().major_mode,
        MajorMode::Dired(_)
    ));
    assert_eq!(app.editor.current().path.as_deref(), Some(home.as_path()));
    assert!(matches!(app.pending_input, PendingInput::None));
}

#[test]
fn dired_right_arrow_opens_selected_file() {
    let tmp = unique_tmp_dir();
    let dir = tmp.join("workspace");
    fs::create_dir_all(&dir).expect("mkdir");
    let file = dir.join("main.rs");
    fs::write(&file, "fn main() {}\n").expect("write");

    let mut app = App::new_with_initial_path(Some(dir.clone())).expect("app");
    app.handle_key(key(Key::Right, KeyModifiers::NONE));

    assert!(matches!(app.editor.current().major_mode, MajorMode::Text));
    assert_eq!(app.editor.current().path.as_deref(), Some(file.as_path()));
    let _ = fs::remove_dir_all(tmp);
}

#[test]
fn dired_copy_and_delete_file_ops_work() {
    let tmp = unique_tmp_dir();
    let source_dir = tmp.join("source");
    let target_dir = tmp.join("target");
    fs::create_dir_all(&source_dir).expect("mkdir source");
    fs::create_dir_all(&target_dir).expect("mkdir target");
    let source_file = source_dir.join("copy.txt");
    fs::write(&source_file, "payload\n").expect("write source");

    let mut app = App::new_with_initial_path(Some(source_dir.clone())).expect("app");
    app.handle_key(key(Key::Char('c'), KeyModifiers::CONTROL));

    app.open_dired(target_dir.clone(), true)
        .expect("open target");
    app.handle_key(key(Key::Char('v'), KeyModifiers::CONTROL));
    assert_eq!(
        fs::read_to_string(target_dir.join("copy.txt")).expect("read pasted"),
        "payload\n"
    );
    assert!(app.clipboard.files.paths.is_empty());
    assert!(app.clipboard.files.mode.is_none());

    app.open_dired(source_dir.clone(), true)
        .expect("open source");
    app.handle_key(key(Key::Char('D'), KeyModifiers::SHIFT));
    assert_eq!(
        app.focus,
        Focus::Minibuffer(MinibufferMode::ConfirmDiredDelete)
    );
    app.handle_key(key(Key::Char('y'), KeyModifiers::NONE));
    assert!(!source_file.exists());

    let _ = fs::remove_dir_all(tmp);
}

#[test]
fn dired_rename_entry_via_minibuffer_prompt() {
    let tmp = unique_tmp_dir();
    let dir = tmp.join("dir");
    fs::create_dir_all(&dir).expect("mkdir");
    let old_path = dir.join("old.txt");
    let new_path = dir.join("new.txt");
    fs::write(&old_path, "x\n").expect("write");

    let mut app = App::new_with_initial_path(Some(dir.clone())).expect("app");
    move_cursor_to_dired_path(&mut app, &old_path);
    app.handle_key(key(Key::Char('r'), KeyModifiers::NONE));
    assert_eq!(app.focus, Focus::Minibuffer(MinibufferMode::DiredRename));

    app.minibuffer.input = "new.txt".to_string();
    app.handle_key(key(Key::Enter, KeyModifiers::NONE));

    assert!(new_path.exists());
    assert!(!old_path.exists());
    assert_eq!(app.focus, Focus::Editor);
    assert_eq!(dired_entry_path_at_cursor(&app), Some(new_path.clone()));
    let _ = fs::remove_dir_all(tmp);
}

#[test]
fn dired_rename_minibuffer_supports_visible_cursor_navigation() {
    let tmp = unique_tmp_dir();
    let dir = tmp.join("dir");
    fs::create_dir_all(&dir).expect("mkdir");
    let old_path = dir.join("old.txt");
    let new_path = dir.join("old-2.txt");
    fs::write(&old_path, "x\n").expect("write");

    let mut app = App::new_with_initial_path(Some(dir.clone())).expect("app");
    move_cursor_to_dired_path(&mut app, &old_path);
    app.handle_key(key(Key::Char('r'), KeyModifiers::NONE));
    assert_eq!(app.focus, Focus::Minibuffer(MinibufferMode::DiredRename));
    assert_eq!(app.minibuffer.input, "old.txt");
    assert_eq!(app.minibuffer.cursor, "old.txt".chars().count());

    for _ in 0..4 {
        app.handle_key(key(Key::Left, KeyModifiers::NONE));
    }
    assert_eq!(app.minibuffer.cursor, 3);

    app.handle_key(key(Key::Right, KeyModifiers::NONE));
    assert_eq!(app.minibuffer.cursor, 4);
    app.handle_key(key(Key::Left, KeyModifiers::NONE));
    assert_eq!(app.minibuffer.cursor, 3);

    app.minibuffer.set_input("old-file.txt".to_string());
    app.handle_key(key(Key::Home, KeyModifiers::NONE));
    assert_eq!(app.minibuffer.cursor, 0);
    app.handle_key(key(Key::Right, KeyModifiers::CONTROL));
    assert_eq!(app.minibuffer.cursor, 4);
    app.handle_key(key(Key::Right, KeyModifiers::CONTROL));
    assert_eq!(app.minibuffer.cursor, 9);
    app.handle_key(key(Key::Left, KeyModifiers::CONTROL));
    assert_eq!(app.minibuffer.cursor, 4);
    app.handle_key(key(Key::End, KeyModifiers::NONE));
    assert_eq!(app.minibuffer.cursor, 12);

    app.minibuffer.set_input("old.txt".to_string());
    for _ in 0..4 {
        app.handle_key(key(Key::Left, KeyModifiers::NONE));
    }

    app.handle_key(key(Key::Char('-'), KeyModifiers::NONE));
    app.handle_key(key(Key::Char('2'), KeyModifiers::NONE));
    app.handle_key(key(Key::Enter, KeyModifiers::NONE));

    assert!(new_path.exists());
    assert!(!old_path.exists());
    assert_eq!(app.focus, Focus::Editor);
    let _ = fs::remove_dir_all(tmp);
}

#[test]
fn dired_add_file_and_directory_via_minibuffer_prompt() {
    let tmp = unique_tmp_dir();
    let dir = tmp.join("dir");
    fs::create_dir_all(&dir).expect("mkdir");

    let mut app = App::new_with_initial_path(Some(dir.clone())).expect("app");
    app.handle_key(key(Key::Char('a'), KeyModifiers::NONE));
    assert_eq!(app.focus, Focus::Minibuffer(MinibufferMode::DiredAdd));
    app.minibuffer.input = "created.txt".to_string();
    app.handle_key(key(Key::Enter, KeyModifiers::NONE));
    assert!(dir.join("created.txt").exists());
    assert_eq!(app.focus, Focus::Editor);
    assert_eq!(
        app.current_dired_state()
            .and_then(|state| state.entries.get(app.editor.current().line_col().0))
            .map(|entry| entry.path.as_path()),
        Some(dir.join("created.txt").as_path())
    );

    app.handle_key(key(Key::Char('a'), KeyModifiers::NONE));
    assert_eq!(app.focus, Focus::Minibuffer(MinibufferMode::DiredAdd));
    app.minibuffer.input = "new_dir/".to_string();
    app.handle_key(key(Key::Enter, KeyModifiers::NONE));
    assert!(dir.join("new_dir").is_dir());
    assert_eq!(app.focus, Focus::Editor);
    assert_eq!(
        app.current_dired_state()
            .and_then(|state| state.entries.get(app.editor.current().line_col().0))
            .map(|entry| entry.path.as_path()),
        Some(dir.join("new_dir").as_path())
    );
    let _ = fs::remove_dir_all(tmp);
}

#[test]
fn enter_on_zip_archive_prompts_and_extracts() {
    let tmp = unique_tmp_dir();
    let dir = tmp.join("dir");
    fs::create_dir_all(&dir).expect("mkdir");
    let archive_path = dir.join("bundle.zip");
    let file = fs::File::create(&archive_path).expect("create zip");
    let mut zip = ZipWriter::new(file);
    let options =
        FileOptions::<ExtendedFileOptions>::default().compression_method(CompressionMethod::Stored);
    zip.start_file("nested/hello.txt", options)
        .expect("start zip entry");
    zip.write_all(b"hello\n").expect("write zip entry");
    zip.finish().expect("finish zip");

    let mut app = App::new_with_initial_path(Some(dir.clone())).expect("app");
    move_cursor_to_dired_path(&mut app, &archive_path);
    app.handle_key(key(Key::Enter, KeyModifiers::NONE));
    assert_eq!(
        app.focus,
        Focus::Minibuffer(MinibufferMode::ConfirmDiredExtract)
    );
    assert!(app.minibuffer.prompt.contains("bundle.zip"));

    app.handle_key(key(Key::Char('y'), KeyModifiers::NONE));

    let extracted = dir.join("bundle").join("nested").join("hello.txt");
    assert_eq!(
        fs::read_to_string(&extracted).expect("read extracted"),
        "hello\n"
    );
    assert_eq!(app.focus, Focus::Editor);
    let _ = fs::remove_dir_all(tmp);
}

#[test]
fn enter_on_tar_gz_archive_prompts_and_extracts() {
    let tmp = unique_tmp_dir();
    let dir = tmp.join("dir");
    fs::create_dir_all(&dir).expect("mkdir");
    let archive_path = dir.join("bundle.tar.gz");
    let file = fs::File::create(&archive_path).expect("create tar.gz");
    let encoder = GzEncoder::new(file, flate2::Compression::default());
    let mut builder = TarBuilder::new(encoder);
    let mut header = tar::Header::new_gnu();
    let body = b"hello tar\n";
    header.set_size(body.len() as u64);
    header.set_mode(0o644);
    header.set_cksum();
    builder
        .append_data(&mut header, "nested/hello.txt", &body[..])
        .expect("append tar entry");
    let encoder = builder.into_inner().expect("finish tar builder");
    encoder.finish().expect("finish gzip stream");

    let mut app = App::new_with_initial_path(Some(dir.clone())).expect("app");
    move_cursor_to_dired_path(&mut app, &archive_path);
    app.handle_key(key(Key::Enter, KeyModifiers::NONE));
    assert_eq!(
        app.focus,
        Focus::Minibuffer(MinibufferMode::ConfirmDiredExtract)
    );
    assert!(app.minibuffer.prompt.contains("bundle.tar.gz"));

    app.handle_key(key(Key::Char('y'), KeyModifiers::NONE));

    let extracted = dir.join("bundle").join("nested").join("hello.txt");
    assert_eq!(
        fs::read_to_string(&extracted).expect("read extracted"),
        "hello tar\n"
    );
    assert_eq!(app.focus, Focus::Editor);
    let _ = fs::remove_dir_all(tmp);
}

#[test]
fn enter_on_image_launches_feh() {
    let tmp = unique_tmp_dir();
    let dir = tmp.join("dir");
    fs::create_dir_all(&dir).expect("mkdir");
    let image = dir.join("photo.PNG");
    fs::write(&image, "not really an image").expect("write image");

    let launches = Rc::new(RefCell::new(Vec::new()));
    let mut app = App::new_with_initial_path(Some(dir.clone())).expect("app");
    app.external_launcher = Box::new(StubExternalLauncher {
        launches: launches.clone(),
        result: Ok(()),
    });

    move_cursor_to_dired_path(&mut app, &image);
    app.handle_key(key(Key::Enter, KeyModifiers::NONE));

    assert_eq!(
        launches.borrow().as_slice(),
        &[("feh".to_string(), image.clone())]
    );
    assert!(matches!(
        app.editor.current().major_mode,
        MajorMode::Dired(_)
    ));
    assert_eq!(app.editor.current().path.as_deref(), Some(dir.as_path()));
    assert_eq!(app.status, format!("Opened {} in feh", image.display()));
    let _ = fs::remove_dir_all(tmp);
}

#[test]
fn enter_on_video_launches_mpv() {
    let tmp = unique_tmp_dir();
    let dir = tmp.join("dir");
    fs::create_dir_all(&dir).expect("mkdir");
    let video = dir.join("clip.mkv");
    fs::write(&video, "not really a video").expect("write video");

    let launches = Rc::new(RefCell::new(Vec::new()));
    let mut app = App::new_with_initial_path(Some(dir.clone())).expect("app");
    app.external_launcher = Box::new(StubExternalLauncher {
        launches: launches.clone(),
        result: Ok(()),
    });

    move_cursor_to_dired_path(&mut app, &video);
    app.handle_key(key(Key::Enter, KeyModifiers::NONE));

    assert_eq!(
        launches.borrow().as_slice(),
        &[("mpv".to_string(), video.clone())]
    );
    assert!(matches!(
        app.editor.current().major_mode,
        MajorMode::Dired(_)
    ));
    assert_eq!(app.status, format!("Opened {} in mpv", video.display()));
    let _ = fs::remove_dir_all(tmp);
}

#[cfg(target_os = "linux")]
#[test]
fn enter_on_pdf_launches_evince() {
    let tmp = unique_tmp_dir();
    let dir = tmp.join("dir");
    fs::create_dir_all(&dir).expect("mkdir");
    let pdf = dir.join("guide.PDF");
    fs::write(&pdf, "not really a pdf").expect("write pdf");

    let launches = Rc::new(RefCell::new(Vec::new()));
    let mut app = App::new_with_initial_path(Some(dir.clone())).expect("app");
    app.external_launcher = Box::new(StubExternalLauncher {
        launches: launches.clone(),
        result: Ok(()),
    });

    move_cursor_to_dired_path(&mut app, &pdf);
    app.handle_key(key(Key::Enter, KeyModifiers::NONE));

    assert_eq!(
        launches.borrow().as_slice(),
        &[("evince".to_string(), pdf.clone())]
    );
    assert!(matches!(
        app.editor.current().major_mode,
        MajorMode::Dired(_)
    ));
    assert_eq!(app.editor.current().path.as_deref(), Some(dir.as_path()));
    assert_eq!(app.status, format!("Opened {} in evince", pdf.display()));
    let _ = fs::remove_dir_all(tmp);
}

#[test]
fn enter_on_image_reports_missing_feh() {
    let tmp = unique_tmp_dir();
    let dir = tmp.join("dir");
    fs::create_dir_all(&dir).expect("mkdir");
    let image = dir.join("photo.png");
    fs::write(&image, "not really an image").expect("write image");

    let launches = Rc::new(RefCell::new(Vec::new()));
    let mut app = App::new_with_initial_path(Some(dir.clone())).expect("app");
    app.external_launcher = Box::new(StubExternalLauncher {
        launches: launches.clone(),
        result: Err(io::Error::new(io::ErrorKind::NotFound, "missing")),
    });

    move_cursor_to_dired_path(&mut app, &image);
    app.handle_key(key(Key::Enter, KeyModifiers::NONE));

    assert_eq!(
        launches.borrow().as_slice(),
        &[("feh".to_string(), image.clone())]
    );
    assert!(matches!(
        app.editor.current().major_mode,
        MajorMode::Dired(_)
    ));
    assert_eq!(app.status, "feh is not installed");
    let _ = fs::remove_dir_all(tmp);
}

#[test]
fn dired_mutations_invalidate_project_search_cache() {
    let tmp = unique_tmp_dir();
    let dir = tmp.join("dir");
    fs::create_dir_all(&dir).expect("mkdir");
    let original = dir.join("old.txt");
    fs::write(&original, "old\n").expect("write old");

    let mut app = App::new_with_initial_path(Some(dir.clone())).expect("app");
    app.root_dir = dir.clone();

    let initial = app.project_file_paths();
    assert_eq!(initial, vec![original.clone()]);
    assert!(app.project_files_cache.is_some());

    app.handle_key(key(Key::Char('a'), KeyModifiers::NONE));
    app.minibuffer.input = "created.txt".to_string();
    app.handle_key(key(Key::Enter, KeyModifiers::NONE));
    assert!(app.project_files_cache.is_none());
    let created = dir.join("created.txt");
    let after_add = app.project_file_paths();
    assert!(after_add.contains(&created));

    move_cursor_to_dired_path(&mut app, &original);
    app.handle_key(key(Key::Char('r'), KeyModifiers::NONE));
    app.minibuffer.input = "renamed.txt".to_string();
    app.handle_key(key(Key::Enter, KeyModifiers::NONE));
    assert!(app.project_files_cache.is_none());
    let renamed = dir.join("renamed.txt");
    let after_rename = app.project_file_paths();
    assert!(after_rename.contains(&renamed));
    assert!(!after_rename.contains(&original));

    move_cursor_to_dired_path(&mut app, &created);
    app.handle_key(key(Key::Char('D'), KeyModifiers::SHIFT));
    app.handle_key(key(Key::Char('y'), KeyModifiers::NONE));
    assert!(app.project_files_cache.is_none());
    let after_delete = app.project_file_paths();
    assert!(!after_delete.contains(&created));

    let _ = fs::remove_dir_all(tmp);
}

#[test]
fn dired_filter_updates_live_and_cancel_restores_entries() {
    let tmp = unique_tmp_dir();
    let dir = tmp.join("dir");
    fs::create_dir_all(&dir).expect("mkdir");
    let alpha = dir.join("alpha.txt");
    let beta = dir.join("beta.txt");
    fs::write(&alpha, "a\n").expect("write alpha");
    fs::write(&beta, "b\n").expect("write beta");

    let mut app = App::new_with_initial_path(Some(dir.clone())).expect("app");
    assert!(app.editor.current().text.to_string().contains("alpha.txt"));
    assert!(app.editor.current().text.to_string().contains("beta.txt"));

    app.handle_key(key(Key::Char('f'), KeyModifiers::NONE));
    assert_eq!(app.focus, Focus::Minibuffer(MinibufferMode::DiredFilter));
    app.handle_key(key(Key::Char('^'), KeyModifiers::NONE));
    app.handle_key(key(Key::Char('a'), KeyModifiers::NONE));

    let filtered = app.editor.current().text.to_string();
    assert!(filtered.contains("alpha.txt"));
    assert!(!filtered.contains("beta.txt"));
    assert_eq!(app.dired_filter_indicator(), Some("^a"));

    app.handle_key(key(Key::Esc, KeyModifiers::NONE));
    let restored = app.editor.current().text.to_string();
    assert!(restored.contains("alpha.txt"));
    assert!(restored.contains("beta.txt"));
    assert_eq!(app.focus, Focus::Editor);
    assert_eq!(app.dired_filter_indicator(), None);
    let _ = fs::remove_dir_all(tmp);
}

#[test]
fn dired_archive_commands_prompt_for_confirmation() {
    let tmp = unique_tmp_dir();
    let dir = tmp.join("dir");
    fs::create_dir_all(&dir).expect("mkdir");
    let file = dir.join("a.txt");
    fs::write(&file, "x\n").expect("write");

    let mut app = App::new_with_initial_path(Some(dir.clone())).expect("app");
    app.handle_key(key(Key::Char('z'), KeyModifiers::NONE));
    assert_eq!(
        app.focus,
        Focus::Minibuffer(MinibufferMode::ConfirmDiredArchive)
    );
    assert!(app.minibuffer.prompt.contains(".zip"));
    app.handle_key(key(Key::Char('n'), KeyModifiers::NONE));
    assert_eq!(app.focus, Focus::Editor);

    app.handle_key(key(Key::Char('Z'), KeyModifiers::SHIFT));
    assert_eq!(
        app.focus,
        Focus::Minibuffer(MinibufferMode::ConfirmDiredArchive)
    );
    assert!(app.minibuffer.prompt.contains(".tar.gz"));
    app.handle_key(key(Key::Char('n'), KeyModifiers::NONE));
    assert_eq!(app.focus, Focus::Editor);
    let _ = fs::remove_dir_all(tmp);
}

#[test]
fn dired_zip_archive_creates_readable_archive() {
    let tmp = unique_tmp_dir();
    let dir = tmp.join("dir");
    fs::create_dir_all(&dir).expect("mkdir");
    fs::write(dir.join("a.txt"), "alpha\n").expect("write");

    let mut app = App::new_with_initial_path(Some(dir.clone())).expect("app");
    app.handle_key(key(Key::Char('z'), KeyModifiers::NONE));
    app.handle_key(key(Key::Char('y'), KeyModifiers::NONE));

    let archive_path = dir.join("archive.zip");
    let file = fs::File::open(&archive_path).expect("open archive");
    let mut archive = ZipArchive::new(file).expect("zip archive");
    let mut entry = archive.by_name("a.txt").expect("zip entry");
    let mut body = String::new();
    use std::io::Read;
    entry.read_to_string(&mut body).expect("read zip entry");

    assert_eq!(body, "alpha\n");
    let _ = fs::remove_dir_all(tmp);
}

#[test]
fn dired_tar_gz_archive_preserves_directory_tree() {
    let tmp = unique_tmp_dir();
    let dir = tmp.join("dir");
    let nested = dir.join("tree/inner");
    fs::create_dir_all(&nested).expect("mkdir");
    fs::write(nested.join("data.txt"), "tree\n").expect("write");

    let mut app = App::new_with_initial_path(Some(dir.clone())).expect("app");
    move_cursor_to_dired_path(&mut app, &dir.join("tree"));
    app.handle_key(key(Key::Char('Z'), KeyModifiers::SHIFT));
    app.handle_key(key(Key::Char('y'), KeyModifiers::NONE));

    let archive_path = dir.join("archive.tar.gz");
    let file = fs::File::open(&archive_path).expect("open archive");
    let decoder = GzDecoder::new(file);
    let mut archive = TarArchive::new(decoder);
    let entries = archive.entries().expect("tar entries");
    let names = entries
        .map(|entry| {
            entry
                .expect("entry")
                .path()
                .expect("path")
                .to_string_lossy()
                .replace('\\', "/")
        })
        .collect::<Vec<_>>();

    assert!(names.iter().any(|name| name == "tree/inner/data.txt"));
    let _ = fs::remove_dir_all(tmp);
}

#[test]
fn dired_delete_command_can_cancel_from_confirmation_prompt() {
    let tmp = unique_tmp_dir();
    let dir = tmp.join("dir");
    fs::create_dir_all(&dir).expect("mkdir");
    let file = dir.join("keep.txt");
    fs::write(&file, "x\n").expect("write");

    let mut app = App::new_with_initial_path(Some(dir.clone())).expect("app");
    app.handle_key(key(Key::Char('D'), KeyModifiers::SHIFT));
    assert_eq!(
        app.focus,
        Focus::Minibuffer(MinibufferMode::ConfirmDiredDelete)
    );
    app.handle_key(key(Key::Char('n'), KeyModifiers::NONE));

    assert!(file.exists());
    assert_eq!(app.focus, Focus::Editor);
    assert_eq!(app.status, "Delete cancelled");
    let _ = fs::remove_dir_all(tmp);
}

#[test]
fn dired_marks_persist_across_toggle_refreshes() {
    let tmp = unique_tmp_dir();
    let dir = tmp.join("dir");
    fs::create_dir_all(&dir).expect("mkdir");
    let marked = dir.join("keep.txt");
    fs::write(&marked, "x\n").expect("write");
    fs::write(dir.join(".hidden"), "h\n").expect("write hidden");

    let mut app = App::new_with_initial_path(Some(dir.clone())).expect("app");
    mark_dired_path(&mut app, &marked);
    app.handle_key(key(Key::Char('.'), KeyModifiers::NONE));
    app.handle_key(key(Key::Char('t'), KeyModifiers::NONE));

    let state = app.current_dired_state().expect("dired");
    let entry = state
        .entries
        .iter()
        .find(|entry| entry.path == marked)
        .expect("marked entry exists");
    assert!(entry.marked);
    let _ = fs::remove_dir_all(tmp);
}

#[test]
fn dired_multi_mark_copy_text_uses_stable_sorted_order() {
    let tmp = unique_tmp_dir();
    let dir = tmp.join("dir");
    fs::create_dir_all(&dir).expect("mkdir");
    let a = dir.join("a.txt");
    let b = dir.join("b.txt");
    fs::write(&a, "a\n").expect("write a");
    fs::write(&b, "b\n").expect("write b");

    let mut app = App::new_with_initial_path(Some(dir.clone())).expect("app");
    mark_dired_path(&mut app, &b);
    mark_dired_path(&mut app, &a);

    app.handle_key(key(Key::Char('c'), KeyModifiers::NONE));
    assert_eq!(app.clipboard.text.text, "a.txt\nb.txt");

    app.handle_key(key(Key::Char('C'), KeyModifiers::SHIFT));
    assert_eq!(
        app.clipboard.text.text,
        format!("{}\n{}", a.display(), b.display())
    );
    let _ = fs::remove_dir_all(tmp);
}

#[test]
fn dired_goto_unknown_key_exits_pending_without_navigation() {
    let home = test_home_dir();
    let mut app = App::new_with_initial_path(Some(home.clone())).expect("app");
    let before = app.editor.current().path.clone();

    app.handle_key(key(Key::Char('g'), KeyModifiers::NONE));
    assert!(matches!(app.pending_input, PendingInput::DiredGoto));
    app.handle_key(key(Key::Char('x'), KeyModifiers::NONE));

    assert!(matches!(app.pending_input, PendingInput::None));
    assert_eq!(app.editor.current().path, before);
    assert!(app.status.contains("Unknown dired goto key"));
}

#[cfg(not(windows))]
#[test]
fn dired_goto_missing_target_keeps_buffer_and_sets_error_status() {
    let home = test_home_dir();
    let mut app = App::new_with_initial_path(Some(home.clone())).expect("app");
    let before = app.editor.current().path.clone();

    let tmp = unique_tmp_dir();
    let config = tmp.join("keybindings");
    let missing = tmp.join("missing");
    fs::write(&config, format!("m = {}\n", missing.display())).expect("write config");
    app.keybindings_config_path = Some(config);

    app.handle_key(key(Key::Char('g'), KeyModifiers::NONE));
    app.handle_key(key(Key::Char('m'), KeyModifiers::NONE));
    assert_eq!(app.editor.current().path, before);
    assert!(app.status.starts_with("Path does not exist:"));
    let _ = fs::remove_dir_all(tmp);
}

#[test]
fn dired_goto_follows_the_config_file_and_picks_up_edits() {
    let tmp = unique_tmp_dir();
    let (first, second) = (tmp.join("first"), tmp.join("second"));
    fs::create_dir_all(&first).expect("mkdir first");
    fs::create_dir_all(&second).expect("mkdir second");
    let config = tmp.join("keybindings");
    let mut app = App::new_with_initial_path(Some(tmp.clone())).expect("app");
    app.keybindings_config_path = Some(config.clone());

    for target in [&first, &second] {
        fs::write(&config, format!("W = {}\n", target.display())).expect("write config");
        app.handle_key(key(Key::Char('g'), KeyModifiers::NONE));
        assert!(
            app.dired_goto_popup_entries()
                .contains(&format!("W   {}", target.display()))
        );
        app.handle_key(key(Key::Char('W'), KeyModifiers::SHIFT));
        assert_eq!(app.editor.current().path.as_ref(), Some(target));
    }
    let _ = fs::remove_dir_all(tmp);
}

#[test]
fn dired_parent_navigation_at_root_is_stable() {
    let root = std::env::current_dir()
        .expect("cwd")
        .ancestors()
        .last()
        .expect("root")
        .to_path_buf();
    let mut app = App::new_with_initial_path(Some(root.clone())).expect("app");
    app.handle_key(key(Key::Left, KeyModifiers::NONE));

    assert_eq!(app.editor.current().path.as_deref(), Some(root.as_path()));
    assert_eq!(app.status, "Already at filesystem root");
}

#[test]
fn dired_orders_directories_first_and_applies_dotfile_filter() {
    let tmp = unique_tmp_dir();
    let dir = tmp.join("dir");
    fs::create_dir_all(dir.join("folder")).expect("mkdir folder");
    fs::write(dir.join("file.txt"), "f\n").expect("write file");
    fs::write(dir.join(".hidden"), "h\n").expect("write hidden");

    let mut app = App::new_with_initial_path(Some(dir.clone())).expect("app");
    let state = app.current_dired_state().expect("dired");
    assert!(
        !state
            .entries
            .iter()
            .any(|entry| entry.name.starts_with('.'))
    );
    let folder_idx = state
        .entries
        .iter()
        .position(|entry| entry.name == "folder")
        .expect("folder");
    let file_idx = state
        .entries
        .iter()
        .position(|entry| entry.name == "file.txt")
        .expect("file");
    assert!(folder_idx < file_idx);

    app.handle_key(key(Key::Char('.'), KeyModifiers::NONE));
    let state = app.current_dired_state().expect("dired");
    assert!(state.entries.iter().any(|entry| entry.name == ".hidden"));
    let _ = fs::remove_dir_all(tmp);
}

#[test]
fn dired_details_columns_are_aligned() {
    let mut app = App::new().expect("app");
    app.dired_show_details = true;
    let entries = vec![
        DiredEntry {
            path: PathBuf::from("/tmp/a.rs"),
            name: "a.rs".to_string(),
            is_dir: false,
            marked: false,
            extension: Some("rs".to_string()),
            size_bytes: 12,
            modified_unix_secs: Some(1_704_067_200),
        },
        DiredEntry {
            path: PathBuf::from("/tmp/very_long_name.txt"),
            name: "very_long_name.txt".to_string(),
            is_dir: false,
            marked: false,
            extension: Some("txt".to_string()),
            size_bytes: 123_456,
            modified_unix_secs: Some(1_704_067_200),
        },
    ];

    let rendered = app.render_dired_text(&entries);
    let lines = rendered.lines().collect::<Vec<_>>();
    assert_eq!(lines.len(), 2);
    let date = "2024-01-01";
    let left = lines[0].find(date).expect("date col");
    let right = lines[1].find(date).expect("date col");
    assert_eq!(left, right);
}

#[test]
fn dired_details_width_tracks_filter_refresh_and_directory_changes() {
    let tmp = unique_tmp_dir();
    let first = tmp.join("first");
    let second = tmp.join("second");
    fs::create_dir_all(first.join("long_directory_name")).expect("mkdir first");
    fs::create_dir_all(&second).expect("mkdir second");
    fs::write(first.join("a.txt"), "a\n").expect("write first");
    fs::write(second.join("b"), "b\n").expect("write second");

    let mut app = App::new_with_initial_path(Some(first.clone())).expect("app");
    let width = |app: &App| {
        app.current_dired_state()
            .expect("dired")
            .details_name_width()
    };
    assert_eq!(width(&app), "long_directory_name/".chars().count());
    app.handle_key(key(Key::Char('t'), KeyModifiers::NONE));
    assert!(app.dired_show_details());
    assert_eq!(width(&app), "long_directory_name/".chars().count());

    app.handle_key(key(Key::Char('f'), KeyModifiers::NONE));
    app.handle_key(key(Key::Char('^'), KeyModifiers::NONE));
    app.handle_key(key(Key::Char('a'), KeyModifiers::NONE));
    assert_eq!(width(&app), 5);
    app.handle_key(key(Key::Esc, KeyModifiers::NONE));
    assert_eq!(width(&app), "long_directory_name/".chars().count());

    fs::remove_dir(first.join("long_directory_name")).expect("remove directory");
    app.refresh_current_dired_buffer().expect("refresh");
    assert_eq!(width(&app), 5);
    app.open_dired(second.clone(), true).expect("open second");
    assert_eq!(width(&app), 1);
    fs::remove_file(second.join("b")).expect("remove file");
    app.refresh_current_dired_buffer().expect("refresh empty");
    assert_eq!(width(&app), 0);
    assert_eq!(app.editor.current().text.to_string(), "(empty)");
    fs::remove_dir_all(tmp).expect("cleanup");
}

#[test]
fn dired_preview_cache_is_read_only_and_refresh_invalidates_it() {
    let dir = unique_tmp_dir();
    let path = dir.join("a.txt");
    fs::write(&path, "cached preview").expect("write");
    let mut app = App::new_with_initial_path(Some(dir.clone())).expect("app");
    assert_eq!(
        app.dired_preview_text_for_buffer(app.editor.current_buffer),
        Some("(loading preview…)")
    );
    app.service_step();
    assert_eq!(
        app.dired_preview_text_for_buffer(app.editor.current_buffer),
        Some("cached preview")
    );
    fs::remove_file(&path).expect("remove preview file");
    assert_eq!(
        app.dired_preview_text_for_buffer(app.editor.current_buffer),
        Some("cached preview"),
        "drawing does not touch the filesystem"
    );
    app.refresh_current_dired_buffer().expect("refresh");
    app.service_step();
    assert_eq!(
        app.dired_preview_text_for_buffer(app.editor.current_buffer),
        None
    );

    fs::write(&path, "new preview").expect("rewrite");
    app.refresh_current_dired_buffer().expect("refresh new");
    app.service_step();
    assert_eq!(
        app.dired_preview_text_for_buffer(app.editor.current_buffer),
        Some("new preview")
    );
    fs::remove_dir_all(dir).expect("cleanup");
}

#[test]
fn dired_paste_skips_existing_destination_entries() {
    let tmp = unique_tmp_dir();
    let source = tmp.join("source");
    let target = tmp.join("target");
    fs::create_dir_all(&source).expect("mkdir source");
    fs::create_dir_all(&target).expect("mkdir target");
    fs::write(source.join("same.txt"), "new\n").expect("write source");
    fs::write(target.join("same.txt"), "old\n").expect("write target");

    let mut app = App::new_with_initial_path(Some(source.clone())).expect("app");
    app.handle_key(key(Key::Char('c'), KeyModifiers::CONTROL));
    app.open_dired(target.clone(), true).expect("open target");
    app.handle_key(key(Key::Char('v'), KeyModifiers::CONTROL));

    assert_eq!(
        fs::read_to_string(target.join("same.txt")).expect("read"),
        "old\n"
    );
    assert!(app.status.contains("skipped"));
    let _ = fs::remove_dir_all(tmp);
}

#[test]
fn dired_copy_paste_in_same_directory_creates_numbered_file_duplicates() {
    let tmp = unique_tmp_dir();
    let source = tmp.join("report.txt");
    fs::write(&source, "report\n").expect("write source");
    fs::write(tmp.join("report_copy.txt"), "existing\n").expect("write collision");

    let mut app = App::new_with_initial_path(Some(tmp.clone())).expect("app");
    move_cursor_to_dired_path(&mut app, &source);
    app.handle_key(key(Key::Char('c'), KeyModifiers::CONTROL));
    app.handle_key(key(Key::Char('v'), KeyModifiers::CONTROL));

    assert_eq!(
        fs::read_to_string(tmp.join("report_copy_2.txt")).expect("read duplicate"),
        "report\n"
    );
    assert!(app.status.contains("Copied 1"));
    let _ = fs::remove_dir_all(tmp);
}

#[test]
fn dired_copy_paste_in_same_directory_uses_sensible_directory_name() {
    let tmp = unique_tmp_dir();
    let source = tmp.join("assets");
    fs::create_dir_all(&source).expect("mkdir source");
    fs::write(source.join("logo.txt"), "logo\n").expect("write nested");

    let mut app = App::new_with_initial_path(Some(tmp.clone())).expect("app");
    move_cursor_to_dired_path(&mut app, &source);
    app.handle_key(key(Key::Char('c'), KeyModifiers::CONTROL));
    app.handle_key(key(Key::Char('v'), KeyModifiers::CONTROL));

    assert_eq!(
        fs::read_to_string(tmp.join("assets_copy/logo.txt")).expect("read duplicate"),
        "logo\n"
    );
    let _ = fs::remove_dir_all(tmp);
}

#[test]
fn leader_popup_and_dired_help_reflect_their_distinct_contexts() {
    let tmp = unique_tmp_dir();
    fs::write(tmp.join("a.txt"), "x\n").expect("write");
    let mut app = App::new_with_initial_path(Some(tmp.clone())).expect("app");

    app.handle_key(key(
        Key::Char('c'),
        KeyModifiers::CONTROL | KeyModifiers::ALT,
    ));
    assert_eq!(app.leader_popup_title(), "Leader");
    assert!(
        app.leader_popup_entries()
            .iter()
            .any(|entry| entry.contains("find-file"))
    );
    assert!(
        !app.leader_popup_entries()
            .iter()
            .any(|entry| entry.contains("dotfiles"))
    );

    app.handle_key(key(Key::Char('?'), KeyModifiers::NONE));
    assert_eq!(app.leader_popup_title(), "Dired Keybinds");
    assert!(
        app.leader_popup_entries()
            .iter()
            .any(|entry| entry.contains("dotfiles"))
    );
    assert!(
        !app.leader_popup_entries()
            .iter()
            .any(|entry| entry.contains("find-file"))
    );
    let _ = fs::remove_dir_all(tmp);
}

#[test]
fn dired_recursive_copy_and_delete_directory_tree() {
    let tmp = unique_tmp_dir();
    let source = tmp.join("source");
    let target = tmp.join("target");
    let nested = source.join("tree/inner");
    fs::create_dir_all(&nested).expect("mkdir nested");
    fs::create_dir_all(&target).expect("mkdir target");
    fs::write(nested.join("data.txt"), "tree\n").expect("write data");

    let mut app = App::new_with_initial_path(Some(source.clone())).expect("app");
    mark_dired_path(&mut app, &source.join("tree"));
    app.handle_key(key(Key::Char('c'), KeyModifiers::CONTROL));

    app.open_dired(target.clone(), true).expect("open target");
    app.handle_key(key(Key::Char('v'), KeyModifiers::CONTROL));
    assert!(target.join("tree/inner/data.txt").exists());

    app.open_dired(source.clone(), true).expect("open source");
    mark_dired_path(&mut app, &source.join("tree"));
    app.handle_key(key(Key::Char('D'), KeyModifiers::SHIFT));
    assert_eq!(
        app.focus,
        Focus::Minibuffer(MinibufferMode::ConfirmDiredDelete)
    );
    app.handle_key(key(Key::Char('y'), KeyModifiers::NONE));
    assert!(!source.join("tree").exists());
    let _ = fs::remove_dir_all(tmp);
}

#[test]
fn single_dired_buffer_invariant_holds_with_splits() {
    let tmp = unique_tmp_dir();
    let dir_a = tmp.join("a");
    let dir_b = tmp.join("b");
    fs::create_dir_all(&dir_a).expect("mkdir a");
    fs::create_dir_all(&dir_b).expect("mkdir b");
    let text_file = tmp.join("file.txt");
    fs::write(&text_file, "x\n").expect("write");

    let mut app = App::new_with_initial_path(Some(dir_a.clone())).expect("app");
    let _ = app.open_path(text_file);
    app.open_split(SplitOrientation::Vertical);
    app.open_dired(dir_b.clone(), true).expect("open dired b");

    let dired_count = app
        .editor
        .buffers
        .iter()
        .filter(|buffer| matches!(buffer.major_mode, MajorMode::Dired(_)))
        .count();
    assert_eq!(dired_count, 1);
    for pane in 0..app.pane_count() {
        assert!(app.pane_buffer_index(pane).is_some());
    }
    let _ = fs::remove_dir_all(tmp);
}

#[test]
fn dired_refresh_after_mutation_keeps_split_panes_on_shared_buffer() {
    let tmp = unique_tmp_dir();
    let dir = tmp.join("dir");
    fs::create_dir_all(&dir).expect("mkdir");
    let file = dir.join("file.txt");
    fs::write(&file, "x\n").expect("write");

    let mut app = App::new_with_initial_path(Some(dir.clone())).expect("app");
    let dired_id = app.editor.current().id;
    let text = tmp.join("other.txt");
    fs::write(&text, "other\n").expect("write other");
    app.open_path(&text).expect("open text");
    app.previous_buffer_id = Some(dired_id);
    app.open_split(SplitOrientation::Vertical);

    let pane0 = app.pane_buffer_index(0).expect("pane 0");
    let pane1 = app.pane_buffer_index(1).expect("pane 1");
    assert!(
        app.editor.buffers[pane0].id == dired_id || app.editor.buffers[pane1].id == dired_id,
        "expected one pane to keep the shared dired buffer"
    );

    app.open_dired(dir.clone(), true).expect("back to dired");
    app.handle_key(key(Key::Char('D'), KeyModifiers::SHIFT));
    app.handle_key(key(Key::Char('y'), KeyModifiers::NONE));

    assert!(!file.exists());
    for pane in 0..app.pane_count() {
        let idx = app.pane_buffer_index(pane).expect("pane index");
        assert!(app.editor.buffers[idx].id != 0);
    }
    let dired_count = app
        .editor
        .buffers
        .iter()
        .filter(|buffer| matches!(buffer.major_mode, MajorMode::Dired(_)))
        .count();
    assert_eq!(dired_count, 1);

    let _ = fs::remove_dir_all(tmp);
}

#[test]
fn dired_and_text_modes_use_expected_consult_search_roots() {
    let tmp = unique_tmp_dir();
    let cwd = tmp.join("cwd");
    fs::create_dir_all(&cwd).expect("mkdir cwd");
    let cwd_file = cwd.join("inside.txt");
    let root_file = tmp.join("outside.txt");
    fs::write(&cwd_file, "needle\n").expect("write cwd");
    fs::write(&root_file, "needle\n").expect("write root");

    let mut app = App::new().expect("app");
    app.root_dir = tmp.clone();
    app.open_dired(cwd.clone(), true).expect("open dired");

    let paths = app.project_file_paths();
    assert!(paths.iter().any(|path| path.ends_with("inside.txt")));
    assert!(!paths.iter().any(|path| path.ends_with("outside.txt")));

    app.minibuffer.input = "needle".to_string();
    let labels = app
        .ripgrep_candidates()
        .iter()
        .map(|c| c.label.clone())
        .collect::<Vec<_>>();
    assert!(labels.iter().any(|label| label.contains("inside.txt")));
    assert!(!labels.iter().any(|label| label.contains("outside.txt")));

    let _ = app.open_path(root_file.clone());
    let paths = app.project_file_paths();
    assert!(paths.iter().any(|path| path.ends_with("inside.txt")));
    assert!(paths.iter().any(|path| path.ends_with("outside.txt")));
    let _ = fs::remove_dir_all(tmp);
}

#[test]
fn dired_refresh_keeps_cursor_on_same_entry_path() {
    let tmp = unique_tmp_dir();
    let dir = tmp.join("dir");
    fs::create_dir_all(&dir).expect("mkdir");
    let target = dir.join("target.txt");
    fs::write(dir.join("a.txt"), "a\n").expect("write a");
    fs::write(&target, "t\n").expect("write target");

    let mut app = App::new_with_initial_path(Some(dir.clone())).expect("app");
    move_cursor_to_dired_path(&mut app, &target);
    let before = dired_entry_path_at_cursor(&app).expect("before path");
    app.handle_key(key(Key::Char('t'), KeyModifiers::NONE));
    let after = dired_entry_path_at_cursor(&app).expect("after path");
    assert_eq!(before, after);
    let _ = fs::remove_dir_all(tmp);
}

#[test]
fn dired_mark_moves_cursor_to_next_entry_when_available() {
    let tmp = unique_tmp_dir();
    let dir = tmp.join("dir");
    fs::create_dir_all(&dir).expect("mkdir");
    let a = dir.join("a.txt");
    let b = dir.join("b.txt");
    fs::write(&a, "a\n").expect("write a");
    fs::write(&b, "b\n").expect("write b");

    let mut app = App::new_with_initial_path(Some(dir.clone())).expect("app");
    move_cursor_to_dired_path(&mut app, &a);
    app.handle_key(key(Key::Char(' '), KeyModifiers::NONE));

    assert_eq!(
        dired_entry_path_at_cursor(&app).as_deref(),
        Some(b.as_path())
    );
    let state = app.current_dired_state().expect("dired");
    let marked_a = state
        .entries
        .iter()
        .find(|entry| entry.path == a)
        .expect("entry a");
    assert!(marked_a.marked);
    let _ = fs::remove_dir_all(tmp);
}

#[test]
fn dired_up_on_first_row_wraps_to_last_row() {
    let tmp = unique_tmp_dir();
    let dir = tmp.join("dir");
    fs::create_dir_all(&dir).expect("mkdir");
    fs::write(dir.join("a.txt"), "a\n").expect("write a");
    fs::write(dir.join("b.txt"), "b\n").expect("write b");

    let mut app = App::new_with_initial_path(Some(dir.clone())).expect("app");
    let last_path = app
        .current_dired_state()
        .and_then(|state| state.entries.last().map(|entry| entry.path.clone()))
        .expect("last dired entry");
    app.editor.current_mut().set_cursor_line_col(0, 0);
    app.handle_key(key(Key::Up, KeyModifiers::NONE));

    assert_eq!(
        dired_entry_path_at_cursor(&app).as_deref(),
        Some(last_path.as_path())
    );
    let _ = fs::remove_dir_all(tmp);
}

#[test]
fn dired_down_on_last_row_wraps_to_first_row() {
    let tmp = unique_tmp_dir();
    let dir = tmp.join("dir");
    fs::create_dir_all(&dir).expect("mkdir");
    fs::write(dir.join("a.txt"), "a\n").expect("write a");
    fs::write(dir.join("b.txt"), "b\n").expect("write b");

    let mut app = App::new_with_initial_path(Some(dir.clone())).expect("app");
    let (first_path, last_idx) = app
        .current_dired_state()
        .map(|state| {
            (
                state
                    .entries
                    .first()
                    .map(|entry| entry.path.clone())
                    .expect("first dired entry"),
                state.entries.len().saturating_sub(1),
            )
        })
        .expect("dired state");
    app.editor.current_mut().set_cursor_line_col(last_idx, 0);
    app.handle_key(key(Key::Down, KeyModifiers::NONE));

    assert_eq!(
        dired_entry_path_at_cursor(&app).as_deref(),
        Some(first_path.as_path())
    );
    let _ = fs::remove_dir_all(tmp);
}

fn dired_cwd(app: &App) -> PathBuf {
    app.current_dired_state().expect("dired state").cwd.clone()
}

#[test]
fn backspace_returns_to_the_previous_directory() {
    let tmp = unique_tmp_dir();
    let root = tmp.join("root");
    let child = root.join("child");
    fs::create_dir_all(&child).expect("mkdir child");

    let mut app = App::new_with_initial_path(Some(root.clone())).expect("app");
    move_cursor_to_dired_path(&mut app, &child);
    app.handle_key(key(Key::Enter, KeyModifiers::NONE));
    assert_eq!(dired_cwd(&app), child);

    app.handle_key(key(Key::Backspace, KeyModifiers::NONE));

    assert_eq!(dired_cwd(&app), root);
    let _ = fs::remove_dir_all(tmp);
}

#[test]
fn backspace_restores_the_entry_that_was_selected() {
    let tmp = unique_tmp_dir();
    let root = tmp.join("root");
    let child = root.join("child");
    fs::create_dir_all(&child).expect("mkdir child");
    fs::create_dir_all(root.join("other")).expect("mkdir other");
    fs::write(root.join("a.txt"), "a\n").expect("write");

    let mut app = App::new_with_initial_path(Some(root.clone())).expect("app");
    move_cursor_to_dired_path(&mut app, &child);
    app.handle_key(key(Key::Enter, KeyModifiers::NONE));

    app.handle_key(key(Key::Backspace, KeyModifiers::NONE));

    assert_eq!(dired_cwd(&app), root);
    assert_eq!(dired_entry_path_at_cursor(&app), Some(child));
    let _ = fs::remove_dir_all(tmp);
}

#[test]
fn backspace_walks_back_through_unrelated_goto_directories() {
    let tmp = unique_tmp_dir();
    let first = tmp.join("first");
    let second = tmp.join("second");
    let third = tmp.join("third");
    for dir in [&first, &second, &third] {
        fs::create_dir_all(dir).expect("mkdir");
    }

    // Jumping with goto leaves no parent/child relationship to fall back on:
    // only the trail can get the user home again.
    let mut app = App::new_with_initial_path(Some(first.clone())).expect("app");
    app.open_dired(second.clone(), true).expect("open second");
    app.open_dired(third.clone(), true).expect("open third");

    app.handle_key(key(Key::Backspace, KeyModifiers::NONE));
    assert_eq!(dired_cwd(&app), second);

    app.handle_key(key(Key::Backspace, KeyModifiers::NONE));
    assert_eq!(dired_cwd(&app), first);

    let _ = fs::remove_dir_all(tmp);
}

#[test]
fn stepping_back_does_not_record_a_new_crumb() {
    let tmp = unique_tmp_dir();
    let first = tmp.join("first");
    let second = tmp.join("second");
    fs::create_dir_all(&first).expect("mkdir first");
    fs::create_dir_all(&second).expect("mkdir second");

    let mut app = App::new_with_initial_path(Some(first.clone())).expect("app");
    app.open_dired(second.clone(), true).expect("open second");

    app.handle_key(key(Key::Backspace, KeyModifiers::NONE));
    assert_eq!(dired_cwd(&app), first);
    // A second press must keep walking back, not bounce to `second` again.
    app.handle_key(key(Key::Backspace, KeyModifiers::NONE));

    assert_eq!(dired_cwd(&app), first);
    assert_eq!(app.status, "No earlier dired directory");
    let _ = fs::remove_dir_all(tmp);
}

#[test]
fn backspace_without_history_reports_and_stays_put() {
    let tmp = unique_tmp_dir();
    let dir = tmp.join("only");
    fs::create_dir_all(&dir).expect("mkdir");

    let mut app = App::new_with_initial_path(Some(dir.clone())).expect("app");

    app.handle_key(key(Key::Backspace, KeyModifiers::NONE));

    assert_eq!(dired_cwd(&app), dir);
    assert_eq!(app.status, "No earlier dired directory");
    let _ = fs::remove_dir_all(tmp);
}

#[test]
fn parent_navigation_is_part_of_the_trail() {
    let tmp = unique_tmp_dir();
    let root = tmp.join("root");
    let child = root.join("child");
    fs::create_dir_all(&child).expect("mkdir child");

    let mut app = App::new_with_initial_path(Some(child.clone())).expect("app");
    app.handle_key(key(Key::Left, KeyModifiers::NONE));
    assert_eq!(dired_cwd(&app), root);

    app.handle_key(key(Key::Backspace, KeyModifiers::NONE));

    assert_eq!(dired_cwd(&app), child);
    let _ = fs::remove_dir_all(tmp);
}

#[test]
fn backspace_skips_directories_that_no_longer_exist() {
    let tmp = unique_tmp_dir();
    let first = tmp.join("first");
    let removed = tmp.join("removed");
    let last = tmp.join("last");
    for dir in [&first, &removed, &last] {
        fs::create_dir_all(dir).expect("mkdir");
    }

    let mut app = App::new_with_initial_path(Some(first.clone())).expect("app");
    app.open_dired(removed.clone(), true).expect("open removed");
    app.open_dired(last.clone(), true).expect("open last");
    fs::remove_dir_all(&removed).expect("remove");

    app.handle_key(key(Key::Backspace, KeyModifiers::NONE));

    assert_eq!(dired_cwd(&app), first);
    let _ = fs::remove_dir_all(tmp);
}

#[test]
fn reopening_the_same_directory_adds_no_crumb() {
    let tmp = unique_tmp_dir();
    let dir = tmp.join("dir");
    fs::create_dir_all(&dir).expect("mkdir");

    let mut app = App::new_with_initial_path(Some(dir.clone())).expect("app");
    app.open_dired(dir.clone(), true).expect("reopen");

    app.handle_key(key(Key::Backspace, KeyModifiers::NONE));

    assert_eq!(dired_cwd(&app), dir);
    assert_eq!(app.status, "No earlier dired directory");
    let _ = fs::remove_dir_all(tmp);
}

#[test]
fn dired_history_is_bounded() {
    let tmp = unique_tmp_dir();
    let dirs: Vec<PathBuf> = (0..(DIRED_HISTORY_LIMIT + 5))
        .map(|idx| {
            let dir = tmp.join(format!("dir{idx}"));
            fs::create_dir_all(&dir).expect("mkdir");
            dir
        })
        .collect();

    let mut app = App::new_with_initial_path(Some(dirs[0].clone())).expect("app");
    for dir in dirs.iter().skip(1) {
        app.open_dired(dir.clone(), true).expect("open");
    }

    assert_eq!(app.dired_history.len(), DIRED_HISTORY_LIMIT);
    let _ = fs::remove_dir_all(tmp);
}
