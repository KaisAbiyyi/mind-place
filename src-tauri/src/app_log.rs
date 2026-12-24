//! A small local log for problems nobody would otherwise see: the released app
//! has no console (MP-R1-WP09.8, U5).
//!
//! One line is `<unix seconds> <event> <code>`. Both words are reduced to
//! `[A-Z0-9_]`, so chat text, titles, paths, names and secrets cannot be
//! written even by mistake. The file is bounded and never followed through a
//! link. Logging never fails the caller.
use std::{
    fs::{self, OpenOptions},
    io::Write,
    path::{Path, PathBuf},
    sync::{Mutex, OnceLock},
    time::{SystemTime, UNIX_EPOCH},
};

pub(crate) const FILE_NAME: &str = "mind-place.log";
const MAX_BYTES: u64 = 64 * 1024;
const MAX_WORD: usize = 64;

static FOLDER: OnceLock<PathBuf> = OnceLock::new();
static WRITE: Mutex<()> = Mutex::new(());

/// Choose the data folder once at start. Records before this are dropped.
pub(crate) fn set_folder(folder: &Path) {
    let _ = FOLDER.set(folder.to_owned());
}

/// `code` may be a full `MP_CODE:detail` message; only the code is kept.
pub(crate) fn record(event: &str, code: &str) {
    if let Some(folder) = FOLDER.get() {
        let _ = append(folder, event, code);
    }
}

fn word(value: &str) -> &str {
    let head = value.split(':').next().unwrap_or_default();
    let stable = head.starts_with("MP_")
        && head.len() <= MAX_WORD
        && head
            .bytes()
            .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_');
    if stable {
        head
    } else {
        "MP_OTHER"
    }
}

fn append(folder: &Path, event: &str, code: &str) -> std::io::Result<()> {
    let _one = WRITE.lock().unwrap_or_else(|error| error.into_inner());
    let path = folder.join(FILE_NAME);
    match fs::symlink_metadata(&path) {
        Ok(found) if !found.is_file() => return Err(std::io::ErrorKind::InvalidInput.into()),
        // Full: keep one previous file and start again.
        Ok(found) if found.len() >= MAX_BYTES => {
            fs::rename(&path, folder.join(format!("{FILE_NAME}.old")))?;
        }
        _ => {}
    }
    let seconds = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_secs());
    let mut file = OpenOptions::new().create(true).append(true).open(&path)?;
    writeln!(file, "{seconds} {} {}", word(event), word(code))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_stable_codes_reach_the_file() {
        let folder = tempfile::tempdir().unwrap();
        append(
            folder.path(),
            "MP_SEARCH_UPDATE_FAILED",
            "MP_INDEX_SQL:near \"my private title\"",
        )
        .unwrap();
        append(folder.path(), "MP_START_FAILED", "C:\\Users\\someone\\x").unwrap();
        append(folder.path(), "my chat title", "HUNTER2").unwrap();
        let text = fs::read_to_string(folder.path().join(FILE_NAME)).unwrap();
        let words: Vec<Vec<&str>> = text
            .lines()
            .map(|line| line.split(' ').skip(1).collect())
            .collect();
        assert_eq!(
            words,
            [
                ["MP_SEARCH_UPDATE_FAILED", "MP_INDEX_SQL"],
                ["MP_START_FAILED", "MP_OTHER"],
                ["MP_OTHER", "MP_OTHER"],
            ]
        );
    }

    #[test]
    fn the_file_stays_bounded() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join(FILE_NAME);
        fs::write(&path, vec![b'x'; MAX_BYTES as usize]).unwrap();
        append(folder.path(), "MP_A", "MP_B").unwrap();
        assert!(fs::metadata(&path).unwrap().len() < 200);
        assert_eq!(fs::read_dir(folder.path()).unwrap().count(), 2);
    }
}
