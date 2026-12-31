//! Whether the user is in a terminal. Those paste with Ctrl+Shift+V, and take Ctrl+V for a key of the
//! program that runs in them.
//!
//! Wayland does not tell which app is in front, but the accessibility bus does, on all desktops and without
//! a permission. GNOME's terminals are there. Those that draw everything themselves (such as Alacritty and
//! kitty) are not, and get Ctrl+V as before.

use std::sync::mpsc::sync_channel;
use std::thread;
use std::time::Duration;

use ashpd::zbus::{self, connection::Builder, zvariant::OwnedObjectPath, Connection, Message};
use tokio::time::timeout;

/// It normally takes 50 ms. A large window can have thousands of parts, and the paste must not wait for them.
const SEARCH_TIME: Duration = Duration::from_millis(300);
/// For an app that hangs
const APP_TIME: Duration = Duration::from_millis(60);

// AT-SPI
const ROLE_TERMINAL: u32 = 60;
const STATE_ACTIVE: u32 = 1 << 1;
const STATE_FOCUSED: u32 = 1 << 12;

/// The app on the bus, and a part of it
type Part = (String, OwnedObjectPath);

/// Not when nobody can tell. The caller can be in a runtime, which could not wait for another one, so this has
/// its own thread.
pub fn has_focus() -> bool {
  let (sender, receiver) = sync_channel(1);
  thread::spawn(move || {
    let runtime = tokio::runtime::Builder::new_current_thread()
      .enable_all()
      .build();
    let is_terminal = runtime.is_ok_and(|runtime| {
      runtime.block_on(async {
        matches!(
          timeout(SEARCH_TIME, is_terminal_in_front()).await,
          Ok(Ok(true))
        )
      })
    });
    let _ = sender.send(is_terminal);
  });
  receiver.recv().unwrap_or(false)
}

async fn is_terminal_in_front() -> zbus::Result<bool> {
  let address: String = Connection::session()
    .await?
    .call_method(
      Some("org.a11y.Bus"),
      "/org/a11y/bus",
      Some("org.a11y.Bus"),
      "GetAddress",
      &(),
    )
    .await?
    .body()
    .deserialize()?;
  let bus = Builder::address(address.as_str())?.build().await?;

  let root = (
    "org.a11y.atspi.Registry".to_string(),
    OwnedObjectPath::try_from("/org/a11y/atspi/accessible/root")?,
  );
  for app in children(&bus, &root).await? {
    if let Ok(Ok(Some(window))) = timeout(APP_TIME, active_window(&bus, &app)).await {
      return has_focused_terminal(&bus, window).await;
    }
  }
  Ok(false)
}

async fn active_window(bus: &Connection, app: &Part) -> zbus::Result<Option<Part>> {
  for window in children(bus, app).await? {
    if has_state(bus, &window, STATE_ACTIVE).await? {
      return Ok(Some(window));
    }
  }
  Ok(None)
}

async fn has_focused_terminal(bus: &Connection, window: Part) -> zbus::Result<bool> {
  let mut parts = vec![window];
  while let Some(part) = parts.pop() {
    // Parts can disappear meanwhile
    if role(bus, &part).await.unwrap_or(0) == ROLE_TERMINAL
      && has_state(bus, &part, STATE_FOCUSED).await?
    {
      return Ok(true);
    }
    parts.extend(children(bus, &part).await.unwrap_or_default());
  }
  Ok(false)
}

async fn role(bus: &Connection, part: &Part) -> zbus::Result<u32> {
  ask(bus, part, "GetRole").await?.body().deserialize()
}

async fn children(bus: &Connection, part: &Part) -> zbus::Result<Vec<Part>> {
  ask(bus, part, "GetChildren").await?.body().deserialize()
}

async fn has_state(bus: &Connection, part: &Part, state: u32) -> zbus::Result<bool> {
  let states: Vec<u32> = ask(bus, part, "GetState").await?.body().deserialize()?;
  Ok(states.first().is_some_and(|states| states & state != 0))
}

async fn ask(bus: &Connection, (app, path): &Part, question: &str) -> zbus::Result<Message> {
  let interface = Some("org.a11y.atspi.Accessible");
  bus
    .call_method(Some(app.as_str()), path, interface, question, &())
    .await
}
