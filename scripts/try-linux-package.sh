#!/bin/bash
# Installs a .deb of PasteBar in a clean Ubuntu container and uses it as a normal user, on an X11 desktop
# without a screen: records two copies, opens Quick Paste with its hotkey, and pastes the older one.
# usage, as root: try-linux-package.sh <package.deb> <folder for the screenshots>
set -euo pipefail

if [ "$(id -u)" = 0 ]; then
  export DEBIAN_FRONTEND=noninteractive
  apt-get update -qq
  apt-get install -y -qq --no-install-recommends "$(realpath "$1")" >/dev/null
  # Before the tools for the test, which could bring libraries that the package forgot
  if ldd /usr/bin/PasteBarTest | grep 'not found'; then exit 1; fi
  apt-get install -y -qq --no-install-recommends xvfb openbox xdotool xclip imagemagick dbus-x11 \
    fonts-dejavu-core python3-gi gir1.2-gtk-3.0 sqlite3 >/dev/null
  useradd -m tester
  mkdir -p "$2" && chmod 777 "$2"
  script=$(mktemp) && cp "$0" "$script" && chmod 755 "$script"
  exec su tester -c "bash $script - $(realpath "$2")"
fi

shots=$2
cd "$HOME"
export DISPLAY=:9 XDG_SESSION_TYPE=x11 XDG_RUNTIME_DIR="$HOME/run" LIBGL_ALWAYS_SOFTWARE=1
mkdir -m 700 "$XDG_RUNTIME_DIR"
Xvfb :9 -screen 0 1280x800x24 >/dev/null 2>&1 &
sleep 2
eval "$(dbus-launch --sh-syntax)"
openbox >/dev/null 2>&1 &

cat > target.py <<'P'
import gi
gi.require_version('Gtk', '3.0')
from gi.repository import Gtk
window = Gtk.Window(title='Another app', default_width=500, default_height=300)
text = Gtk.TextView()
def save(buffer):
    with open('pasted', 'w') as file:
        file.write(buffer.props.text)
text.get_buffer().connect('changed', save)
window.add(text)
window.show_all()
Gtk.main()
P
python3 target.py &

data="$HOME/.local/share/app.anothervision.pasteBar.test/pastebar-db.data"
PasteBarTest >first.log 2>&1 &
app=$!
sleep 25
import -window root "$shots/1-first-start.png"
kill $app
sleep 2
sqlite3 "$data" "update settings set value_text = 'Ctrl+Alt+V' where name = 'hotKeysShowHideQuickPasteWindow'"
PasteBarTest >second.log 2>&1 &
sleep 20

echo -n 'the older copy' | xclip -selection clipboard
sleep 2
echo -n 'the newer copy' | xclip -selection clipboard
sleep 2
xdotool search --name 'Another app' windowactivate --sync
xdotool key ctrl+alt+v
sleep 4
import -window root "$shots/2-quick-paste.png"
xdotool key Down
sleep 1
xdotool key Return
sleep 4
import -window root "$shots/3-pasted.png"

echo "user: $(id -un), $(uname -m), $(. /etc/os-release && echo "$PRETTY_NAME")"
echo "pasted: '$(cat pasted || true)'"
if [ "$(cat pasted)" != 'the older copy' ]; then
  tail -20 second.log
  exit 1
fi
