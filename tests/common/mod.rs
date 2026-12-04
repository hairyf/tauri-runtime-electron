// Each test binary uses a different subset of these helpers (the acquisition
// probes need only `block_on`, the Node checks only `node`), so unused ones must
// not fail the workspace's `-D warnings`.
#![allow(dead_code)]

use std::{
  future::Future,
  io::Read,
  path::Path,
  process::{Command, Stdio},
  thread,
  time::{Duration, Instant},
};

/// Runs one blocking check on its own current-thread Tokio runtime.
///
/// Every acquisition test owns one child process, so a shared runtime would
/// outlive the test that created it; the builder is the only repeated part.
pub fn block_on<F: Future>(future: F) -> F::Output {
  tokio::runtime::Builder::new_current_thread()
    .enable_all()
    .build()
    .expect("current-thread runtime")
    .block_on(future)
}

// Node executes root-owned JavaScript checks; Rust owns the assertions.
// These checks never launch Electron or children and have a parent deadline.
pub fn node(script: impl AsRef<Path>, args: &[&str]) -> String {
  let script = script.as_ref();
  let mut child = Command::new("node")
    .arg(script)
    .args(args)
    .stdout(Stdio::piped())
    .stderr(Stdio::inherit())
    .spawn()
    .unwrap_or_else(|error| panic!("run {} (Node 24+ required): {error}", script.display()));
  let mut stdout = child.stdout.take().unwrap();
  let output = thread::spawn(move || {
    let mut text = String::new();
    stdout.read_to_string(&mut text).unwrap();
    text
  });
  let deadline = Instant::now() + Duration::from_secs(15);
  let status = loop {
    match child.try_wait() {
      Ok(Some(status)) => break status,
      Ok(None) if Instant::now() < deadline => thread::sleep(Duration::from_millis(10)),
      result => {
        let _ = child.kill();
        let _ = child.wait();
        panic!(
          "{} timed out or failed to wait: {result:?}",
          script.display()
        );
      }
    }
  };
  let output = output.join().expect("read Node check output");
  assert!(
    status.success(),
    "{} failed with {status}: {output}",
    script.display()
  );
  output
}
