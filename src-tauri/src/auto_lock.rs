//! MP-SEC-13 automatic lock: the PC sleeps, Windows locks, or 30 minutes pass
//! without use. Every trigger goes through `teardown_owner_session`, so capture,
//! local MCP, the remote gateway and the search update all stop.
//!
//! "Use" is the person (the window reports it), a browser save, or an
//! authenticated request of a connected agent; see `SecurityGate::note_use`.
use super::{begin_unlocked, teardown_owner_session, AppState};
use serde::{Deserialize, Serialize};
use std::{
    io::Write,
    path::Path,
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc, Mutex,
    },
    time::{Duration, Instant, SystemTime},
};
use tauri::{Emitter, Manager, State};

/// The page shows the locked gate when it receives this.
pub(crate) const AUTO_LOCKED_EVENT: &str = "mind-place://auto-locked";
const IDLE_LIMIT: Duration = Duration::from_secs(30 * 60);
const TICK: Duration = Duration::from_secs(15);
/// A tick this late means the PC was asleep and no notification arrived.
const SLEEP_GAP: Duration = Duration::from_secs(3 * 60);
const SETTINGS_FILE: &str = "auto-lock-v1.json";
const MAX_SETTINGS_BYTES: u64 = 256;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Trigger {
    Sleep,
    WindowsLock,
    Idle,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct AutoLockSettings {
    pub lock_with_windows: bool,
}

/// Backups and data upgrades in progress. Imports are seen through their slot.
static IDLE_HOLDS: AtomicUsize = AtomicUsize::new(0);

/// Keep one while a long owner task runs: the idle lock waits for it.
pub(crate) struct IdleHold(());

pub(crate) fn hold_idle_lock() -> IdleHold {
    IDLE_HOLDS.fetch_add(1, Ordering::SeqCst);
    IdleHold(())
}

impl Drop for IdleHold {
    fn drop(&mut self) {
        IDLE_HOLDS.fetch_sub(1, Ordering::SeqCst);
    }
}

fn data_dir(state: &AppState) -> &Path {
    state.archive_root.parent().unwrap_or(&state.archive_root)
}

/// On unless a readable file says otherwise.
fn lock_with_windows(data_dir: &Path) -> bool {
    let path = data_dir.join(SETTINGS_FILE);
    let small = std::fs::symlink_metadata(&path)
        .is_ok_and(|meta| meta.is_file() && meta.len() <= MAX_SETTINGS_BYTES);
    !small
        || std::fs::read(path)
            .ok()
            .and_then(|bytes| serde_json::from_slice::<AutoLockSettings>(&bytes).ok())
            .is_none_or(|settings| settings.lock_with_windows)
}

fn save_lock_with_windows(data_dir: &Path, enabled: bool) -> std::io::Result<()> {
    let settings = AutoLockSettings {
        lock_with_windows: enabled,
    };
    let mut file = tempfile::NamedTempFile::new_in(data_dir)?;
    file.write_all(&serde_json::to_vec(&settings)?)?;
    file.as_file().sync_all()?;
    file.persist(data_dir.join(SETTINGS_FILE))
        .map_err(|error| error.error)?;
    Ok(())
}

fn busy(state: &AppState) -> bool {
    IDLE_HOLDS.load(Ordering::SeqCst) > 0
        || state
            .running_import
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .is_some()
}

/// Lock if this trigger calls for it. Returns whether it did.
pub(crate) fn handle(state: &AppState, trigger: Trigger, now: Instant) -> bool {
    let due = match trigger {
        Trigger::Sleep => true,
        Trigger::WindowsLock => lock_with_windows(data_dir(state)),
        Trigger::Idle => {
            state
                .security
                .idle_for(now)
                .is_some_and(|idle| idle >= IDLE_LIMIT)
                && !busy(state)
        }
    };
    if due {
        // Also when already locked: an unlock may be on its way.
        teardown_owner_session(state);
    }
    due
}

/// A late tick stands in for a suspend notification that never came. When one
/// did come for this gap, it has locked already, and a session opened since the
/// PC woke up must stay open. `suspended_at` is the last notification.
fn tick_trigger(
    last_tick: SystemTime,
    now: SystemTime,
    suspended_at: Option<SystemTime>,
) -> Trigger {
    let gap = now.duration_since(last_tick).unwrap_or_default();
    // A tick can still run between the notification and the sleep itself.
    let notified = suspended_at.is_some_and(|at| at + 2 * TICK >= last_tick);
    if gap > SLEEP_GAP && !notified {
        Trigger::Sleep
    } else {
        Trigger::Idle
    }
}

/// Lock for `trigger` and tell the page.
fn lock_from_system(app: &tauri::AppHandle, trigger: Trigger) {
    if handle(&app.state::<AppState>(), trigger, Instant::now()) {
        // A missed event leaves a page whose every call fails as locked.
        let _ = app.emit(AUTO_LOCKED_EVENT, ());
    }
}

/// Watch Windows and the clock for as long as the app runs.
pub(crate) fn start(app: &tauri::AppHandle) {
    let suspended_at = Arc::new(Mutex::new(None));
    #[cfg(windows)]
    {
        let handle = app.clone();
        let suspended_at = Arc::clone(&suspended_at);
        let sink = move |trigger| {
            if trigger == Trigger::Sleep {
                *suspended_at
                    .lock()
                    .unwrap_or_else(|error| error.into_inner()) = Some(SystemTime::now());
            }
            lock_from_system(&handle, trigger);
        };
        if events::watch(sink).is_none() {
            crate::app_log::record("MP_AUTO_LOCK_UNAVAILABLE", "MP_AUTO_LOCK_EVENTS");
        }
    }
    let handle = app.clone();
    std::thread::spawn(move || {
        let mut last = SystemTime::now();
        loop {
            std::thread::sleep(TICK);
            let now = SystemTime::now();
            let suspended = *suspended_at
                .lock()
                .unwrap_or_else(|error| error.into_inner());
            let trigger = tick_trigger(last, now, suspended);
            last = now;
            lock_from_system(&handle, trigger);
        }
    });
}

#[tauri::command]
pub(super) fn note_user_activity(state: State<'_, AppState>) {
    state.security.note_use();
}

#[tauri::command]
pub(super) fn get_auto_lock_settings(
    state: State<'_, AppState>,
) -> Result<AutoLockSettings, String> {
    begin_unlocked(&state)?;
    Ok(AutoLockSettings {
        lock_with_windows: lock_with_windows(data_dir(&state)),
    })
}

#[tauri::command]
pub(super) fn set_lock_with_windows(
    state: State<'_, AppState>,
    enabled: bool,
) -> Result<AutoLockSettings, String> {
    begin_unlocked(&state)?;
    save_lock_with_windows(data_dir(&state), enabled)
        .map_err(|_| "MP_AUTO_LOCK_SAVE_FAILED".to_owned())?;
    Ok(AutoLockSettings {
        lock_with_windows: enabled,
    })
}

/// A hidden top-level window: power broadcasts and session notifications are
/// only sent to windows, and a message-only window gets no broadcasts.
#[cfg(windows)]
mod events {
    use super::Trigger;
    use std::sync::mpsc;
    use windows_sys::Win32::{
        Foundation::{HWND, LPARAM, LRESULT, WPARAM},
        System::{
            LibraryLoader::GetModuleHandleW,
            Power::RegisterSuspendResumeNotification,
            RemoteDesktop::{WTSRegisterSessionNotification, NOTIFY_FOR_THIS_SESSION},
        },
        UI::WindowsAndMessaging::{
            CreateWindowExW, DefWindowProcW, DispatchMessageW, GetMessageW, GetWindowLongPtrW,
            RegisterClassW, SetWindowLongPtrW, DEVICE_NOTIFY_WINDOW_HANDLE, GWLP_USERDATA, MSG,
            PBT_APMSUSPEND, WM_POWERBROADCAST, WM_WTSSESSION_CHANGE, WNDCLASSW, WTS_SESSION_LOCK,
        },
    };

    type Sink = Box<dyn Fn(Trigger) + Send>;

    pub(super) fn trigger_for(message: u32, wparam: WPARAM) -> Option<Trigger> {
        match (message, wparam as u32) {
            (WM_WTSSESSION_CHANGE, WTS_SESSION_LOCK) => Some(Trigger::WindowsLock),
            (WM_POWERBROADCAST, PBT_APMSUSPEND) => Some(Trigger::Sleep),
            _ => None,
        }
    }

    unsafe extern "system" fn procedure(
        window: HWND,
        message: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        if let Some(trigger) = trigger_for(message, wparam) {
            // SAFETY: the pointer is set once, on this thread, to a box that
            // is never freed; it is null until then.
            let sink = unsafe { GetWindowLongPtrW(window, GWLP_USERDATA) } as *const Sink;
            if let Some(sink) = unsafe { sink.as_ref() } {
                // Synchronous: Windows waits briefly before it sleeps.
                sink(trigger);
            }
        }
        // SAFETY: forwards the arguments Windows gave.
        unsafe { DefWindowProcW(window, message, wparam, lparam) }
    }

    /// Returns the window once it is listening.
    pub(super) fn watch(sink: impl Fn(Trigger) + Send + 'static) -> Option<isize> {
        let (ready, listening) = mpsc::channel();
        std::thread::spawn(move || {
            let class: Vec<u16> = "MindPlaceAutoLock\0".encode_utf16().collect();
            // SAFETY: the class name is NUL-terminated and outlives the window;
            // the sink box lives as long as the process.
            unsafe {
                let instance = GetModuleHandleW(std::ptr::null());
                let mut description: WNDCLASSW = std::mem::zeroed();
                description.lpfnWndProc = Some(procedure);
                description.hInstance = instance;
                description.lpszClassName = class.as_ptr();
                // Fails harmlessly when the class already exists.
                RegisterClassW(&description);
                let window = CreateWindowExW(
                    0,
                    class.as_ptr(),
                    std::ptr::null(),
                    0,
                    0,
                    0,
                    0,
                    0,
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    instance,
                    std::ptr::null(),
                );
                if window.is_null() {
                    return;
                }
                let sink: *mut Sink = Box::into_raw(Box::new(Box::new(sink)));
                SetWindowLongPtrW(window, GWLP_USERDATA, sink as isize);
                let session = WTSRegisterSessionNotification(window, NOTIFY_FOR_THIS_SESSION);
                // Needed for Modern Standby; the broadcast covers classic sleep.
                RegisterSuspendResumeNotification(window, DEVICE_NOTIFY_WINDOW_HANDLE);
                if session == 0 {
                    crate::app_log::record("MP_AUTO_LOCK_UNAVAILABLE", "MP_AUTO_LOCK_SESSION");
                }
                let _ = ready.send(window as isize);
                let mut message: MSG = std::mem::zeroed();
                while GetMessageW(&mut message, std::ptr::null_mut(), 0, 0) > 0 {
                    DispatchMessageW(&message);
                }
            }
        });
        listening.recv().ok()
    }
}

#[cfg(test)]
mod tests;
