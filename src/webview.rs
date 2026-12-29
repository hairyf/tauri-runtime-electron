// Copyright 2019-2024 Tauri Programme within The Commons Conservancy
// SPDX-License-Identifier: Apache-2.0
// SPDX-License-Identifier: MIT

use crate::rpc;
use crate::runtime::{
  create_webview_err, position_payload, size_payload, ElectronRuntime, Message, RuntimeContext,
};
use electron_rs::RpcRequest;
use std::sync::{Arc, Mutex};
use tauri_runtime::{
  dpi::{PhysicalPosition, PhysicalSize, Position, Size},
  window::WindowId,
  Result, UserEvent, WebviewDispatch,
};
use url::Url;

#[cfg(feature = "tauri")]
pub fn capture_webview(webview: &tauri::Webview<ElectronRuntime>) -> tauri::Result<String> {
  crate::browser::route(webview, |view| {
    view.webview_call(electron_rs::rpc::webview::Capture { webview_id: view.id })
  })
}

#[cfg(feature = "tauri")]
pub async fn terminate_renderer(
  webview: &tauri::Webview<ElectronRuntime>, expected_url: &str, valid_for: std::time::Duration,
) -> tauri::Result<Option<u32>> {
  let started = std::time::Instant::now();
  let expected_url = expected_url.to_owned();
  let (client, webview_id) = crate::browser::route_async(webview, |view| Ok((view.context.ipc.client(), view.id))).await?;
  let context = client.call(electron_rs::rpc::webview::TerminationContext { webview_id })
    .await.map_err(|error| std::io::Error::other(error.to_string()))?;
  let Some(remaining) = valid_for.checked_sub(started.elapsed()) else { return Ok(None) };
  if remaining.is_zero() { return Ok(None); }
  let remaining_ms = u64::try_from(remaining.as_millis()).map_err(|error| std::io::Error::other(error.to_string()))?;
  let deadline_monotonic_ms = context.monotonic_ms.saturating_add(remaining_ms);
  client.call(electron_rs::rpc::webview::TerminateRenderer {
    webview_id,
    expected_url,
    expected_renderer_pid: context.renderer_pid,
    expected_document_generation: context.document_generation,
    deadline_monotonic_ms,
  }).await.map_err(|error| std::io::Error::other(error.to_string()).into())
}

#[derive(Debug)]
pub struct ElectronWebviewDispatcher {
  pub(crate) id: u32,
  pub(crate) document_generation: Option<u64>,
  pub(crate) context: RuntimeContext,
  pub(crate) last_evaluated_script: Arc<Mutex<Option<String>>>,
}

thread_local! {
  static IPC_DOCUMENT: std::cell::Cell<Option<(u32, u64)>> = const { std::cell::Cell::new(None) };
}

pub(crate) fn with_ipc_document<R>(id: u32, generation: Option<u64>, task: impl FnOnce() -> R) -> R {
  struct Restore(Option<(u32, u64)>);
  impl Drop for Restore { fn drop(&mut self) { IPC_DOCUMENT.set(self.0); } }
  let _restore = Restore(IPC_DOCUMENT.replace(generation.map(|generation| (id, generation))));
  task()
}

impl Clone for ElectronWebviewDispatcher {
  fn clone(&self) -> Self {
    Self {
      id: self.id,
      document_generation: self.document_generation.or_else(|| IPC_DOCUMENT.get().filter(|(id, _)| *id == self.id).map(|(_, generation)| generation)),
      context: self.context.clone(),
      last_evaluated_script: self.last_evaluated_script.clone(),
    }
  }
}

impl ElectronWebviewDispatcher {
  pub fn last_evaluated_script(&self) -> Option<String> {
    self.last_evaluated_script.lock().unwrap().clone()
  }

  /// Runs a request whose answer carries no data.
  fn unit<R: RpcRequest>(&self, request: R) -> Result<()> {
    self.webview_call(request).map(|_| ())
  }

  /// Records the script Tauri last evaluated on this webview.
  fn remember_script<S: Into<String>>(&self, script: S) -> String {
    let script = script.into();
    self.last_evaluated_script.lock().unwrap().replace(script.clone());
    script
  }

  /// Queries the guest's physical-pixel rect from the Electron side.
  fn rectangle(&self) -> Result<tauri_runtime::dpi::Rect> {
    let bounds = self.webview_call(rpc::WebviewBounds {
      webview_id: self.id,
    })?;
    Ok(tauri_runtime::dpi::Rect {
      position: Position::Physical(PhysicalPosition::new(bounds.bounds.x, bounds.bounds.y)),
      size: Size::Physical(PhysicalSize::new(bounds.bounds.width, bounds.bounds.height)),
    })
  }
}

impl ElectronWebviewDispatcher {
  // Tauri 2's `WebviewDispatch` has no history methods (the webview plugin drives
  // them through `eval`), so these stay inherent for direct use.
  pub fn go_back(&self) -> Result<()> {
    self.unit(rpc::WebviewGoBack { webview_id: self.id })
  }

  pub fn can_go_back(&self) -> Result<bool> {
    self.webview_call(rpc::WebviewCanGoBack {
      webview_id: self.id,
    })
  }

  pub fn go_forward(&self) -> Result<()> {
    self.unit(rpc::WebviewGoForward {
      webview_id: self.id,
    })
  }

  pub fn can_go_forward(&self) -> Result<bool> {
    self.webview_call(rpc::WebviewCanGoForward {
      webview_id: self.id,
    })
  }
}

impl<T: UserEvent> WebviewDispatch<T> for ElectronWebviewDispatcher {
  type Runtime = ElectronRuntime;

  fn run_on_main_thread<F: FnOnce() + Send + 'static>(&self, f: F) -> Result<()> {
    let webview = self.clone();
    self.context.send_message(Message::Task(Box::new(move || {
      crate::new_window::with_webview(webview, f)
    })))
  }

  fn on_webview_event<F: Fn(&tauri_runtime::window::WebviewEvent) + Send + 'static>(
    &self,
    f: F,
  ) -> tauri_runtime::WebviewEventId {
    let id = self.context.next_webview_event_id();
    self.context.add_webview_event_handler(self.id, id, f);
    id
  }

  /// Electron owns its WebContents in another process. There is no local native
  /// webview object compatible with Tauri's platform-specific downcasts.
  fn with_webview<F: FnOnce(Box<dyn std::any::Any>) + Send + 'static>(&self, _f: F) -> Result<()> {
    Err(create_webview_err(
      "WebviewDispatch::with_webview is unavailable: Electron owns the webview in another process"
        .into(),
    ))
  }

  #[cfg(target_os = "ios")]
  fn with_ios_webview<F: FnOnce(tauri_runtime::webview::IosWebviewHandle) + Send + 'static>(
    &self,
    _f: F,
  ) -> Result<()> {
    Ok(())
  }

  #[cfg(any(debug_assertions, feature = "devtools"))]
  fn open_devtools(&self) {
    if let Err(error) = crate::devtools::open(self) {
      eprintln!("[electron] open devtools failed: {error}");
    }
  }

  #[cfg(any(debug_assertions, feature = "devtools"))]
  fn close_devtools(&self) {
    if let Err(error) = crate::devtools::close(self) {
      eprintln!("[electron] close devtools failed: {error}");
    }
  }

  #[cfg(any(debug_assertions, feature = "devtools"))]
  fn is_devtools_open(&self) -> Result<bool> {
    crate::devtools::is_open(self)
  }

  fn set_zoom(&self, scale_factor: f64) -> Result<()> {
    self.unit(rpc::WebviewSetZoom {
      webview_id: self.id,
      scale_factor,
    })
  }

  fn eval_script<S: Into<String>>(&self, script: S) -> Result<()> {
    let script = self.remember_script(script);
    // Fire and forget: Tauri evaluates scripts from its event loop (channel
    // sends, event emitters), so a page that is busy for longer than
    // `IPC_TIMEOUT` must not block window events and IPC handling behind it.
    self
      .context
      .ipc
      .notify(rpc::EvalScript {
        webview_id: self.id,
        document_generation: self.document_generation,
        script,
      })
      .map_err(|error| tauri_runtime::Error::CreateWebview(Box::new(error)))
  }

  fn eval_script_with_callback<S: Into<String>>(
    &self,
    script: S,
    callback: impl Fn(String) + Send + 'static,
  ) -> Result<()> {
    let script = self.remember_script(script);
    self.context.window_for_webview(self.id)?;
    let run_tx = self.context.run_tx.clone();
    self
      .context
      .ipc
      .dispatch(
        rpc::EvalScriptCallback {
          webview_id: self.id,
          document_generation: self.document_generation,
          script,
        },
        move |result| {
          // Only a Send channel crosses threads, never the runtime's RefCells.
          let _ = run_tx.send(Message::Task(Box::new(move || match result {
            Ok(value) => callback(value.to_string()),
            Err(error) => eprintln!("[electron] script evaluation failed: {error}"),
          })));
        },
      )
      .map_err(|error| create_webview_err(error.to_string()))
  }

  fn url(&self) -> Result<String> {
    self.current_url()
  }

  fn bounds(&self) -> Result<tauri_runtime::dpi::Rect> {
    self.rectangle()
  }

  fn position(&self) -> Result<PhysicalPosition<i32>> {
    Ok(self.rectangle()?.position.to_physical::<i32>(1.0))
  }

  fn size(&self) -> Result<PhysicalSize<u32>> {
    Ok(self.rectangle()?.size.to_physical::<u32>(1.0))
  }

  fn navigate(&self, url: Url) -> Result<()> {
    self.unit(rpc::WebviewNavigate {
      webview_id: self.id,
      url: url.to_string(),
    })
  }

  fn reload(&self) -> Result<()> {
    self.unit(rpc::WebviewReload { webview_id: self.id })
  }

  fn print(&self) -> Result<()> {
    self.unit(rpc::WebviewPrint { webview_id: self.id })
  }

  fn close(&self) -> Result<()> {
    // Native views are owned independently; closing a page leaves its window alive.
    self.unit(rpc::WebviewClose { webview_id: self.id })
  }

  fn set_bounds(&self, bounds: tauri_runtime::dpi::Rect) -> Result<()> {
    self.unit(rpc::WebviewSetBounds {
      webview_id: self.id,
      bounds: bounds_input(Some(bounds.position), Some(bounds.size)),
    })
  }

  fn set_size(&self, size: Size) -> Result<()> {
    self.unit(rpc::WebviewSetBounds {
      webview_id: self.id,
      bounds: bounds_input(None, Some(size)),
    })
  }

  fn set_position(&self, position: Position) -> Result<()> {
    self.unit(rpc::WebviewSetBounds {
      webview_id: self.id,
      bounds: bounds_input(Some(position), None),
    })
  }

  fn set_focus(&self) -> Result<()> {
    self.unit(rpc::WebviewFocus { webview_id: self.id })
  }

  fn reparent(&self, window_id: WindowId) -> Result<()> {
    self.context.reparent_webview(self.id, window_id)
  }

  fn cookies(&self) -> Result<Vec<tauri_runtime::Cookie<'static>>> {
    let cookies = self.webview_call(rpc::WebviewCookies {
      webview_id: self.id,
      url: None,
    })?;
    Ok(parse_cookies(&cookies))
  }

  fn cookies_for_url(&self, url: Url) -> Result<Vec<tauri_runtime::Cookie<'static>>> {
    let cookies = self.webview_call(rpc::WebviewCookies {
      webview_id: self.id,
      url: Some(url.to_string()),
    })?;
    Ok(parse_cookies(&cookies))
  }

  fn set_cookie(&self, cookie: tauri_runtime::Cookie<'_>) -> Result<()> {
    let url = self.cookie_url(&cookie)?;
    self.unit(rpc::WebviewSetCookie {
      webview_id: self.id,
      cookie: rpc::webview::CookieInit {
        url,
        name: cookie.name().to_owned(),
        value: cookie.value().to_owned(),
        domain: cookie.domain().map(str::to_owned),
        path: cookie.path().map(str::to_owned),
        secure: Some(cookie.secure().unwrap_or(false)),
        http_only: cookie.http_only(),
        same_site: same_site(cookie.same_site()),
        expiration_date: cookie.expires_datetime().map(|date| date.unix_timestamp_nanos() as f64 / 1_000_000_000.0),
      },
    })
  }

  fn delete_cookie(&self, cookie: tauri_runtime::Cookie<'_>) -> Result<()> {
    let url = self.cookie_url(&cookie)?;
    self.unit(rpc::WebviewDeleteCookie {
      webview_id: self.id,
      url,
      name: cookie.name().to_owned(),
    })
  }

  /// Guests follow their CSS box; Electron's own auto-resize is forwarded for
  /// hosts that want the contents to track the window instead.
  fn set_auto_resize(&self, auto_resize: bool) -> Result<()> {
    self.unit(rpc::WebviewSetAutoResize {
      webview_id: self.id,
      auto_resize,
    })
  }

  fn clear_all_browsing_data(&self) -> Result<()> {
    self.unit(rpc::WebviewClearBrowsingData {
      webview_id: self.id,
    })
  }

  fn hide(&self) -> Result<()> {
    self.unit(rpc::WebviewVisibility {
      webview_id: self.id,
      visible: false,
    })
  }

  fn show(&self) -> Result<()> {
    self.unit(rpc::WebviewVisibility {
      webview_id: self.id,
      visible: true,
    })
  }

  fn set_background_color(&self, color: Option<tauri_utils::config::Color>) -> Result<()> {
    self.unit(rpc::WebviewBackgroundColor {
      webview_id: self.id,
      color: color.map(css_color),
    })
  }
}

impl ElectronWebviewDispatcher {
  fn current_url(&self) -> Result<String> {
    self.webview_call(rpc::WebviewUrl {
      webview_id: self.id,
    })
  }

  /// Use the committed page, not the builder URL or a requested navigation.
  fn cookie_url(&self, cookie: &tauri_runtime::Cookie<'_>) -> Result<String> {
    let raw = match cookie.domain() {
      Some(domain) => format!(
        "{}://{}/",
        if cookie.secure().unwrap_or(false) {
          "https"
        } else {
          "http"
        },
        domain.trim_start_matches('.')
      ),
      None => self.current_url()?,
    };
    let mut url = Url::parse(&raw).map_err(|error| create_webview_err(error.to_string()))?;
    if let Some(path) = cookie.path() {
      url.set_path(path);
    }
    Ok(url.into())
  }
}

impl ElectronWebviewDispatcher {
  pub(crate) fn webview_call<R: RpcRequest>(&self, request: R) -> Result<R::Response> {
    self
      .context
      .ipc
      .call(request)
      .map_err(|error| tauri_runtime::Error::CreateWebview(Box::new(error)))
  }
}

/// A bounds update that changes only the axes the caller named.
fn bounds_input(position: Option<Position>, size: Option<Size>) -> rpc::webview::BoundsInput {
  rpc::webview::BoundsInput {
    position: position.map(position_payload),
    size: size.map(size_payload),
    physical: None,
  }
}

fn parse_cookies(cookies: &[rpc::webview::Cookie]) -> Vec<tauri_runtime::Cookie<'static>> {
  cookies.iter().map(|cookie| {
    let mut builder = tauri_runtime::Cookie::build((cookie.name.clone(), cookie.value.clone()))
      .path(cookie.path.clone().unwrap_or_else(|| "/".into()));
    // Host-only cookies must remain host-only when set again.
    if !cookie.host_only.unwrap_or(false) {
      if let Some(domain) = &cookie.domain { builder = builder.domain(domain.clone()); }
    }
    builder = builder.secure(cookie.secure.unwrap_or(false))
      .http_only(cookie.http_only.unwrap_or(false));
    if let Some(same_site) = match cookie.same_site {
      rpc::webview::SameSite::Strict => Some(cookie::SameSite::Strict),
      rpc::webview::SameSite::Lax => Some(cookie::SameSite::Lax),
      rpc::webview::SameSite::NoRestriction => Some(cookie::SameSite::None),
      rpc::webview::SameSite::Unspecified => None,
    } { builder = builder.same_site(same_site); }
    if !cookie.session {
      if let Some(date) = cookie.expiration_date.filter(|date| date.is_finite())
        .and_then(|date| cookie::time::OffsetDateTime::from_unix_timestamp_nanos((date * 1_000_000_000.0) as i128).ok()) {
        builder = builder.expires(date);
      }
    }
    builder.build()
  }).collect()
}

fn same_site(value: Option<cookie::SameSite>) -> Option<rpc::webview::SameSite> {
  value.map(|value| match value {
    cookie::SameSite::Strict => rpc::webview::SameSite::Strict,
    cookie::SameSite::Lax => rpc::webview::SameSite::Lax,
    cookie::SameSite::None => rpc::webview::SameSite::NoRestriction,
  })
}

fn css_color(color: tauri_utils::config::Color) -> String {
  format!(
    "rgba({}, {}, {}, {:.3})",
    color.0,
    color.1,
    color.2,
    color.3 as f64 / 255.0
  )
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn cookies_preserve_session_expiry_host_scope_and_same_site() {
    let snapshots: Vec<rpc::webview::Cookie> = serde_json::from_value(serde_json::json!([
      {"name": "host", "value": "a", "domain": "example.test", "hostOnly": true,
       "path": "/", "secure": true, "httpOnly": true, "session": true, "sameSite": "unspecified"},
      {"name": "persistent", "value": "b", "domain": ".example.test", "hostOnly": false,
       "path": "/app", "session": false, "expirationDate": 1800000000.5, "sameSite": "no_restriction"},
    ])).unwrap();
    let cookies = parse_cookies(&snapshots);
    assert_eq!(cookies[0].domain(), None);
    assert_eq!(cookies[0].expires(), None);
    assert_eq!(cookies[0].same_site(), None);
    assert_eq!(cookies[0].secure(), Some(true));
    assert_eq!(cookies[0].http_only(), Some(true));
    // cookie::Cookie normalizes the legacy leading dot on domain cookies.
    assert_eq!(cookies[1].domain(), Some("example.test"));
    assert_eq!(cookies[1].path(), Some("/app"));
    assert_eq!(cookies[1].expires_datetime().unwrap().unix_timestamp_nanos(), 1_800_000_000_500_000_000);
    assert_eq!(same_site(cookies[1].same_site()), Some(rpc::webview::SameSite::NoRestriction));
  }
}
