//! Up to version 0.8 the program had another name. Its settings and history
//! move to the folders of the new one, once.

use std::path::{Path, PathBuf};
use std::{fs, io};

const NAME: &str = "RustyDash";
pub const OLD_NAME: &str = "apex-launch";
/// The database comes last: next to it SQLite expects what belongs to it.
const OLD_FILES: [&str; 4] = ["log", "db-shm", "db-wal", "db"];

/// Our folder in `parent`. The old one only while it could not be moved,
/// because something still uses it.
pub fn folder(parent: &Path) -> PathBuf {
    let (new, old) = (parent.join(NAME), parent.join(OLD_NAME));
    if !new.exists() && old.is_dir() { old } else { new }
}

/// Give what is in `parent` its new name. Nothing is ever replaced, and what
/// did not work is tried again at the next start.
pub fn adopt(parent: &Path) -> io::Result<()> {
    let (new, old) = (parent.join(NAME), parent.join(OLD_NAME));
    if !new.exists() && old.is_dir() {
        fs::rename(&old, &new)?;
        adopt_comments(&new.join("config.toml"))?;
    }
    for end in OLD_FILES {
        let (from, to) = (new.join(format!("apex.{end}")), new.join(format!("rustydash.{end}")));
        if from.is_file() && !to.exists() {
            fs::rename(from, to)?;
        }
    }
    Ok(())
}

/// The comments in the settings name the folders.
fn adopt_comments(config: &Path) -> io::Result<()> {
    let Ok(text) = fs::read_to_string(config) else { return Ok(()) };
    let new: String = text
        .split_inclusive('\n')
        .map(|line| match line.starts_with('#') {
            true => line.replace("apex.db", "rustydash.db").replace(OLD_NAME, NAME),
            false => line.into(),
        })
        .collect();
    if new == text {
        return Ok(());
    }
    let whole = config.with_extension("toml.new");
    fs::write(&whole, new)?;
    fs::rename(whole, config)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parent(test: &str) -> PathBuf {
        let parent = std::env::temp_dir().join(format!("rustydash-renamed-{test}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&parent);
        fs::create_dir_all(parent.join(OLD_NAME)).unwrap();
        parent
    }

    #[test]
    fn everything_moves_to_the_new_name_once() {
        let parent = parent("moves");
        let (old, new) = (parent.join(OLD_NAME), parent.join(NAME));
        for file in ["apex.db", "apex.db-wal", "apex.log", "phones.toml"] {
            fs::write(old.join(file), file).unwrap();
        }
        let config = "# apex-launch configuration.\nnotes = 'D:\\apex-launch\\notes.txt'\n# In apex-launch\\apex.db.\n";
        fs::write(old.join("config.toml"), config).unwrap();
        assert_eq!(folder(&parent), old);

        adopt(&parent).unwrap();
        assert_eq!(folder(&parent), new);
        assert!(!old.exists());
        for (file, was) in [
            ("rustydash.db", "apex.db"),
            ("rustydash.db-wal", "apex.db-wal"),
            ("rustydash.log", "apex.log"),
            ("phones.toml", "phones.toml"),
        ] {
            assert_eq!(fs::read_to_string(new.join(file)).unwrap(), was);
        }
        assert_eq!(
            fs::read_to_string(new.join("config.toml")).unwrap(),
            "# RustyDash configuration.\nnotes = 'D:\\apex-launch\\notes.txt'\n# In RustyDash\\rustydash.db.\n"
        );
        adopt(&parent).unwrap();
        fs::remove_dir_all(parent).unwrap();
    }

    #[test]
    fn what_is_there_already_is_kept() {
        let parent = parent("kept");
        let (old, new) = (parent.join(OLD_NAME), parent.join(NAME));
        fs::create_dir(&new).unwrap();
        fs::write(old.join("config.toml"), "old").unwrap();
        fs::write(new.join("config.toml"), "new").unwrap();
        // Left by a first try that ended halfway.
        fs::write(new.join("apex.db"), "left").unwrap();

        adopt(&parent).unwrap();
        assert_eq!(folder(&parent), new);
        assert_eq!(fs::read_to_string(new.join("config.toml")).unwrap(), "new");
        assert_eq!(fs::read_to_string(old.join("config.toml")).unwrap(), "old");
        assert_eq!(fs::read_to_string(new.join("rustydash.db")).unwrap(), "left");
        fs::remove_dir_all(parent).unwrap();
    }

    #[test]
    fn a_new_user_starts_with_the_new_name() {
        let parent = parent("new");
        fs::remove_dir(parent.join(OLD_NAME)).unwrap();
        adopt(&parent).unwrap();
        assert_eq!(folder(&parent), parent.join(NAME));
        assert!(!parent.join(NAME).exists());
        fs::remove_dir_all(parent).unwrap();
    }
}
