use electron_rs::{Electron, RpcRequest};
use std::{
  future::Future,
  path::PathBuf,
  sync::{mpsc, Arc},
  time::Duration,
};
use tokio::runtime::Runtime;

/// One queued unit of adapter work; the adapter thread reserves writer order by
/// polling it once before letting the next task in.
type Task = std::pin::Pin<Box<dyn Future<Output = ()> + Send>>;

// Scheduling belongs to the adapter; the built-in method and payload stay upstream-owned.
#[derive(serde::Serialize)]
#[serde(transparent)]
struct Notification<R>(R);

impl<R: RpcRequest> RpcRequest for Notification<R> {
  type Response = ();
  const METHOD: &'static str = R::METHOD;
  fn method(&self) -> &'static str { self.0.method() }
  fn deferred(&self) -> bool { self.0.deferred() }
  fn timeout(&self) -> Duration { self.0.timeout() }
  fn notification(&self) -> bool { true }
}

/// The synchronous Tauri traits enter the async client only through this bridge.
#[derive(Debug)]
pub(crate) struct Ipc {
  electron: Arc<Electron>,
  tasks: mpsc::SyncSender<Task>,
}

impl Ipc {
  pub(crate) fn connect(
    binary: PathBuf,
    port: u16,
    args: Vec<String>,
    timeout: Duration,
  ) -> Result<Arc<Self>, electron_rs::Error> {
    let (ready_tx, ready_rx) = mpsc::sync_channel(1);
    let (tasks, receiver) = mpsc::sync_channel::<Task>(1024);
    std::thread::Builder::new()
      .name("electron-rpc-adapter".into())
      .spawn(move || {
        // Tasks only park on channels, so two workers are enough: one runs, one is
        // spare. The default would reserve one thread per core for every runtime.
        let runtime = match tokio::runtime::Builder::new_multi_thread()
          .worker_threads(2)
          .enable_time()
          .build()
        {
          Ok(runtime) => runtime,
          Err(error) => {
            let _ = ready_tx.send(Err(error.into()));
            return;
          }
        };
        let electron = runtime.block_on(Electron::with_args(binary, port, &args, timeout));
        if ready_tx.send(electron).is_err() {
          return;
        }
        pump(runtime, receiver);
      })?;
    let electron = ready_rx
      .recv()
      .map_err(|_| electron_rs::Error::ChannelDisconnected)??;
    Ok(Arc::new(Self { electron, tasks }))
  }

  pub(crate) fn call<R: RpcRequest>(&self, request: R) -> Result<R::Response, electron_rs::Error> {
    let (sender, receiver) = mpsc::sync_channel(1);
    self.dispatch(request, move |result| {
      let _ = sender.send(result);
    })?;
    let receive = || receiver.recv().map_err(|_| electron_rs::Error::ChannelDisconnected)?;
    if tokio::runtime::Handle::try_current()
      .is_ok_and(|handle| handle.runtime_flavor() == tokio::runtime::RuntimeFlavor::MultiThread)
    {
      tokio::task::block_in_place(receive)
    } else {
      receive()
    }
  }

  pub(crate) fn client(&self) -> Arc<Electron> {
    self.electron.clone()
  }

  pub(crate) fn events(&self) -> Result<mpsc::Receiver<electron_rs::Event>, electron_rs::Error> {
    self.electron.events()
  }

  pub(crate) fn shutdown(&self) {
    self.electron.shutdown();
  }

  pub(crate) fn notify<R: RpcRequest>(&self, request: R) -> Result<(), electron_rs::Error> {
    self.dispatch(Notification(request), |result| {
      if let Err(error) = result {
        eprintln!("[electron] RPC notification failed: {error}");
      }
    })
  }

  pub(crate) fn dispatch<R: RpcRequest>(
    &self,
    request: R,
    callback: impl FnOnce(Result<R::Response, electron_rs::Error>) + Send + 'static,
  ) -> Result<(), electron_rs::Error> {
    let electron = Arc::clone(&self.electron);
    self
      .tasks
      .try_send(Box::pin(async move {
        callback(electron.call(request).await);
      }))
      .map_err(|error| match error {
        mpsc::TrySendError::Disconnected(_) => electron_rs::Error::ChannelDisconnected,
        mpsc::TrySendError::Full(_) => "Electron adapter task queue is full".into(),
      })
  }
}

/// Poll each queued task far enough to reserve the client's writer order, then
/// hand any task that is still waiting to the runtime so the queue keeps draining.
fn pump(runtime: Runtime, receiver: mpsc::Receiver<Task>) {
  while let Ok(mut task) = receiver.recv() {
    // Reserve the client's writer order before accepting the next request.
    let complete = runtime.block_on(std::future::poll_fn(|cx| {
      std::task::Poll::Ready(task.as_mut().poll(cx).is_ready())
    }));
    if !complete {
      runtime.spawn(task);
    }
  }
}

#[cfg(test)]
#[path = "rpc_runtime_tests.rs"]
mod writer_tests;

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn notifications_preserve_upstream_payload_and_deferred_scheduling() {
    let notification = Notification(electron_rs::rpc::webview::Eval {
      webview_id: 8, script: "1 + 1".into(), document_generation: None,
    });
    assert!(notification.notification() && notification.deferred());
    assert_eq!(notification.method(), "webview.eval");
    assert_eq!(serde_json::to_value(notification).unwrap(),
      serde_json::json!({"webviewId": 8, "script": "1 + 1"}));
  }
}
