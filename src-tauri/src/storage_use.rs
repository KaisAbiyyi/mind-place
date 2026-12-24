//! How much disk Mind Place uses, and clearing the browser cache
//! (MP-R1-WP09.8, D3).
//!
//! Clearing asks WebView2 to drop its own disk cache. It never deletes a file by
//! path, so it cannot reach the archive, and it keeps the saved preferences.
use crate::{index_task, AppState};
use mind_place_index::IndexError;
use serde::Serialize;
use std::path::{Path, PathBuf};
use tauri::{Manager, State};

/// Bytes on disk. `search` is what a rebuild can make again; `archive` is
/// everything else Mind Place keeps, older copies included.
#[derive(Serialize)]
pub(crate) struct StorageUse {
    archive: u64,
    search: u64,
    cache: u64,
}

/// Search files, with SQLite's `-wal` and `-shm` beside them.
const SEARCH_FILES: [&str; 2] = ["index.sqlite3", "document-index.sqlite3"];
/// Folders in WebView2's own profile that only hold copies.
const CACHE_FOLDERS: [&str; 8] = [
    "Cache",
    "Code Cache",
    "GPUCache",
    "DawnGraphiteCache",
    "DawnWebGPUCache",
    "GraphiteDawnCache",
    "GrShaderCache",
    "ShaderCache",
];

/// Adds up regular files. Links are not followed, and a file that disappears
/// while counting is skipped.
fn add_files(folder: &Path, count: &mut dyn FnMut(&Path, u64)) {
    let Ok(entries) = std::fs::read_dir(folder) else {
        return;
    };
    for entry in entries.flatten() {
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        if kind.is_dir() {
            add_files(&entry.path(), count);
        } else if kind.is_file() {
            if let Ok(meta) = entry.metadata() {
                count(&entry.path(), meta.len());
            }
        }
    }
}

fn is_search_file(path: &Path) -> bool {
    path.file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| {
            let name = name.trim_end_matches("-wal").trim_end_matches("-shm");
            SEARCH_FILES.contains(&name)
        })
}

/// `(archive, search)` of the data folders. One folder inside another is
/// counted once.
fn archive_and_search(folders: &[PathBuf]) -> (u64, u64) {
    let (mut archive, mut search) = (0, 0);
    for (at, folder) in folders.iter().enumerate() {
        let counted = folders.iter().enumerate().any(|(other, parent)| {
            other != at && folder.starts_with(parent) && (folder != parent || other < at)
        });
        if counted {
            continue;
        }
        add_files(folder, &mut |path, bytes| {
            if is_search_file(path) {
                search += bytes;
            } else {
                archive += bytes;
            }
        });
    }
    (archive, search)
}

/// An older, unencrypted archive keeps its databases beside its folder.
fn add_database_files(folder: &Path, archive: &mut u64, search: &mut u64) {
    for entry in std::fs::read_dir(folder).into_iter().flatten().flatten() {
        let name = entry.file_name();
        let database = name.to_str().is_some_and(|name| name.contains(".sqlite3"));
        let Some(meta) = entry
            .metadata()
            .ok()
            .filter(|meta| database && meta.is_file())
        else {
            continue;
        };
        if is_search_file(&entry.path()) {
            *search += meta.len();
        } else {
            *archive += meta.len();
        }
    }
}

fn cache_size(profile: &Path) -> u64 {
    let mut total = 0;
    add_files(profile, &mut |path, bytes| {
        let inside = path.strip_prefix(profile).is_ok_and(|rest| {
            rest.parent().is_some_and(|parent| {
                parent.iter().any(|part| {
                    part.to_str()
                        .is_some_and(|name| CACHE_FOLDERS.contains(&name))
                })
            })
        });
        if inside {
            total += bytes;
        }
    });
    total
}

#[tauri::command]
pub(crate) async fn get_storage_use(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
) -> Result<StorageUse, String> {
    let folders = vec![state.archive_root.clone(), state.vault_root.clone()];
    let beside = crate::hosted_tunnel::data_dir_from_state(&state).to_owned();
    let profile = app
        .path()
        .app_local_data_dir()
        .ok()
        .map(|folder| folder.join("EBWebView"));
    index_task(&state, move |_, _| {
        let (mut archive, mut search) = archive_and_search(&folders);
        add_database_files(&beside, &mut archive, &mut search);
        Ok(StorageUse {
            archive,
            search,
            cache: profile.map_or(0, |folder| cache_size(&folder)),
        })
    })
    .await
}

#[tauri::command]
pub(crate) async fn clear_app_cache(
    webview: tauri::WebviewWindow,
    state: State<'_, AppState>,
) -> Result<(), String> {
    crate::begin_unlocked(&state)?;
    let (done, finished) = std::sync::mpsc::channel();
    #[cfg(windows)]
    webview
        .with_webview(move |view| {
            if clear_disk_cache(&view, done.clone()).is_err() {
                let _ = done.send(false);
            }
        })
        .map_err(|_| "MP_CACHE_CLEAR".to_owned())?;
    #[cfg(not(windows))]
    {
        let _ = &webview;
        let _ = done.send(false);
    }
    index_task(&state, move |_, _| {
        match finished.recv_timeout(std::time::Duration::from_secs(30)) {
            Ok(true) => Ok(()),
            _ => Err(IndexError::Io(std::io::Error::other("cache"))),
        }
    })
    .await
}

/// The disk cache only: cookies, local storage (preferences) and everything
/// else in the profile stay.
#[cfg(windows)]
fn clear_disk_cache(
    view: &tauri::webview::PlatformWebview,
    done: std::sync::mpsc::Sender<bool>,
) -> windows::core::Result<()> {
    use webview2_com::ClearBrowsingDataCompletedHandler;
    use webview2_com::Microsoft::Web::WebView2::Win32::{
        ICoreWebView2Profile2, ICoreWebView2_13, COREWEBVIEW2_BROWSING_DATA_KINDS_DISK_CACHE,
    };
    use windows::core::Interface;
    // SAFETY: `with_webview` runs this on the thread that owns the live webview,
    // and every pointer is a counted COM interface obtained from it.
    unsafe {
        view.controller()
            .CoreWebView2()?
            .cast::<ICoreWebView2_13>()?
            .Profile()?
            .cast::<ICoreWebView2Profile2>()?
            .ClearBrowsingData(
                COREWEBVIEW2_BROWSING_DATA_KINDS_DISK_CACHE,
                &ClearBrowsingDataCompletedHandler::create(Box::new(move |result| {
                    let _ = done.send(result.is_ok());
                    Ok(())
                })),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_separate_search_from_the_archive_and_count_only_cache_folders() {
        let home = tempfile::tempdir().unwrap();
        let write = |path: &str, bytes: usize| {
            let path = home.path().join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, vec![0u8; bytes]).unwrap();
        };
        write("vault/archive-index.sqlite3", 1000);
        write("vault/state.sqlite3-wal", 200);
        write("vault/objects/ab/one", 30);
        write("vault/index.sqlite3", 4000);
        write("vault/index.sqlite3-wal", 500);
        write("vault/document-index.sqlite3-shm", 60);
        let vault = home.path().join("vault");
        let folders = [
            vault.clone(),
            vault.join("objects"),
            vault,
            home.path().join("missing"),
        ];
        assert_eq!(archive_and_search(&folders), (1230, 4560));
        write("state.sqlite3", 7);
        write("index.sqlite3-wal", 8);
        write("notes.txt", 5000);
        let (mut archive, mut search) = (0, 0);
        add_database_files(home.path(), &mut archive, &mut search);
        assert_eq!((archive, search), (7, 8));

        write("profile/Default/Cache/Cache_Data/f_1", 700);
        write("profile/Default/Code Cache/js/x", 80);
        write("profile/GrShaderCache/data_1", 9);
        write("profile/Default/Local Storage/leveldb/log", 5000);
        write("profile/Default/Cache.txt", 5000);
        assert_eq!(cache_size(&home.path().join("profile")), 789);
    }
}
