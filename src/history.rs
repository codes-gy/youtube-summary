//! The web server's job list on disk, so finished jobs are still there after a restart.

use std::collections::HashMap;
use std::fs::{self, File, TryLockError};
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};

use anyhow::{Context, Result};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::cache::write_atomic;

const VERSION: u32 = 1;

#[derive(Serialize, Deserialize)]
struct Saved<M> {
    version: u32,
    jobs: M,
}

/// `<cache_dir>/web-jobs.json`. No failure here stops the server: it logs a warning and the
/// jobs live in memory only.
pub struct History {
    /// None when the file must not be written: another server owns it, or a broken one could not be set aside.
    path: Option<PathBuf>,
    /// Held while the server runs. The system releases it even when the process is killed.
    _lock: Option<File>,
    /// Taken before the jobs are read, so an older list never lands on top of a newer one.
    writing: Mutex<()>,
}

impl History {
    /// Reads the saved jobs. An unreadable file is renamed, never overwritten.
    pub fn open<T: DeserializeOwned>(cache_dir: &Path) -> (History, HashMap<u64, T>) {
        let path = cache_dir.join("web-jobs.json");
        let history = |path, lock| History { path, _lock: lock, writing: Mutex::new(()) };
        let lock = match lock(cache_dir) {
            Ok(lock) => Some(lock),
            Err(TryLockError::WouldBlock) => {
                eprintln!("다른 ytdoc serve가 {} 폴더를 쓰고 있어 작업 목록을 저장하지 않습니다. 함께 쓰려면 --cache-dir로 다른 폴더를 고르세요", cache_dir.display());
                crate::log::warn("jobs_load_failed", json!({ "error": "another server is using this cache folder" }));
                return (history(None, None), HashMap::new());
            }
            // Some file systems have no locks; a single server works without one.
            Err(TryLockError::Error(err)) => {
                crate::log::warn("jobs_lock_failed", json!({ "error": err.to_string() }));
                None
            }
        };
        match load(&path) {
            Ok(jobs) => (history(Some(path), lock), jobs),
            Err(err) => {
                let aside = cache_dir.join(format!("web-jobs.broken-{}.json", chrono::Utc::now().timestamp_millis()));
                let moved = fs::rename(&path, &aside);
                let result = match &moved {
                    Ok(()) => format!("{}(으)로 옮겨 두고 새로 시작합니다", aside.display()),
                    Err(e) => format!("옮기지 못해 그대로 두고, 이번 실행의 작업 목록은 저장하지 않습니다: {e}"),
                };
                eprintln!("저장된 작업 목록을 읽지 못했습니다. {result}");
                crate::log::warn("jobs_load_failed", json!({ "error": format!("{err:#}"), "moved": moved.is_ok() }));
                (history(moved.is_ok().then_some(path), lock), HashMap::new())
            }
        }
    }

    /// Replaces the file with the list `read` returns. A failure is logged and the next save tries again.
    pub fn save(&self, read: impl FnOnce() -> serde_json::Result<String>) {
        let Some(path) = &self.path else { return };
        let _writing = self.writing.lock().unwrap_or_else(PoisonError::into_inner);
        if let Err(err) = read().map_err(Into::into).and_then(|text| write_atomic(path, text.as_bytes())) {
            crate::log::warn("jobs_save_failed", json!({ "error": format!("{err:#}") }));
        }
    }
}

/// The file's content for `jobs`.
pub fn to_text<T: Serialize>(jobs: &HashMap<u64, T>) -> serde_json::Result<String> {
    serde_json::to_string(&Saved { version: VERSION, jobs })
}

fn lock(cache_dir: &Path) -> Result<File, TryLockError> {
    fs::create_dir_all(cache_dir).map_err(TryLockError::Error)?;
    // Windows refuses to lock a file opened only for appending.
    let file = File::options().create(true).read(true).append(true).open(cache_dir.join("web-jobs.lock")).map_err(TryLockError::Error)?;
    file.try_lock()?;
    Ok(file)
}

fn load<T: DeserializeOwned>(path: &Path) -> Result<HashMap<u64, T>> {
    let text = match fs::read_to_string(path) {
        Ok(text) => text,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(HashMap::new()),
        Err(e) => return Err(e).context("파일을 읽지 못했습니다"),
    };
    let saved: Saved<HashMap<u64, T>> = serde_json::from_str(&text)?;
    anyhow::ensure!(saved.version == VERSION, "모르는 버전입니다: {}", saved.version);
    Ok(saved.jobs)
}

#[cfg(test)]
mod tests {
    use super::*;

    type Jobs = HashMap<u64, String>;

    fn open(dir: &Path) -> (History, Jobs) {
        History::open(dir)
    }

    fn jobs(text: &str) -> Jobs {
        HashMap::from([(3, text.to_string())])
    }

    fn files_starting_with(dir: &Path, prefix: &str) -> Vec<PathBuf> {
        let names = fs::read_dir(dir).unwrap().map(|e| e.unwrap().path());
        names.filter(|p| p.file_name().unwrap().to_string_lossy().starts_with(prefix)).collect()
    }

    #[test]
    fn saved_jobs_come_back_after_reopening() {
        let dir = tempfile::tempdir().unwrap();
        let cache = dir.path().join("not yet there");
        let (history, loaded) = open(&cache);
        assert!(loaded.is_empty());
        history.save(|| to_text(&jobs("첫 작업")));
        drop(history);
        assert_eq!(open(&cache).1, jobs("첫 작업"));
    }

    #[test]
    fn a_broken_file_is_set_aside_with_its_content() {
        for broken in ["{\"version\":1,\"jobs\":{\"1\"", "", r#"{"version":99,"jobs":{}}"#] {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("web-jobs.json");
            fs::write(&path, broken).unwrap();
            let (history, loaded) = open(dir.path());
            assert!(loaded.is_empty());
            history.save(|| to_text(&jobs("새 작업")));
            let aside = files_starting_with(dir.path(), "web-jobs.broken-");
            assert_eq!(aside.len(), 1, "{broken:?}");
            assert_eq!(fs::read_to_string(&aside[0]).unwrap(), broken);
            drop(history);
            assert_eq!(open(dir.path()).1, jobs("새 작업"));
        }
    }

    #[test]
    fn a_failed_write_keeps_the_old_file_and_the_next_save_works() {
        let dir = tempfile::tempdir().unwrap();
        let (history, _) = open(dir.path());
        history.save(|| to_text(&jobs("이전")));
        let blocker = dir.path().join("web-jobs.tmp");
        fs::create_dir(&blocker).unwrap();
        history.save(|| to_text(&jobs("실패")));
        assert_eq!(load::<String>(&dir.path().join("web-jobs.json")).unwrap(), jobs("이전"));
        fs::remove_dir(&blocker).unwrap();
        history.save(|| to_text(&jobs("다음")));
        assert_eq!(load::<String>(&dir.path().join("web-jobs.json")).unwrap(), jobs("다음"));
    }

    #[test]
    fn a_half_written_temporary_file_is_ignored() {
        let dir = tempfile::tempdir().unwrap();
        let (history, _) = open(dir.path());
        history.save(|| to_text(&jobs("온전한 목록")));
        drop(history);
        fs::write(dir.path().join("web-jobs.tmp"), "{\"version\":1,\"jo").unwrap();
        assert_eq!(open(dir.path()).1, jobs("온전한 목록"));
    }

    #[test]
    fn a_second_server_on_the_same_folder_leaves_the_file_alone() {
        let dir = tempfile::tempdir().unwrap();
        let (first, _) = open(dir.path());
        first.save(|| to_text(&jobs("첫 서버")));
        let (second, loaded) = open(dir.path());
        assert!(loaded.is_empty());
        second.save(|| to_text(&jobs("둘째 서버")));
        assert_eq!(load::<String>(&dir.path().join("web-jobs.json")).unwrap(), jobs("첫 서버"));
    }
}
