//! Injected events only: nothing here sleeps, locks or signs out the PC.
use super::*;
use crate::shutdown_race_regression_tests::Fixture;
use std::sync::{atomic::Ordering, Arc, Mutex};

/// The idle-hold counter is process wide.
static IDLE: Mutex<()> = Mutex::new(());

fn open_session() -> Fixture {
    let fixture = Fixture::new();
    fixture.publish().unwrap();
    assert!(fixture.descriptor_path().exists());
    fixture
}

fn assert_closed(fixture: &Fixture) {
    let state = &fixture.state;
    assert!(state.security.status().locked);
    assert!(!state.authority_ready.load(Ordering::Acquire));
    assert!(state.native_capture.lock().unwrap().is_none());
    assert!(state.vault.lock().unwrap().is_none());
    assert!(state.mcp.lock().unwrap().is_none());
    assert!(state.gateway.lock().unwrap().is_none());
    assert!(state.hosted.lock().unwrap().is_none());
    assert!(!fixture.descriptor_path().exists());
    // Unlike shutdown, the app can be unlocked again.
    assert!(!state.shutdown_requested.load(Ordering::Acquire));
}

fn assert_open(fixture: &Fixture) {
    assert!(!fixture.state.security.status().locked);
    assert!(fixture.state.vault.lock().unwrap().is_some());
    assert!(fixture.descriptor_path().exists());
}

fn after(minutes: u64) -> Instant {
    Instant::now() + Duration::from_secs(minutes * 60)
}

#[test]
fn sleep_closes_everything_even_during_an_import() {
    let fixture = open_session();
    let cancel = Arc::new(std::sync::atomic::AtomicBool::new(false));
    *fixture.state.running_import.lock().unwrap() = Some(cancel.clone());
    assert!(handle(&fixture.state, Trigger::Sleep, Instant::now()));
    assert_closed(&fixture);
    assert!(cancel.load(Ordering::Acquire));
}

#[test]
fn a_windows_lock_closes_everything_unless_switched_off() {
    let fixture = open_session();
    let folder = data_dir(&fixture.state).to_owned();
    assert!(lock_with_windows(&folder), "on by default");
    save_lock_with_windows(&folder, false).unwrap();
    assert!(!handle(
        &fixture.state,
        Trigger::WindowsLock,
        Instant::now()
    ));
    assert_open(&fixture);
    // A damaged setting is read as on.
    std::fs::write(folder.join(SETTINGS_FILE), b"{\"lock_with").unwrap();
    assert!(handle(&fixture.state, Trigger::WindowsLock, Instant::now()));
    assert_closed(&fixture);
}

#[test]
fn thirty_minutes_without_use_closes_everything() {
    let _serial = IDLE.lock().unwrap_or_else(|error| error.into_inner());
    let fixture = open_session();
    assert!(!handle(&fixture.state, Trigger::Idle, after(29)));
    assert_open(&fixture);
    assert!(handle(&fixture.state, Trigger::Idle, after(31)));
    assert_closed(&fixture);
    // Locked already: the idle check has nothing to do.
    assert!(!handle(&fixture.state, Trigger::Idle, after(90)));
}

#[test]
fn the_idle_lock_waits_for_an_import_or_a_backup() {
    let _serial = IDLE.lock().unwrap_or_else(|error| error.into_inner());
    let fixture = open_session();
    *fixture.state.running_import.lock().unwrap() =
        Some(Arc::new(std::sync::atomic::AtomicBool::new(false)));
    assert!(!handle(&fixture.state, Trigger::Idle, after(31)));
    fixture.state.running_import.lock().unwrap().take();
    let backup = hold_idle_lock();
    assert!(!handle(&fixture.state, Trigger::Idle, after(31)));
    assert_open(&fixture);
    drop(backup);
    assert!(handle(&fixture.state, Trigger::Idle, after(31)));
    assert_closed(&fixture);
}

#[test]
fn a_late_clock_tick_counts_as_sleep() {
    let last = SystemTime::UNIX_EPOCH + Duration::from_secs(1_000_000);
    let woken = last + SLEEP_GAP + TICK;
    assert_eq!(tick_trigger(last, last + TICK, None), Trigger::Idle);
    assert_eq!(tick_trigger(last, woken, None), Trigger::Sleep);
    // A notification of an earlier sleep says nothing about this one.
    let earlier = last - Duration::from_secs(3600);
    assert_eq!(tick_trigger(last, woken, Some(earlier)), Trigger::Sleep);
}

#[test]
fn a_late_tick_after_a_notified_sleep_leaves_the_new_session_open() {
    let _serial = IDLE.lock().unwrap_or_else(|error| error.into_inner());
    // Unlocked again after the wake-up, before the first late tick.
    let fixture = open_session();
    let last = SystemTime::UNIX_EPOCH + Duration::from_secs(1_000_000);
    let woken = last + Duration::from_secs(3600);
    // Notified just after the last tick, and just before it.
    for suspended in [last + Duration::from_secs(5), last - Duration::from_secs(1)] {
        let trigger = tick_trigger(last, woken, Some(suspended));
        assert_eq!(trigger, Trigger::Idle);
        assert!(!handle(&fixture.state, trigger, Instant::now()));
        assert_open(&fixture);
    }
    // Without a notification the session was open before the gap.
    assert!(handle(
        &fixture.state,
        tick_trigger(last, woken, None),
        Instant::now()
    ));
    assert_closed(&fixture);
}

#[cfg(windows)]
#[test]
fn injected_window_messages_reach_the_handler() {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        SendMessageW, PBT_APMRESUMEAUTOMATIC, PBT_APMSUSPEND, WM_POWERBROADCAST,
        WM_WTSSESSION_CHANGE, WTS_SESSION_LOCK, WTS_SESSION_UNLOCK,
    };
    let seen = Arc::new(Mutex::new(Vec::new()));
    let sink = seen.clone();
    let window = events::watch(move |trigger| sink.lock().unwrap().push(trigger)).unwrap();
    for (message, wparam) in [
        (WM_WTSSESSION_CHANGE, WTS_SESSION_UNLOCK),
        (WM_POWERBROADCAST, PBT_APMRESUMEAUTOMATIC),
        (WM_WTSSESSION_CHANGE, WTS_SESSION_LOCK),
        (WM_POWERBROADCAST, PBT_APMSUSPEND),
    ] {
        // SAFETY: a message to our own hidden window.
        unsafe { SendMessageW(window as _, message, wparam as usize, 0) };
    }
    assert_eq!(
        *seen.lock().unwrap(),
        [Trigger::WindowsLock, Trigger::Sleep]
    );
}
