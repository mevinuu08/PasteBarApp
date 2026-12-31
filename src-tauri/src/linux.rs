//! What only Linux needs: the kind of windows, and the permission to paste into other apps.
//!
//! On Wayland the desktop asks the user once (see `libs/inputbotlinux`). On X11 it needs none. Where a
//! desktop has no way at all, PasteBar copies and says that Ctrl+V pastes.

use std::collections::HashMap;
use std::hash::{BuildHasher, RandomState};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use ashpd::zbus::zvariant::Value;
use ashpd::zbus::Connection;
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use tauri::{AppHandle, Emitter, Manager, WebviewWindow};
use tokio::sync::OnceCell;
use x11rb::connection::Connection as _;
use x11rb::protocol::xproto::{
  AtomEnum, ClientMessageEvent, ConnectionExt as _, CreateWindowAux, EventMask, MapState, PropMode,
  WindowClass,
};
use x11rb::protocol::Event;
use x11rb::rust_connection::RustConnection;
use x11rb::wrapper::ConnectionExt as _;

use crate::app_windows::{self, OpenWindows};
use crate::services::translations::translations::Translations;

/// How long a new window can take until it is on the screen
const SHOW_TIME: Duration = Duration::from_secs(2);
/// In units of 4 bytes, as X11 counts. More than any password.
const MAX_ANSWER_SIZE: u32 = 64 * 1024;
/// Longer than arboard waits for the text (4 seconds). Otherwise a slow app could give its password after
/// PasteBar has stopped waiting for the mark.
const CLIPBOARD_ANSWER_TIME: Duration = Duration::from_secs(5);
const FOCUS_CHECK_INTERVAL: Duration = Duration::from_millis(40);

/// On Wayland, PasteBar runs as an X11 app through Xwayland, if that is there. Wayland on GNOME gives the
/// clipboard only to the app in front, so there would be no history, and no app can place its own window,
/// so Quick Paste could not open next to the cursor. Must run before the first window.
///
/// Set `GDK_BACKEND=wayland` to try it without.
pub fn choose_windows() {
  let is_set = |name| std::env::var_os(name).is_some_and(|value| !value.is_empty());
  if is_set("WAYLAND_DISPLAY") && is_set("DISPLAY") && !is_set("GDK_BACKEND") {
    std::env::set_var("GDK_BACKEND", "x11");
  }
}

/// What starts PasteBar the next time. The program inside of an AppImage is in a folder that exists only
/// while it runs, so there it is the AppImage itself.
pub fn program_path() -> std::io::Result<PathBuf> {
  match std::env::var_os("APPIMAGE") {
    Some(file) if std::env::var_os("APPDIR").is_some() => Ok(file.into()),
    _ => std::env::current_exe(),
  }
}

/// GNOME gives hotkeys and permissions only to an app that has a desktop entry with the name of its
/// identifier. The one of the packages has the name of the product, and an AppImage has none, so this adds
/// one for the user. It does not show up among the apps.
fn add_desktop_entry(identifier: &str, name: &str) -> std::io::Result<()> {
  let program = program_path()?;
  let (Some(dir), Some(program)) = (dirs::data_dir(), program.to_str()) else {
    return Ok(());
  };
  let entry = format!(
    "[Desktop Entry]\nType=Application\nName={name}\nExec={}\nTryExec={}\nIcon={name}\nNoDisplay=true\n",
    auto_launch::exec_line(program, &[]),
    program
  );
  let dir = dir.join("applications");
  let file = dir.join(format!("{identifier}.desktop"));
  // An AppImage can be moved
  if std::fs::read_to_string(&file).is_ok_and(|old| old == entry) {
    return Ok(());
  }
  std::fs::create_dir_all(dir)?;
  std::fs::write(file, entry)
}

/// Before anything can be pasted, and before the hotkeys
pub fn init_portals(identifier: &str, name: &str) {
  if let Err(e) = add_desktop_entry(identifier, name) {
    eprintln!("Failed to add the desktop entry: {}", e);
  }
  let dir = dirs::state_dir()
    .or_else(dirs::data_local_dir)
    .unwrap_or_else(std::env::temp_dir);
  inputbot::init(dir.join(identifier).join("paste-permission"), identifier);
}

pub fn is_paste_allowed() -> bool {
  inputbot::access() == inputbot::Access::Allowed
}

/// The number that X11 has for the window. None when PasteBar runs as a Wayland app.
fn x11_id(window: &WebviewWindow) -> Option<u32> {
  match window.window_handle().ok()?.as_raw() {
    RawWindowHandle::Xlib(handle) => u32::try_from(handle.window).ok(),
    RawWindowHandle::Xcb(handle) => Some(handle.window.get()),
    _ => None,
  }
}

/// For the dialogs of the desktop, which open in front of it
pub fn open_main_window(app: &AppHandle) -> Option<u32> {
  let window = app.get_webview_window("main")?;
  if !window.is_visible().unwrap_or(false) || window.is_minimized().unwrap_or(true) {
    return None;
  }
  x11_id(&window)
}

/// Gives the window the focus as soon as it is on the screen. GTK alone does not do it: it sends no time, and
/// the desktop then takes the request for an old one, and leaves the window behind the others.
pub fn spawn_focus(window: &WebviewWindow) {
  let Some(id) = x11_id(window) else { return };
  std::thread::spawn(move || {
    if let Err(e) = focus(id) {
      eprintln!("Failed to focus the window: {}", e);
    }
  });
}

/// The desktop ignores the request while it has not drawn the window yet, so this looks whether it worked.
fn focus(window: u32) -> Result<(), Box<dyn std::error::Error>> {
  let (connection, screen) = x11rb::connect(None)?;
  let root = connection.setup().roots[screen].root;
  let active_window = connection
    .intern_atom(false, b"_NET_ACTIVE_WINDOW")?
    .reply()?
    .atom;
  let mask = EventMask::SUBSTRUCTURE_REDIRECT | EventMask::SUBSTRUCTURE_NOTIFY;

  let started_at = Instant::now();
  while started_at.elapsed() < SHOW_TIME {
    if connection.get_window_attributes(window)?.reply()?.map_state == MapState::VIEWABLE {
      // 2: the user asked for it, and not the app by itself
      let data = [2, server_time(&connection, root)?, 0, 0, 0];
      let message = ClientMessageEvent::new(32, window, active_window, data);
      connection.send_event(false, root, mask, message)?.check()?;
    }
    std::thread::sleep(FOCUS_CHECK_INTERVAL);

    let active = connection
      .get_property(false, root, active_window, AtomEnum::WINDOW, 0, 1)?
      .reply()?;
    if active.value32().and_then(|mut ids| ids.next()) == Some(window) {
      return Ok(());
    }
  }
  Err("the desktop does not do it".into())
}

/// X11 tells the time only in events, so this changes something and looks when that was.
fn server_time(connection: &RustConnection, root: u32) -> Result<u32, Box<dyn std::error::Error>> {
  let window = connection.generate_id()?;
  let events = CreateWindowAux::new().event_mask(EventMask::PROPERTY_CHANGE);
  connection
    .create_window(
      0,
      window,
      root,
      0,
      0,
      1,
      1,
      0,
      WindowClass::INPUT_ONLY,
      0,
      &events,
    )?
    .check()?;
  connection.change_property8(
    PropMode::REPLACE,
    window,
    AtomEnum::WM_NAME,
    AtomEnum::STRING,
    b"PasteBar",
  )?;
  connection.flush()?;
  loop {
    if let Event::PropertyNotify(event) = connection.wait_for_event()? {
      return Ok(event.time);
    }
  }
}

/// Password managers mark what they copy, so that it is not kept. KeePassXC, KWallet and others use this
/// name.
const SECRET_MARK: &str = "x-kde-passwordManagerHint";

/// When the app that copied is closed, GNOME offers its text again, but without the mark. So this remembers
/// the last secret text until there is another one: not the text, but a number made of it that is different
/// at each start.
#[derive(Default)]
pub struct SecretCopies {
  random: RandomState,
  last: Option<u64>,
}

impl SecretCopies {
  /// Must be asked about every copy, before it is read.
  pub fn is_secret(&mut self) -> bool {
    self.ask(read_clipboard_text)
  }

  /// Must be asked again about the text that was read. The clipboard can change after the first question: it is
  /// empty for a moment when the app that copied is closed, before GNOME offers the text again.
  pub fn is_secret_text(&mut self, text: &str) -> bool {
    self.ask(|| Some(text.as_bytes().to_vec()))
  }

  fn ask(&mut self, read_text: impl Fn() -> Option<Vec<u8>>) -> bool {
    match read_clipboard_as(SECRET_MARK) {
      Ok(mark) => self.check(mark.is_some_and(|mark| mark == b"secret"), read_text),
      Err(e) => {
        // Rather a missing copy than a password in the history
        eprintln!("Failed to ask whether the copy is secret, so it is not kept: {}", e);
        true
      }
    }
  }

  fn check(&mut self, is_marked: bool, read_text: impl Fn() -> Option<Vec<u8>>) -> bool {
    if !is_marked && self.last.is_none() {
      return false;
    }
    let text = read_text().map(|text| self.random.hash_one(text));
    if is_marked {
      self.last = text;
      return true;
    }
    // An emptied clipboard does not change it
    if text.is_some() && text != self.last {
      self.last = None;
    }
    text.is_some() && text == self.last
  }
}

fn read_clipboard_text() -> Option<Vec<u8>> {
  read_clipboard_as("UTF8_STRING")
    .ok()
    .flatten()
    .filter(|text| !text.is_empty())
}

/// None when the app that copied does not offer this type. An error when it does not answer.
fn read_clipboard_as(name: &str) -> Result<Option<Vec<u8>>, Box<dyn std::error::Error>> {
  let (connection, screen) = x11rb::connect(None)?;
  let root = connection.setup().roots[screen].root;
  let clipboard = connection.intern_atom(false, b"CLIPBOARD")?.reply()?.atom;
  let target = connection
    .intern_atom(false, name.as_bytes())?
    .reply()?
    .atom;
  let window = connection.generate_id()?;
  let (class, options) = (WindowClass::INPUT_ONLY, CreateWindowAux::new());
  connection
    .create_window(0, window, root, 0, 0, 1, 1, 0, class, 0, &options)?
    .check()?;
  connection
    .convert_selection(window, clipboard, target, target, x11rb::CURRENT_TIME)?
    .check()?;

  let started_at = Instant::now();
  while started_at.elapsed() < CLIPBOARD_ANSWER_TIME {
    match connection.poll_for_event()? {
      Some(Event::SelectionNotify(event)) if event.property == x11rb::NONE => return Ok(None),
      Some(Event::SelectionNotify(event)) => {
        let answer = connection
          .get_property(
            true,
            window,
            event.property,
            AtomEnum::ANY,
            0,
            MAX_ANSWER_SIZE,
          )?
          .reply()?;
        return Ok(Some(answer.value));
      }
      Some(_) => {}
      None => std::thread::sleep(Duration::from_millis(5)),
    }
  }
  Err("the app that copied does not answer".into())
}

/// The user said "no", or closed the question. PasteBar asks again after its next start.
static IS_PASTE_DECLINED: AtomicBool = AtomicBool::new(false);

/// Whether keys can be pressed in other apps. If not, PasteBar asks for the permission, each time until the
/// user answers: the question can open behind another window, or be missed. After a "no", and where a
/// desktop has no way at all, the user sees that Ctrl+V pastes.
pub fn can_press_keys(app: &AppHandle) -> bool {
  match inputbot::access() {
    inputbot::Access::Allowed => true,
    inputbot::Access::NotAsked if !IS_PASTE_DECLINED.load(Ordering::SeqCst) => {
      app_windows::spawn_open(app, OpenWindows::MAIN);
      if let Err(e) = app.emit_to("main", "linux-paste-permission", ()) {
        eprintln!("Failed to show the dialog for the paste permission: {}", e);
      }
      false
    }
    _ => {
      notify(app, &Translations::get("linux_copied_only"));
      false
    }
  }
}

/// The windows of PasteBar can be hidden, so this is a message of the desktop. Not on this thread, which can
/// be the one with the windows. The connection stays open, because GNOME removes the messages of an app that
/// is gone.
fn notify(app: &AppHandle, text: &str) {
  static CONNECTION: OnceCell<Connection> = OnceCell::const_new();

  let text = text.to_string();
  let name = app.package_info().name.clone();
  tauri::async_runtime::spawn(async move {
    let hints = HashMap::<&str, Value>::new();
    let message = (
      name.as_str(),
      0u32,
      name.as_str(),
      text.as_str(),
      "",
      Vec::<&str>::new(),
      hints,
      -1i32,
    );
    let result = async {
      CONNECTION
        .get_or_try_init(Connection::session)
        .await?
        .call_method(
          Some("org.freedesktop.Notifications"),
          "/org/freedesktop/Notifications",
          Some("org.freedesktop.Notifications"),
          "Notify",
          &message,
        )
        .await
    };
    if let Err(e) = result.await {
      eprintln!("Failed to show a message: {}", e);
    }
  });
}

/// "allowed", "notAsked" or "unavailable"
#[tauri::command(async)]
pub fn get_paste_permission() -> &'static str {
  name(inputbot::access())
}

/// The desktop shows its dialog, and this waits for the answer.
#[tauri::command(async)]
pub fn ask_paste_permission(app_handle: AppHandle) -> &'static str {
  let access = inputbot::ask_for_access(open_main_window(&app_handle));
  IS_PASTE_DECLINED.store(access != inputbot::Access::Allowed, Ordering::SeqCst);
  name(access)
}

#[tauri::command]
pub fn decline_paste_permission() {
  IS_PASTE_DECLINED.store(true, Ordering::SeqCst);
}

fn name(access: inputbot::Access) -> &'static str {
  match access {
    inputbot::Access::Allowed => "allowed",
    inputbot::Access::NotAsked => "notAsked",
    inputbot::Access::Unavailable => "unavailable",
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn a_secret_copy_stays_secret_without_its_mark() {
    let mut copies = SecretCopies::default();
    let text = |text: &'static str| move || Some(text.as_bytes().to_vec());

    assert!(!copies.check(false, text("hello")));
    assert!(copies.check(true, text("password")));
    // The app is closed, and the desktop offers the text again
    assert!(copies.check(false, text("password")));
    assert!(!copies.check(false, || None));
    assert!(copies.check(false, text("password")));
    assert!(!copies.check(false, text("hello")));
    assert!(!copies.check(false, text("password")));
  }
}
