//! Automatic discovery for the dependency build script. No application-specific knobs.

use std::{collections::BTreeMap, env, path::{Path, PathBuf}, process::Command};
use serde_json::{Map, Value};
use tauri_utils::{config::parse, platform::Target};

/// One preparation at a time: Cargo runs the build script twice for one target (as a
/// build-dependency and as a dependency), and both brand the same output directory.
pub struct PreparationLock {
  path: PathBuf,
}

impl Drop for PreparationLock {
  fn drop(&mut self) {
    let _ = std::fs::remove_file(&self.path);
  }
}

pub fn lock_preparation(root: &Path) -> Result<PreparationLock, String> {
  std::fs::create_dir_all(root).map_err(|error| format!("create Electron output {}: {error}", root.display()))?;
  let path = root.join(".preparation.lock");
  let stale = std::time::Duration::from_secs(600);
  let deadline = std::time::Instant::now() + std::time::Duration::from_secs(900);
  loop {
    match std::fs::OpenOptions::new().write(true).create_new(true).open(&path) {
      Ok(_) => return Ok(PreparationLock { path }),
      Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
        let aged = std::fs::metadata(&path).and_then(|meta| meta.modified()).ok()
          .and_then(|modified| modified.elapsed().ok())
          .is_some_and(|age| age > stale);
        if aged {
          let _ = std::fs::remove_file(&path);
          continue;
        }
        if std::time::Instant::now() >= deadline {
          return Err(format!("timed out waiting for {}", path.display()));
        }
        std::thread::sleep(std::time::Duration::from_millis(200));
      }
      Err(error) => return Err(format!("create {}: {error}", path.display())),
    }
  }
}

pub struct AppConfig {
  pub name: String,
  pub identifier: Option<String>,
  pub icon: Option<PathBuf>,
  pub inputs: Vec<PathBuf>,
  pub electron: Option<ElectronSource>,
}

/// A consuming package's Electron override for one target, read from
/// `[package.metadata.tauri-runtime-electron]`. `version` switches the release;
/// `mirror` overrides the ELECTRON_MIRROR base the release is downloaded from.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ElectronSource {
  pub version: Option<String>,
  pub mirror: Option<String>,
}

/// A just-exited Electron process or an antivirus scan can briefly hold the
/// staged Electron image, and publishing then fails with `Access is denied`
/// while renaming the distribution directory. Every attempt restages from
/// scratch and publishes atomically, so retry only that sharing violation
/// instead of failing the build for a lock that clears in seconds.
pub fn retry_publication<T, E: std::fmt::Display>(attempt: impl FnMut() -> Result<T, E>) -> Result<T, E> {
  retry_sharing_with(&[200, 400, 800, 1600, 3200], attempt)
}

fn retry_sharing_with<T, E: std::fmt::Display>(delays: &[u64], mut attempt: impl FnMut() -> Result<T, E>) -> Result<T, E> {
  let mut result = attempt();
  for delay in delays {
    let Err(error) = &result else { break };
    if !sharing_violation(&error.to_string()) { break; }
    std::thread::sleep(std::time::Duration::from_millis(*delay));
    result = attempt();
  }
  result
}

/// `ERROR_ACCESS_DENIED`, `ERROR_SHARING_VIOLATION` and `ERROR_LOCK_VIOLATION`
/// as Windows reports them through `std::io::Error`.
fn sharing_violation(message: &str) -> bool {
  ["(os error 5)", "(os error 32)", "(os error 33)"].iter().any(|code| message.contains(code))
}

/// Keep only the Electron distribution prepared for the current `TARGET`.
///
/// The host-side build-dependency copy and the target-side dependency share one
/// output root. Bundling maps the whole `target/electron` directory, so a host
/// build left behind next to the target distribution ships both: a macOS x64 app
/// then carries `darwin-x64` and `darwin-arm64` and doubles to 945 MB.
pub fn prune_foreign_distributions(root: &Path, keep: &Path) -> Result<Vec<PathBuf>, String> {
  let entries = match std::fs::read_dir(root) {
    Ok(entries) => entries,
    Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
    Err(error) => return Err(format!("read Electron output {}: {error}", root.display())),
  };
  let mut removed = Vec::new();
  for entry in entries.flatten() {
    let path = entry.path();
    if path == keep || !path.is_dir() || !path.join("electron-rs.json").is_file() { continue; }
    std::fs::remove_dir_all(&path)
      .map_err(|error| format!("remove stale Electron distribution {}: {error}", path.display()))?;
    removed.push(path);
  }
  Ok(removed)
}

pub fn discover(target_dir: &Path, target: Target, triple: &str) -> Result<Option<AppConfig>, String> {
  let mut manifests = Vec::new();
  for seed in [env::var_os("INIT_CWD").map(PathBuf::from), env::var_os("PWD").map(PathBuf::from), target_dir.parent().map(Path::to_path_buf)].into_iter().flatten() {
    if !seed.is_absolute() { continue; }
    if let Some(manifest) = seed.ancestors().find_map(|dir| {
      [dir.join("src-tauri/Cargo.toml"), dir.join("Cargo.toml")].into_iter().find(|path| path.is_file())
    }) {
      let manifest = manifest.canonicalize().map_err(|error| error.to_string())?;
      if !manifests.contains(&manifest) { manifests.push(manifest); }
    }
  }
  for manifest in manifests {
    let output = Command::new(env::var_os("CARGO").unwrap_or_else(|| "cargo".into()))
      .args(["metadata", "--no-deps", "--format-version", "1", "--offline", "--manifest-path"])
      .arg(&manifest).output().map_err(|error| format!("cargo metadata: {error}"))?;
    if !output.status.success() {
      return Err(format!("cargo metadata {}: {}", manifest.display(), String::from_utf8_lossy(&output.stderr)));
    }
    let metadata: Value = serde_json::from_slice(&output.stdout).map_err(|error| error.to_string())?;
    let mut apps = BTreeMap::new();
    for package in metadata["packages"].as_array().ok_or("cargo metadata has no packages")? {
      let Some(path) = package["manifest_path"].as_str().map(Path::new) else { continue };
      let Some(root) = path.parent() else { continue };
      if parse::folder_has_configuration_file(target, root) {
        let name = package["name"].as_str().ok_or("Cargo package has no name")?;
        let electron = electron_source(&package["metadata"], triple)?;
        apps.insert(root.to_path_buf(), (name.to_owned(), electron));
      }
    }
    if apps.len() > 1 {
      return Err(format!("cannot determine the Tauri application: multiple configs in {} ({})", manifest.display(), apps.keys().map(|path| path.display().to_string()).collect::<Vec<_>>().join(", ")));
    }
    if let Some((root, (package_name, electron))) = apps.into_iter().next() {
      let (mut config, mut inputs) = parse::read_from(target, &root).map_err(|error| error.to_string())?;
      if let Some(patch) = env::var_os("TAURI_CONFIG") {
        let patch: Value = serde_json::from_str(&patch.to_string_lossy()).map_err(|error| format!("TAURI_CONFIG: {error}"))?;
        json_patch::merge(&mut config, &patch);
      }
      inputs.push(root.join("Cargo.toml"));
      let mut app = identity(&root, &package_name, &config, target, inputs)?;
      app.electron = electron;
      return Ok(Some(app));
    }
  }
  Ok(None)
}

fn identity(root: &Path, package_name: &str, config: &Value, target: Target, inputs: Vec<PathBuf>) -> Result<AppConfig, String> {
  let name = match config.get("productName") {
    None | Some(Value::Null) => package_name.to_owned(),
    Some(Value::String(name)) => name.clone(),
    _ => return Err("Tauri productName must be a string".into()),
  };
  let identifier = match config.get("identifier") {
    None | Some(Value::Null) => None,
    Some(Value::String(identifier)) => Some(identifier.clone()),
    _ => return Err("Tauri identifier must be a string".into()),
  };
  if name.is_empty() || name == "." || name == ".."
    || name.chars().any(|ch| ch.is_control() || "<>:\"/\\|?*".contains(ch))
    || name.ends_with(['.', ' '])
  {
    return Err("Tauri productName must be a valid executable filename".into());
  }
  if identifier.as_deref().is_some_and(|identifier| {
    identifier.is_empty() || identifier.len() > 255
      || identifier.split('.').any(|part| part.is_empty() || !part.bytes().all(|ch| ch.is_ascii_alphanumeric() || ch == b'-'))
  }) {
    return Err("Tauri identifier must contain non-empty ASCII alphanumeric/hyphen components separated by dots".into());
  }
  let extension = match target { Target::Windows => Some("ico"), Target::MacOS => Some("icns"), _ => None };
  let icon = extension.and_then(|extension| {
    config.pointer("/bundle/icon").and_then(Value::as_array).into_iter().flatten()
      .filter_map(Value::as_str).map(|path| root.join(path))
      .find(|path| path.extension().is_some_and(|value| value.eq_ignore_ascii_case(extension)))
      .or_else(|| {
        let default = root.join(format!("icons/icon.{extension}"));
        default.is_file().then_some(default)
      })
  });
  if let Some(icon) = &icon {
    if !icon.is_file() { return Err(format!("Tauri bundle icon not found: {}", icon.display())); }
  }
  Ok(AppConfig { name, identifier, icon, inputs, electron: None })
}

/// Read the consuming package's per-target Electron override.
///
/// `metadata` is the package's `package.metadata` table from `cargo metadata`.
/// Top-level `version` and `mirror` are defaults; `targets.<triple>` overrides
/// them for the current build. Unknown keys fail so a typo cannot silently keep
/// the stock Electron.
pub fn electron_source(metadata: &Value, triple: &str) -> Result<Option<ElectronSource>, String> {
  let Some(value) = metadata.get("tauri-runtime-electron") else { return Ok(None) };
  let table = value.as_object().ok_or("package.metadata.tauri-runtime-electron must be a table")?;
  let mut source = source_fields(table, true, "package.metadata.tauri-runtime-electron")?;
  let mut selected = source.version.is_some() || source.mirror.is_some();
  if let Some(targets) = table.get("targets") {
    let targets = targets.as_object().ok_or("package.metadata.tauri-runtime-electron.targets must be a table")?;
    if let Some(entry) = targets.get(triple) {
      let context = format!("package.metadata.tauri-runtime-electron.targets.{triple}");
      let entry = entry.as_object().ok_or_else(|| format!("{context} must be a table"))?;
      let overrides = source_fields(entry, false, &context)?;
      selected |= overrides.version.is_some() || overrides.mirror.is_some();
      if overrides.version.is_some() { source.version = overrides.version; }
      if overrides.mirror.is_some() { source.mirror = overrides.mirror; }
    }
  }
  if !selected { return Ok(None); }
  validate_source(&source, triple)?;
  Ok(Some(source))
}

fn source_fields(table: &Map<String, Value>, allow_targets: bool, context: &str) -> Result<ElectronSource, String> {
  for key in table.keys() {
    let known = matches!(key.as_str(), "version" | "mirror") || (allow_targets && key == "targets");
    if !known { return Err(format!("{context}: unknown key {key:?}")); }
  }
  Ok(ElectronSource {
    version: optional_string(table, "version", context)?,
    mirror: optional_string(table, "mirror", context)?,
  })
}

fn optional_string(table: &Map<String, Value>, key: &str, context: &str) -> Result<Option<String>, String> {
  match table.get(key) {
    None | Some(Value::Null) => Ok(None),
    Some(Value::String(value)) => Ok(Some(value.clone())),
    _ => Err(format!("{context}.{key} must be a string")),
  }
}

fn validate_source(source: &ElectronSource, triple: &str) -> Result<(), String> {
  if let Some(version) = &source.version {
    if version.is_empty() || version.len() > 100
      || !version.starts_with(|ch: char| ch.is_ascii_digit())
      || !version.chars().all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '.' | '-'))
    {
      return Err(format!("package.metadata.tauri-runtime-electron: invalid Electron version {version:?} for {triple}"));
    }
  }
  if let Some(mirror) = &source.mirror {
    let scheme = mirror.starts_with("https://") || mirror.starts_with("http://");
    if !scheme || mirror.chars().any(char::is_whitespace) {
      return Err(format!("package.metadata.tauri-runtime-electron: Electron mirror must be an http(s) base URL without whitespace: {mirror:?}"));
    }
  }
  Ok(())
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn foreign_distributions_are_removed_and_plain_files_survive() {
    let root = std::env::temp_dir().join(format!("runtime-electron-prune-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let keep = root.join("darwin-x64");
    let foreign = root.join("darwin-arm64");
    for directory in [&keep, &foreign] {
      std::fs::create_dir_all(directory).unwrap();
      std::fs::write(directory.join("electron-rs.json"), "{}").unwrap();
    }
    let plain = root.join("notes");
    std::fs::create_dir_all(&plain).unwrap();
    std::fs::write(root.join("README"), "keep").unwrap();

    let removed = prune_foreign_distributions(&root, &keep).unwrap();

    assert_eq!(removed, vec![foreign.clone()], "only the foreign distribution is reported");
    assert!(keep.join("electron-rs.json").is_file(), "the target distribution must survive");
    assert!(!foreign.exists(), "the host distribution must be removed");
    assert!(plain.is_dir(), "directories without a marker are not Electron distributions");
    assert!(root.join("README").is_file(), "plain files are untouched");
    std::fs::remove_dir_all(&root).ok();
  }

  #[test]
  fn missing_output_root_is_not_an_error() {
    let root = std::env::temp_dir().join(format!("runtime-electron-absent-{}", std::process::id()));
    let keep = root.join("darwin-arm64");
    assert_eq!(prune_foreign_distributions(&root, &keep).unwrap(), Vec::<PathBuf>::new());
  }

  #[test]
  fn publication_retries_only_transient_sharing_violations() {
    let mut attempts = 0;
    let recovered: Result<&str, String> = retry_sharing_with(&[0; 5], || {
      attempts += 1;
      if attempts < 3 { Err("back up target/electron to target/.previous: Access is denied. (os error 5)".into()) } else { Ok("published") }
    });
    assert_eq!(recovered, Ok("published"), "a lock that clears must not fail the build");
    assert_eq!(attempts, 3);
    let mut permanent = 0;
    let refused: Result<(), String> = retry_sharing_with(&[0; 5], || {
      permanent += 1;
      Err("Electron source is incompatible; supply a stock distribution".into())
    });
    assert!(refused.is_err(), "other errors stay fatal");
    assert_eq!(permanent, 1, "non-sharing errors are not retried");
    let mut busy = 0;
    let exhausted: Result<(), String> = retry_sharing_with(&[0; 5], || {
      busy += 1;
      Err("rename: The process cannot access the file because it is being used by another process. (os error 32)".into())
    });
    assert!(exhausted.is_err(), "a lock that never clears still fails");
    assert_eq!(busy, 6, "one attempt plus five backoff retries");
  }


  #[test]
  fn electron_source_merges_defaults_with_the_current_target() {
    let metadata = serde_json::json!({
      "tauri-runtime-electron": {
        "version": "43.7.7",
        "targets": {
          "x86_64-unknown-linux-gnu": { "mirror": "https://example.com/electron" },
          "aarch64-apple-darwin": { "version": "44.0.0" }
        }
      }
    });
    let linux = electron_source(&metadata, "x86_64-unknown-linux-gnu").unwrap().unwrap();
    assert_eq!(linux.version.as_deref(), Some("43.7.7"));
    assert_eq!(linux.mirror.as_deref(), Some("https://example.com/electron"));

    let mac = electron_source(&metadata, "aarch64-apple-darwin").unwrap().unwrap();
    assert_eq!(mac.version.as_deref(), Some("44.0.0"), "a target entry overrides the default version");
    assert!(mac.mirror.is_none(), "the default mirror is not inherited from another target");

    let windows = electron_source(&metadata, "x86_64-pc-windows-msvc").unwrap().unwrap();
    assert_eq!(windows.version.as_deref(), Some("43.7.7"), "top-level fields apply to every target");
    assert!(windows.mirror.is_none());

    assert_eq!(electron_source(&serde_json::json!({}), "x86_64-unknown-linux-gnu").unwrap(), None);
    assert_eq!(
      electron_source(&serde_json::json!({"tauri-runtime-electron": {"targets": {"aarch64-apple-darwin": {"version": "44.0.0"}}}}), "x86_64-unknown-linux-gnu").unwrap(),
      None,
      "a map for another platform keeps this target on the stock source"
    );
    let mirror_only = electron_source(
      &serde_json::json!({"tauri-runtime-electron": {"mirror": "https://mirror.invalid/electron"}}),
      "x86_64-unknown-linux-gnu",
    ).unwrap().unwrap();
    assert!(mirror_only.version.is_none(), "a mirror can serve the default release");
  }

  #[test]
  fn electron_source_rejects_incomplete_or_unsafe_values() {
    let cases = [
      (serde_json::json!({"tauri-runtime-electron": {"version": "../escape"}}), "invalid Electron version"),
      (serde_json::json!({"tauri-runtime-electron": {"version": "44.0.0", "mirror": "ftp://example.com/electron"}}), "http(s) base URL"),
      (serde_json::json!({"tauri-runtime-electron": {"version": "44.0.0", "mirror": "https://example.com/electron mirror"}}), "whitespace"),
      (serde_json::json!({"tauri-runtime-electron": {"mirror": 1}}), "must be a string"),
      (serde_json::json!({"tauri-runtime-electron": {"versoin": "44.0.0"}}), "unknown key"),
      (serde_json::json!({"tauri-runtime-electron": {"version": 44}}), "must be a string"),
      (serde_json::json!({"tauri-runtime-electron": {"targets": []}}), "targets must be a table"),
      (serde_json::json!({"tauri-runtime-electron": {"targets": {"x86_64-unknown-linux-gnu": "version"}}}), "must be a table"),
    ];
    for (metadata, expected) in cases {
      let error = electron_source(&metadata, "x86_64-unknown-linux-gnu").unwrap_err();
      assert!(error.contains(expected), "expected {expected:?} in {error:?}");
    }
  }

  #[test]
  fn discovery_reads_electron_overrides_from_the_consuming_package() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("target").join(format!("electron-discovery-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("src")).unwrap();
    std::fs::create_dir_all(root.join("target")).unwrap();
    std::fs::write(root.join("src/lib.rs"), "").unwrap();
    std::fs::write(
      root.join("Cargo.toml"),
      "[package]\nname = \"discovery-probe\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\n\
       [package.metadata.tauri-runtime-electron.targets.x86_64-unknown-linux-gnu]\n\
       version = \"43.7.7\"\nmirror = \"https://example.com/electron\"\n",
    ).unwrap();
    std::fs::write(
      root.join("tauri.conf.json"),
      "{\"productName\":\"Probe App\",\"identifier\":\"com.example.probe\"}",
    ).unwrap();

    let app = discover(&root.join("target"), Target::Linux, "x86_64-unknown-linux-gnu")
      .unwrap().expect("the fixture is a Tauri application");
    let electron = app.electron.expect("the package metadata override is discovered");
    assert_eq!(electron.version.as_deref(), Some("43.7.7"));
    assert_eq!(electron.mirror.as_deref(), Some("https://example.com/electron"));

    let other = discover(&root.join("target"), Target::Linux, "aarch64-unknown-linux-gnu")
      .unwrap().expect("the fixture is still a Tauri application");
    assert!(other.electron.is_none(), "another target keeps the stock source");
    std::fs::remove_dir_all(&root).ok();
  }

  #[test]
  fn merged_tauri_identity_uses_platform_icon_and_package_name_fallback() {
    let root = Path::new(".");
    let mut config = serde_json::json!({"productName":"Base App","identifier":"org.example.app","bundle":{"icon":["icon.png"]}});
    json_patch::merge(&mut config, &serde_json::json!({"productName":null,"bundle":{"icon":[]}}));
    let app = identity(root, "consumer-package", &config, Target::Linux, Vec::new()).unwrap();
    assert_eq!(app.name, "consumer-package");
    assert_eq!(app.identifier.as_deref(), Some("org.example.app"));
    assert!(app.icon.is_none());
    assert!(identity(root, "consumer", &serde_json::json!({"productName":123}), Target::Windows, Vec::new()).is_err());
    for name in ["../app", "bad\nname", ".", "app "] {
      assert!(identity(root, "consumer", &serde_json::json!({"productName":name}), Target::Linux, Vec::new()).is_err());
    }
    for identifier in ["..", "../app", "org..app", "org.app\n"] {
      assert!(identity(root, "consumer", &serde_json::json!({"identifier":identifier}), Target::Linux, Vec::new()).is_err());
    }
  }
}
