//! Whether the user is in a terminal. Those paste with Ctrl+Shift+V, and take Ctrl+V for a key of the
//! program that runs in them.
//!
//! Wayland does not tell which app is in front, but the accessibility bus does, on all desktops and without
//! a permission. GNOME's terminals are there. Those that draw everything themselves (such as Alacritty and
//! kitty) are not, and get Ctrl+V as before.

use std::sync::mpsc::sync_channel;
use std::thread;
use std::time::Duration;

use ashpd::zbus::zvariant::{OwnedObjectPath, OwnedValue};
use ashpd::zbus::{self, connection::Builder, Connection, Message};
use tokio::task::JoinSet;
use tokio::time::timeout;

/// It normally takes 50 ms. A large window can have thousands of parts, and the paste must not wait for them.
const SEARCH_TIME: Duration = Duration::from_millis(300);

/// Chrome, and the apps made with it. They have no part that is a terminal, but often thousands of others.
const TOOLKIT_WITHOUT_TERMINALS: &str = "Chromium";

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
  // All at once, because an app can hang. And more than one can say that it is in front: Chrome does it all
  // the time.
  let mut searches = JoinSet::new();
  for app in children(&bus, &root).await? {
    let bus = bus.clone();
    searches.spawn(async move { has_focused_terminal(&bus, &app).await.unwrap_or(false) });
  }
  while let Some(is_terminal) = searches.join_next().await {
    if is_terminal.unwrap_or(false) {
      return Ok(true);
    }
  }
  Ok(false)
}

/// In a window that is in front
async fn has_focused_terminal(bus: &Connection, app: &Part) -> zbus::Result<bool> {
  let mut parts = Vec::new();
  for window in children(bus, app).await? {
    if has_state(bus, &window, STATE_ACTIVE).await.unwrap_or(false) {
      parts.push(window);
    }
  }
  if parts.is_empty()
    || toolkit(bus, app)
      .await
      .is_ok_and(|name| name == TOOLKIT_WITHOUT_TERMINALS)
  {
    return Ok(false);
  }
  while let Some(part) = parts.pop() {
    // Parts can disappear meanwhile
    if role(bus, &part).await.unwrap_or(0) == ROLE_TERMINAL
      && has_state(bus, &part, STATE_FOCUSED).await.unwrap_or(false)
    {
      return Ok(true);
    }
    parts.extend(children(bus, &part).await.unwrap_or_default());
  }
  Ok(false)
}

async fn toolkit(bus: &Connection, (app, path): &Part) -> zbus::Result<String> {
  let property = ("org.a11y.atspi.Application", "ToolkitName");
  let answer = bus
    .call_method(
      Some(app.as_str()),
      path,
      Some("org.freedesktop.DBus.Properties"),
      "Get",
      &property,
    )
    .await?;
  let name: OwnedValue = answer.body().deserialize()?;
  Ok(name.try_into()?)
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
