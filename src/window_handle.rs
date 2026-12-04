// Copyright 2019-2024 Tauri Programme within The Commons Conservancy
// SPDX-License-Identifier: Apache-2.0
// SPDX-License-Identifier: MIT

use crate::rpc;
use crate::runtime::{
  create_webview_impl, create_window_err, create_window_impl, ElectronRuntime, EventProxy, Message,
  RuntimeContext, unsupported,
};
#[cfg(any(target_os = "macos", target_os = "ios"))]
use crate::runtime::create_webview_err;
use electron_rs::RpcRequest;
use tauri_runtime::{
  dpi::PhysicalPosition,
  monitor::Monitor,
  webview::{DetachedWebview, PendingWebview},
  window::{DetachedWindow, PendingWindow, RawWindow, WindowId},
  DeviceEventFilter, Result, RuntimeHandle, UserEvent,
};
use tauri_utils::Theme;

#[derive(Debug, Clone)]
pub struct ElectronRuntimeHandle {
  pub(crate) context: RuntimeContext,
}

impl ElectronRuntimeHandle {
  /// Forwards one application-level Electron request.
  fn rpc<R: RpcRequest>(&self, request: R) -> Result<R::Response> {
    self
      .context
      .ipc
      .call(request)
      .map_err(|error| create_window_err(error.to_string()))
  }
}

impl<T: UserEvent> RuntimeHandle<T> for ElectronRuntimeHandle {
  type Runtime = ElectronRuntime;

  fn create_proxy(&self) -> EventProxy {
    EventProxy {
      run_tx: self.context.run_tx.clone(),
    }
  }

  #[cfg(target_os = "macos")]
  #[cfg_attr(docsrs, doc(cfg(target_os = "macos")))]
  fn set_activation_policy(
    &self,
    activation_policy: tauri_runtime::ActivationPolicy,
  ) -> Result<()> {
    let policy = match activation_policy {
      tauri_runtime::ActivationPolicy::Regular => rpc::app::ActivationPolicy::Regular,
      tauri_runtime::ActivationPolicy::Accessory => rpc::app::ActivationPolicy::Accessory,
      tauri_runtime::ActivationPolicy::Prohibited => rpc::app::ActivationPolicy::Prohibited,
      _ => rpc::app::ActivationPolicy::Regular,
    };
    self.rpc(rpc::AppActivationPolicy { policy }).map(|_| ())
  }

  #[cfg(target_os = "macos")]
  #[cfg_attr(docsrs, doc(cfg(target_os = "macos")))]
  fn set_dock_visibility(&self, visible: bool) -> Result<()> {
    self.rpc(rpc::AppDockVisibility { visible }).map(|_| ())
  }

  fn request_exit(&self, code: i32) -> Result<()> {
    self.context.send_message(Message::RequestExit(code))
  }

  /// Create a new webview window.
  fn create_window<F: Fn(RawWindow<'_>) + Send + 'static>(
    &self,
    pending: PendingWindow<T, Self::Runtime>,
    after_window_creation: Option<F>,
  ) -> Result<DetachedWindow<T, Self::Runtime>> {
    create_window_impl(&self.context, pending, after_window_creation)
  }

  fn create_webview(
    &self,
    window_id: WindowId,
    pending: PendingWebview<T, Self::Runtime>,
  ) -> Result<DetachedWebview<T, Self::Runtime>> {
    create_webview_impl(&self.context, window_id, pending)
  }

  /// Run a task on the main thread.
  fn run_on_main_thread<F: FnOnce() + Send + 'static>(&self, f: F) -> Result<()> {
    #[cfg(feature = "tauri")]
    let f = {
      let client = self.context.ipc.client();
      move || crate::command_bridge::with_client(client, f)
    };
    self.context.send_message(Message::Task(Box::new(f)))
  }

  fn display_handle(
    &self,
  ) -> std::result::Result<raw_window_handle::DisplayHandle<'_>, raw_window_handle::HandleError> {
    #[cfg(target_os = "linux")]
    return Ok(unsafe {
      raw_window_handle::DisplayHandle::borrow_raw(raw_window_handle::RawDisplayHandle::Xlib(
        raw_window_handle::XlibDisplayHandle::new(None, 0),
      ))
    });
    #[cfg(target_os = "macos")]
    return Ok(unsafe {
      raw_window_handle::DisplayHandle::borrow_raw(raw_window_handle::RawDisplayHandle::AppKit(
        raw_window_handle::AppKitDisplayHandle::new(),
      ))
    });
    #[cfg(windows)]
    return Ok(unsafe {
      raw_window_handle::DisplayHandle::borrow_raw(raw_window_handle::RawDisplayHandle::Windows(
        raw_window_handle::WindowsDisplayHandle::new(),
      ))
    });
    #[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
    unimplemented!("tauri-runtime-electron: unsupported target, no display handle available");
  }

  fn primary_monitor(&self) -> Result<Option<Monitor>> {
    crate::window::primary_monitor_of(&self.context)
  }

  fn monitor_from_point(&self, x: f64, y: f64) -> Result<Option<Monitor>> {
    crate::window::monitor_from_point_of(&self.context, x, y)
  }

  fn available_monitors(&self) -> Result<Vec<Monitor>> {
    crate::window::available_monitors_of(&self.context)
  }

  fn set_theme(&self, theme: Option<Theme>) {
    if let Err(error) = self.rpc(rpc::AppTheme {
      theme: crate::window::theme_of(theme),
    }) {
      eprintln!("[electron] set theme failed: {error}");
    }
  }

  /// Shows the application, but does not automatically focus it.
  #[cfg(target_os = "macos")]
  fn show(&self) -> Result<()> {
    self.rpc(rpc::AppShow {}).map(|_| ())
  }

  /// Hides the application.
  #[cfg(target_os = "macos")]
  fn hide(&self) -> Result<()> {
    self.rpc(rpc::AppHide {}).map(|_| ())
  }

  fn set_device_event_filter(&self, _: DeviceEventFilter) {
    unsupported(
      "RuntimeHandle::set_device_event_filter",
      "Electron reports no raw device events",
    );
  }

  #[cfg(target_os = "android")]
  fn find_class<'a>(
    &self,
    env: &mut jni::JNIEnv<'a>,
    activity: &jni::objects::JObject<'_>,
    name: impl Into<String>,
  ) -> std::result::Result<jni::objects::JClass<'a>, jni::errors::Error> {
    todo!("tauri-runtime-electron: Android is not a supported target")
  }

  #[cfg(target_os = "android")]
  fn run_on_android_context<F>(&self, f: F)
  where
    F: FnOnce(&mut jni::JNIEnv<'_>, &jni::objects::JObject<'_>, &jni::objects::JObject<'_>)
      + Send
      + 'static,
  {
    todo!("tauri-runtime-electron: Android is not a supported target")
  }

  #[cfg(any(target_os = "macos", target_os = "ios"))]
  fn fetch_data_store_identifiers<F: FnOnce(Vec<[u8; 16]>) + Send + 'static>(
    &self,
    _cb: F,
  ) -> Result<()> {
    Err(create_webview_err(
      "Electron sessions have no WKWebView data store to enumerate".into(),
    ))
  }

  #[cfg(any(target_os = "macos", target_os = "ios"))]
  fn remove_data_store<F: FnOnce(Result<()>) + Send + 'static>(
    &self,
    _uuid: [u8; 16],
    _cb: F,
  ) -> Result<()> {
    Err(create_webview_err(
      "Electron sessions have no WKWebView data store to remove".into(),
    ))
  }

  fn cursor_position(&self) -> Result<PhysicalPosition<f64>> {
    let point = self.rpc(rpc::CursorPosition {})?;
    Ok(PhysicalPosition::new(f64::from(point.x), f64::from(point.y)))
  }
}
