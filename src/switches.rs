// Copyright 2019-2024 Tauri Programme within The Commons Conservancy
// SPDX-License-Identifier: Apache-2.0
// SPDX-License-Identifier: MIT

//! Helpers for the Chromium command line the runtime hands to Electron.
//!
//! Chromium stores switches in a map keyed by name, so appending one that is
//! already there overwrites the previous value. The runtime does not rewrite
//! what the application asked for: it only names the switches that turn off a
//! security boundary.

/// Chromium switches that turn off a security boundary, mirroring the list
/// Chrome warns about in `chrome/browser/ui/startup/bad_flags_prompt.cc`.
///
/// Advisory only: the runtime still appends whatever the application asked for.
const DANGEROUS_SWITCHES: &[&str] = &[
  "disable-web-security",
  "no-sandbox",
  "allow-running-insecure-content",
  "disable-site-isolation-trials",
  "disable-features-site-per-process",
];

fn switch_name(arg: &str) -> Option<&str> {
  arg.strip_prefix("--")?.split('=').next()
}

/// Prints a warning for each documented-dangerous switch the application asked
/// for, so the flag shows up in the logs instead of in a CVE.
pub(crate) fn warn_about_dangerous_switches(args: &[String]) {
  for arg in args {
    if let Some(name) = switch_name(arg) {
      if DANGEROUS_SWITCHES.contains(&name) {
        eprintln!("[electron] WARNING: --{name} turns off a security boundary");
      }
    }
  }
}
