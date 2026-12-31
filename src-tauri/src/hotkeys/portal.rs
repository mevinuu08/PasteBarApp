//! Hotkeys on Wayland, where only the desktop sees the keys while another app is in front: the
//! GlobalShortcuts portal. The desktop shows new hotkeys to the user, who can change or refuse them.

use std::collections::BTreeMap;
use std::time::Duration;

use ashpd::desktop::global_shortcuts::{GlobalShortcuts, NewShortcut};
use ashpd::desktop::Session;
use ashpd::WindowIdentifier;
use futures_util::StreamExt;
use tauri::{AppHandle, Manager};
use tauri_plugin_global_shortcut::{Code, Modifiers, Shortcut};
use tokio::sync::mpsc;
use tokio::time::{sleep_until, timeout, Instant};

use super::registry::HotkeyAction;
use super::{Problem, State};
use crate::services::translations::translations::Translations;

type ActiveSession = Session<'static, GlobalShortcuts<'static>>;
type Wanted = BTreeMap<HotkeyAction, Shortcut>;

/// The registry changes them one by one. The desktop gets them together, or it would ask twice.
const COLLECT_TIME: Duration = Duration::from_millis(300);

/// The action waits until the keys are released. The desktop keeps the release to itself, so a window of
/// PasteBar that has the focus before would take the key for held, and write its letter again and again.
/// After this time it goes on anyway, for a desktop that does not tell when they are released.
const RELEASE_TIME: Duration = Duration::from_secs(1);

pub struct Portal {
  wanted: Wanted,
  changes: mpsc::UnboundedSender<Wanted>,
}

/// Not on X11, where PasteBar can register them itself
pub fn is_needed() -> bool {
  std::env::var_os("WAYLAND_DISPLAY").is_some_and(|name| !name.is_empty())
}

impl Portal {
  pub fn new(app: AppHandle) -> Self {
    let (changes, receiver) = mpsc::unbounded_channel();
    tauri::async_runtime::spawn(async move { work(app, receiver).await });
    Self {
      wanted: Wanted::new(),
      changes,
    }
  }

  /// The answer of the user comes later, see `report`.
  pub fn register(&mut self, action: HotkeyAction, shortcut: Shortcut) -> Result<(), Problem> {
    trigger(&shortcut).ok_or(Problem::UnsupportedKey)?;
    self.wanted.insert(action, shortcut);
    self.send()
  }

  pub fn unregister(&mut self, shortcut: Shortcut) {
    self.wanted.retain(|_, other| *other != shortcut);
    let _ = self.send();
  }

  fn send(&self) -> Result<(), Problem> {
    self
      .changes
      .send(self.wanted.clone())
      .map_err(|_| Problem::Unavailable)
  }
}

async fn work(app: AppHandle, mut changes: mpsc::UnboundedReceiver<Wanted>) {
  let mut active = Wanted::new();
  let mut accepted = Wanted::new();
  let mut session: Option<ActiveSession> = None;

  while let Some(mut wanted) = changes.recv().await {
    while let Ok(Some(newer)) = timeout(COLLECT_TIME, changes.recv()).await {
      wanted = newer;
    }
    if wanted == active {
      continue;
    }
    // A session takes its hotkeys once. Closing it releases them.
    if let Some(session) = session.take() {
      if let Err(e) = session.close().await {
        eprintln!("Failed to release the hotkeys: {}", e);
      }
    }
    active = Wanted::new();
    if wanted.is_empty() {
      continue;
    }

    let mut problem = Problem::Refused;
    let mut result = bind(&app, &wanted).await;
    if let Err(e) = &result {
      eprintln!("Failed to register the hotkeys with the desktop: {}", e);
      // GNOME answers "other" when the user cancels
      if !matches!(e, ashpd::Error::Response(_)) {
        problem = Problem::Unavailable;
      }
      // The desktop knows these already and does not ask, so they go on
      let unchanged = unchanged(&wanted, &accepted);
      if !unchanged.is_empty() {
        result = bind(&app, &unchanged).await;
      }
    }

    let mut bound = Vec::new();
    if let Ok((new_session, actions)) = result {
      session = Some(new_session);
      bound = actions;
    }
    let (working, missing): (Wanted, Wanted) = wanted
      .into_iter()
      .partition(|(action, _)| bound.contains(action));
    accepted.extend(working.clone());
    active = working;
    report(&app, missing.into_keys().collect(), problem).await;
  }
}

fn unchanged(wanted: &Wanted, accepted: &Wanted) -> Wanted {
  wanted
    .iter()
    .filter(|(action, shortcut)| accepted.get(action) == Some(shortcut))
    .map(|(action, shortcut)| (*action, *shortcut))
    .collect()
}

async fn bind(
  app: &AppHandle,
  wanted: &Wanted,
) -> ashpd::Result<(ActiveSession, Vec<HotkeyAction>)> {
  inputbot::register_app().await;
  let portal = GlobalShortcuts::new().await?;
  let session = portal.create_session().await?;
  let mut presses = portal.receive_activated().await?;
  let mut releases = portal.receive_deactivated().await?;

  let shortcuts: Vec<NewShortcut> = wanted
    .iter()
    .map(|(action, shortcut)| {
      NewShortcut::new(
        id(*action, shortcut),
        Translations::get(description(*action)),
      )
      .preferred_trigger(trigger(shortcut).as_deref())
    })
    .collect();
  let ids: Vec<(String, HotkeyAction)> = wanted
    .iter()
    .map(|(action, shortcut)| (id(*action, shortcut), *action))
    .collect();

  // The desktop can ask the user, and its dialog must not open behind PasteBar
  let parent = crate::linux::open_main_window(app).map(|id| WindowIdentifier::from_xid(id.into()));
  let answer = portal
    .bind_shortcuts(&session, &shortcuts, parent.as_ref())
    .await?
    .response();
  let answer = match answer {
    Ok(answer) => answer,
    Err(e) => {
      let _ = session.close().await;
      return Err(e);
    }
  };
  let bound = answer
    .shortcuts()
    .iter()
    .filter_map(|shortcut| find(&ids, shortcut.id()))
    .collect();

  let app = app.clone();
  // The only way to its path
  let path = serde_json::to_value(&session).unwrap_or_default();
  // Ends with the connection. A closed session sends nothing any more.
  tauri::async_runtime::spawn(async move {
    let mut pressed: Option<(HotkeyAction, Instant)> = None;
    loop {
      let too_long = async {
        match pressed {
          Some((_, since)) => sleep_until(since + RELEASE_TIME).await,
          None => std::future::pending().await,
        }
      };
      tokio::select! {
        press = presses.next() => {
          let Some(press) = press else { break };
          if path == press.session_handle().as_str() && pressed.is_none() {
            pressed = find(&ids, press.shortcut_id()).map(|action| (action, Instant::now()));
          }
          continue;
        }
        release = releases.next() => {
          let Some(release) = release else { break };
          if path != release.session_handle().as_str() {
            continue;
          }
        }
        _ = too_long => {}
      }
      if let Some((action, _)) = pressed.take() {
        super::spawn_action(&app, action);
      }
    }
  });
  Ok((session, bound))
}

fn find(ids: &[(String, HotkeyAction)], id: &str) -> Option<HotkeyAction> {
  ids
    .iter()
    .find(|(other, _)| other == id)
    .map(|(_, action)| *action)
}

/// The settings page shows which ones the user refused, or the desktop cannot do.
async fn report(app: &AppHandle, missing: Vec<HotkeyAction>, problem: Problem) {
  if app.try_state::<std::sync::Mutex<State>>().is_none() {
    return;
  }
  let result = super::on_main_thread(app, move |state| {
    for action in missing {
      if !state.problems.iter().any(|(other, _)| *other == action) {
        state.problems.push((action, problem));
      }
    }
  });
  match result.await {
    Ok(()) => super::emit_changed(app).await,
    Err(e) => eprintln!("Failed to report the hotkeys: {}", e),
  }
}

/// With the keys, because the desktop keeps the keys of a name that it knows, also when PasteBar asks for
/// others.
fn id(action: HotkeyAction, shortcut: &Shortcut) -> String {
  format!(
    "{}-{}",
    action.setting_name(),
    trigger(shortcut).unwrap_or_default()
  )
}

fn description(action: HotkeyAction) -> &'static str {
  match action {
    HotkeyAction::ToggleWindows => "open_pastebar",
    HotkeyAction::QuickPaste => "quick_paste_title",
  }
}

/// As the shortcuts specification of freedesktop.org writes them, for example "CTRL+SHIFT+v"
fn trigger(shortcut: &Shortcut) -> Option<String> {
  let names = [
    (Modifiers::CONTROL, "CTRL"),
    (Modifiers::ALT, "ALT"),
    (Modifiers::SHIFT, "SHIFT"),
    (Modifiers::SUPER, "LOGO"),
  ];
  let mut parts: Vec<String> = names
    .into_iter()
    .filter(|(modifier, _)| shortcut.mods.contains(*modifier))
    .map(|(_, name)| name.to_string())
    .collect();
  parts.push(key_name(shortcut.key)?);
  Some(parts.join("+"))
}

/// The name of the key in X11
fn key_name(key: Code) -> Option<String> {
  let code = key.to_string();
  if let Some(letter) = code.strip_prefix("Key") {
    return Some(letter.to_lowercase());
  }
  if let Some(digit) = code.strip_prefix("Digit") {
    return Some(digit.to_string());
  }
  let is_function_key = code
    .strip_prefix('F')
    .is_some_and(|number| number.parse::<u8>().is_ok());
  if is_function_key {
    return Some(code);
  }
  let name = match key {
    Code::Space => "space",
    Code::Enter => "Return",
    Code::Tab => "Tab",
    Code::Backspace => "BackSpace",
    Code::Delete => "Delete",
    Code::Insert => "Insert",
    Code::Home => "Home",
    Code::End => "End",
    Code::PageUp => "Page_Up",
    Code::PageDown => "Page_Down",
    Code::ArrowUp => "Up",
    Code::ArrowDown => "Down",
    Code::ArrowLeft => "Left",
    Code::ArrowRight => "Right",
    Code::Escape => "Escape",
    Code::Backquote => "grave",
    Code::Minus => "minus",
    Code::Equal => "equal",
    Code::BracketLeft => "bracketleft",
    Code::BracketRight => "bracketright",
    Code::Backslash => "backslash",
    Code::Semicolon => "semicolon",
    Code::Quote => "apostrophe",
    Code::Comma => "comma",
    Code::Period => "period",
    Code::Slash => "slash",
    _ => return None,
  };
  Some(name.to_string())
}

#[cfg(test)]
mod tests {
  use super::*;

  fn trigger_of(text: &str) -> Option<String> {
    trigger(&super::super::keys::parse(text).unwrap())
  }

  #[test]
  fn writes_hotkeys_as_the_desktop_reads_them() {
    assert_eq!(trigger_of("Ctrl+Shift+V").as_deref(), Some("CTRL+SHIFT+v"));
    assert_eq!(trigger_of("Alt+F2").as_deref(), Some("ALT+F2"));
    assert_eq!(trigger_of("Super+Alt+1").as_deref(), Some("ALT+LOGO+1"));
    assert_eq!(trigger_of("Ctrl+Comma").as_deref(), Some("CTRL+comma"));
  }

  #[test]
  fn a_refused_hotkey_does_not_stop_the_other() {
    let keys = |text| super::super::keys::parse(text).unwrap();
    let toggle = (HotkeyAction::ToggleWindows, keys("Ctrl+Alt+P"));
    let accepted = Wanted::from([toggle, (HotkeyAction::QuickPaste, keys("Ctrl+Alt+V"))]);
    let wanted = Wanted::from([toggle, (HotkeyAction::QuickPaste, keys("Ctrl+Shift+C"))]);
    assert_eq!(unchanged(&wanted, &accepted), Wanted::from([toggle]));
  }

  #[test]
  fn changed_keys_get_another_name() {
    let id = |text| {
      id(
        HotkeyAction::QuickPaste,
        &super::super::keys::parse(text).unwrap(),
      )
    };
    assert_ne!(id("Ctrl+Shift+V"), id("Ctrl+Alt+V"));
  }
}
