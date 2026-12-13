//! The user's dired goto destinations and agenda categories.
//!
//! `~/.config/cigar/keybindings` holds one `key = directory` entry per line, plus
//! an optional `agenda-categories = First, Second` line. It is reread each time
//! the goto popup or a category prompt opens, so edits apply without a restart.
//! Problems are shown in the goto popup instead of being silently dropped.

use std::io;
use std::path::{Path, PathBuf, is_separator};

use super::*;
use crate::keys::{Key, KeyModifiers, KeyPress};

const CONFIG_DISPLAY_PATH: &str = "~/.config/cigar/keybindings";
const CATEGORIES_SETTING: &str = "agenda-categories";

#[derive(Clone, Debug, PartialEq, Eq)]
struct Binding {
    key: char,
    /// The directory as written in the config, for display.
    label: String,
    target: PathBuf,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct UserConfig {
    bindings: Vec<Binding>,
    notes: Vec<String>,
    agenda_categories: Vec<String>,
}

impl UserConfig {
    /// A missing file yields a single `h` -> home binding plus a pointer to the
    /// config path; an existing file is the complete set of bindings.
    fn load(path: Option<&Path>, home: Option<&Path>) -> Self {
        let contents = match path {
            Some(path) => std::fs::read_to_string(path),
            None => Err(io::ErrorKind::NotFound.into()),
        };
        match contents {
            Ok(text) => Self::parse(&text, home),
            Err(err) if err.kind() == io::ErrorKind::NotFound => {
                let mut config = Self::parse("h = ~", home);
                config.notes.push("Add directories in".to_string());
                config.notes.push(format!("  {CONFIG_DISPLAY_PATH}"));
                config
            }
            Err(err) => Self {
                notes: vec![format!("Cannot read {CONFIG_DISPLAY_PATH}: {err}")],
                ..Self::default()
            },
        }
    }

    fn parse(text: &str, home: Option<&Path>) -> Self {
        let mut config = Self::default();
        for (index, line) in text.lines().enumerate() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            if let Some((name, value)) = line.split_once('=')
                && name.trim() == CATEGORIES_SETTING
            {
                config.agenda_categories = value
                    .split(',')
                    .map(str::trim)
                    .filter(|category| !category.is_empty())
                    .map(ToString::to_string)
                    .collect();
                continue;
            }
            match parse_binding(line, home) {
                Ok(binding) if config.target(binding.key).is_some() => config.notes.push(format!(
                    "Line {}: `{}` is already bound",
                    index + 1,
                    binding.key
                )),
                Ok(binding) => config.bindings.push(binding),
                Err(problem) => config.notes.push(format!("Line {}: {problem}", index + 1)),
            }
        }
        config
    }

    fn target(&self, key: char) -> Option<&Path> {
        self.bindings
            .iter()
            .find(|binding| binding.key == key)
            .map(|binding| binding.target.as_path())
    }

    /// Categories offered for agenda tasks, in the configured order.
    pub(super) fn agenda_categories(&self) -> Vec<String> {
        if self.agenda_categories.is_empty() {
            return vec!["General".to_string()];
        }
        self.agenda_categories.clone()
    }

    fn popup_entries(&self) -> Vec<String> {
        self.bindings
            .iter()
            .map(|binding| format!("{}   {}", binding.key, binding.label))
            .chain(self.notes.iter().cloned())
            .chain(std::iter::once("Esc cancel".to_string()))
            .collect()
    }
}

fn parse_binding(line: &str, home: Option<&Path>) -> Result<Binding, &'static str> {
    // The key is taken before looking for `=`, so `=` itself can be bound.
    let mut chars = line.chars();
    let key = chars.next().ok_or("expected `key = directory`")?;
    let label = chars
        .as_str()
        .trim_start()
        .strip_prefix('=')
        .map(str::trim)
        .filter(|label| !label.is_empty())
        .ok_or("expected `key = directory`")?;
    let target = match label.strip_prefix('~') {
        Some(rest) if rest.is_empty() || rest.starts_with(is_separator) => home
            .ok_or("home directory is not available")?
            .join(rest.trim_start_matches(is_separator)),
        _ => PathBuf::from(label),
    };
    if !target.is_absolute() {
        return Err("directory must be absolute or start with ~/");
    }
    Ok(Binding {
        key,
        label: label.to_string(),
        target,
    })
}

/// Shifted letters arrive as either case depending on the terminal's keyboard
/// protocol, while the config always spells them in upper case.
fn config_key(key: KeyPress) -> Option<char> {
    match key.code {
        Key::Char(ch) if key.modifiers.contains(KeyModifiers::SHIFT) => {
            Some(ch.to_ascii_uppercase())
        }
        Key::Char(ch) => Some(ch),
        _ => None,
    }
}

/// Tests never read the developer's real config; they set the path explicitly.
pub(super) fn default_config_path() -> Option<PathBuf> {
    if cfg!(test) {
        return None;
    }
    dired::home_dir().map(|home| home.join(".config").join("cigar").join("keybindings"))
}

impl App {
    pub(super) fn reload_user_config(&mut self) {
        self.user_config = UserConfig::load(
            self.keybindings_config_path.as_deref(),
            dired::home_dir().as_deref(),
        );
    }

    pub(super) fn start_dired_goto_leader(&mut self) {
        self.reload_user_config();
        self.pending_input = PendingInput::DiredGoto;
        self.status_info("Dired goto: press target key");
    }

    pub(crate) fn dired_goto_popup_entries(&self) -> Vec<String> {
        self.user_config.popup_entries()
    }

    pub(super) fn dired_goto_from_leader_key(&mut self, key: KeyPress) {
        if key.code == Key::Esc {
            self.status_warn("Dired goto cancelled");
            return;
        }

        let Some(target) = config_key(key)
            .and_then(|ch| self.user_config.target(ch))
            .map(Path::to_path_buf)
        else {
            self.status_warn("Unknown dired goto key");
            return;
        };
        if !self.fs.path_exists(&target) {
            self.status_warn(format!("Path does not exist: {}", target.display()));
            return;
        }
        let _ = self.open_dired(target, true);
    }
}

#[cfg(all(test, not(windows)))]
mod tests {
    use super::*;

    fn parse(text: &str) -> UserConfig {
        UserConfig::parse(text, Some(Path::new("/home/user")))
    }

    #[test]
    fn parses_comments_home_paths_case_and_punctuation_keys() {
        let config = parse(
            "# directories\n\nh = ~\nd=~/Documents\n D  =  ~/My Files \nN = /mnt/data\n. = ~/.dotfiles\n= = /equals\n",
        );
        assert!(config.notes.is_empty(), "{:?}", config.notes);
        for (key, path) in [
            ('h', "/home/user"),
            ('d', "/home/user/Documents"),
            ('D', "/home/user/My Files"),
            ('N', "/mnt/data"),
            ('.', "/home/user/.dotfiles"),
            ('=', "/equals"),
        ] {
            assert_eq!(config.target(key), Some(Path::new(path)), "{key}");
        }
        assert_eq!(config.target('n'), None);
    }

    #[test]
    fn bad_lines_are_reported_without_dropping_good_ones() {
        let config =
            parse("h = ~\nh = /other\nxy = /two\nr = relative\nu = ~other/x\ne =\no = /ok");
        assert_eq!(config.target('h'), Some(Path::new("/home/user")));
        assert_eq!(config.target('o'), Some(Path::new("/ok")));
        assert_eq!(config.bindings.len(), 2);
        assert_eq!(config.notes.len(), 5);
        assert!(config.notes[0].starts_with("Line 2:"));
        let popup = config.popup_entries();
        assert!(popup.contains(&"o   /ok".to_string()));
        assert!(popup.iter().any(|line| line.starts_with("Line 3:")));
    }

    #[test]
    fn agenda_categories_come_from_the_config_with_a_neutral_default() {
        assert_eq!(parse("h = ~").agenda_categories(), ["General"]);
        let config = parse("h = ~\nagenda-categories = Errands,  Side Project ,,\na = /tmp");
        assert!(config.notes.is_empty(), "{:?}", config.notes);
        assert_eq!(config.agenda_categories(), ["Errands", "Side Project"]);
        assert_eq!(config.target('a'), Some(Path::new("/tmp")));
    }

    #[test]
    fn missing_file_binds_home_and_names_the_config() {
        let config = UserConfig::load(None, Some(Path::new("/home/user")));
        assert_eq!(config.target('h'), Some(Path::new("/home/user")));
        assert!(
            config
                .popup_entries()
                .iter()
                .any(|line| line.contains(CONFIG_DISPLAY_PATH))
        );
    }

    #[test]
    fn shifted_letters_match_either_reported_case() {
        for ch in ['n', 'N'] {
            let key = KeyPress::new(Key::Char(ch), KeyModifiers::SHIFT);
            assert_eq!(config_key(key), Some('N'));
        }
        let plain = KeyPress::new(Key::Char('n'), KeyModifiers::NONE);
        assert_eq!(config_key(plain), Some('n'));
    }
}
