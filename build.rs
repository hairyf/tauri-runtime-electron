//! Acquire and brand Electron at build time; launching only reads packaged files.

mod build_support;

use std::env;
use tauri_utils::platform::Target;

fn main() {
  if let Err(error) = prepare() {
    panic!("Electron build failed: {error}");
  }
}

fn prepare() -> Result<(), String> {
  println!("cargo:rerun-if-changed=build_support.rs");
  for key in ["CARGO_TARGET_DIR", "INIT_CWD", "PWD", "TAURI_CONFIG", "ELECTRON_MIRROR"] {
    println!("cargo:rerun-if-env-changed={key}");
  }
  let triple = env::var("TARGET").map_err(|error| error.to_string())?;
  let target = Target::from_triple(&triple);
  // The output directory does not depend on the version, so resolve it before
  // application discovery can select a different Electron release.
  let directory = electron_rs::ElectronBuilder::new(electron_rs::DEFAULT_VERSION)
    .directory().map_err(|error| error.to_string())?;
  let output_root = directory.parent().ok_or("Electron output has no parent")?;
  let target_root = output_root.parent().ok_or("Electron output has no Cargo target root")?;
  // Discovery only reads application configuration, so it stays outside the
  // preparation lock, which serializes writers of the shared output directory.
  let app = build_support::discover(target_root, target, &triple)?;
  let source = app.as_ref().and_then(|app| app.electron.clone());
  let version = source.as_ref().and_then(|source| source.version.clone())
    .unwrap_or_else(|| electron_rs::DEFAULT_VERSION.to_owned());
  let mut builder = electron_rs::ElectronBuilder::new(version);
  if let Some(mirror) = source.as_ref().and_then(|source| source.mirror.clone()) {
    builder = builder.mirror(mirror);
  }
  if let Some(app) = app {
    for input in &app.inputs {
      println!("cargo:rerun-if-changed={}", input.display());
    }
    if let Some(icon) = &app.icon {
      println!("cargo:rerun-if-changed={}", icon.display());
    }
    println!("cargo:rustc-env=ELECTRON_RS_TAURI_PRODUCT_NAME={}", app.name);
    if let Some(identifier) = &app.identifier {
      println!("cargo:rustc-env=ELECTRON_RS_TAURI_IDENTIFIER={identifier}");
    }
    builder = builder.app_name(app.name);
    if matches!(target, Target::Windows | Target::MacOS) {
      if let Some(identifier) = app.identifier { builder = builder.identifier(identifier); }
      if let Some(icon) = app.icon { builder = builder.icon(icon); }
    }
  }
  let builder = builder.output(&directory);
  let _preparation = build_support::lock_preparation(output_root)?;
  let prepared = build_support::retry_publication(|| builder.build()).map_err(|error| error.to_string())?;
  if let Some(warning) = prepared.cleanup_warning {
    println!("cargo:warning={warning}");
  }
  let output_root = prepared.directory.parent().ok_or("Electron output has no parent")?;
  build_support::prune_foreign_distributions(output_root, &prepared.directory)?;
  println!("cargo:rustc-env=ELECTRON_RS_STAGED_BINARY={}", prepared.binary.display());
  Ok(())
}
