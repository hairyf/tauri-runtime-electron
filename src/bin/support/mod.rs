//! Shared scaffolding for the real-Electron smoke binaries.
//!
//! This is deliberately a subdirectory: Cargo auto-discovers `src/bin/*.rs` and
//! `src/bin/*/main.rs`, so nothing here becomes a binary target by itself. Each
//! smoke binary declares the module with `#[path = "support/mod.rs"]`.

// Every binary uses a different subset of these helpers; unused ones must not
// turn into `dead_code` errors under `-D warnings`.
#![allow(dead_code)]

use std::{thread, time::Duration};

use tauri_runtime::{ExitRequestedEventAction, RunEvent, UserEvent};

/// Turns a hung window into a failed job instead of a blocked CI timeout.
///
/// The sleeping thread is detached: a normal process exit discards it, so the
/// guard costs nothing on success. `exit_code` selects the failure mode; `None`
/// aborts (a panic-safe teardown for suites that only report pass/fail), while
/// `Some` reports the suite's own unknown/unfinished status code.
pub fn watchdog(seconds: u64, message: &'static str, exit_code: Option<i32>) {
  thread::spawn(move || {
    thread::sleep(Duration::from_secs(seconds));
    eprintln!("{message}");
    match exit_code {
      Some(code) => std::process::exit(code),
      None => std::process::abort(),
    }
  });
}

/// Keeps the runtime alive when its last window closes.
///
/// The checks run on a worker while `run_return` pumps the UI thread, so the
/// implicit exit request must be vetoed; an explicit request carries a code and
/// ends the event loop.
pub fn keep_running_after_last_window<T: UserEvent>(event: &RunEvent<T>) {
  if let RunEvent::ExitRequested { code: None, tx } = event {
    let _ = tx.send(ExitRequestedEventAction::Prevent);
  }
}
