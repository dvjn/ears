# ears

voice dictation for linux, macos and windows. press a hotkey, speak, and what
you said is copied to the clipboard or typed at the cursor.

the speech-to-text runs where you choose: on your own gpu machine with the
bundled servers, on any openai-compatible api, or inside the app with no
server at all.

- live preview while you talk
- one accurate pass over the whole recording for the final text
- stops by itself when you go quiet
- optional clean-up by a language model: spelling, punctuation, filler
  words, mis-heard names, optionally using text read from your screen as
  context
- separate servers for transcription and clean-up
- local history of past transcriptions

## how it fits together

ears is three programs. you always need the first; the other two are
optional.

- **ears** ([app/](app)): the desktop app, for linux, macos and windows. it
  lives in the tray, records the microphone, shows the live preview and
  delivers the text.
- **ears-stt** ([stt/](stt)): a speech-to-text server built on whisper.cpp.
  it speaks the openai api, plus a streaming endpoint for the live preview.
- **ears-llm** ([llm/](llm)): a chat server built on llama.cpp, with a
  catalog of small models (all under 3 gb of vram) that clean up
  transcripts. it speaks the openai api too.

the servers are released for linux x86_64 only, as static binaries that use
the gpu through vulkan. so there are three ways to run ears:

- **with your own servers**: run ears-stt (and ears-llm, if you want
  clean-up) on one linux gpu machine. the app on that machine finds them at
  their default addresses; apps on your other machines, whatever their os,
  reach them over the network.
- **with a hosted api**: skip the servers and give the app the url and key
  of any openai-compatible api.
- **on this device**: no server and no key. a small english model
  ([tinyasr](https://github.com/dkaraush/tinyasr)) runs on the cpu inside the
  app, on every os. it is less accurate than the larger whisper models and can
  miss very short phrases.

## get started

### 1. install ears

pick your system. each section covers installing, permissions, a hotkey and
starting ears at login. packages are on the
[releases](https://github.com/dvjn/ears/releases) page.

<details>
<summary><b>arch linux</b></summary>

install from the signed `[ears]` pacman repository, which every release
updates. trust its signing key, add it to `pacman.conf`, then install:

```sh
curl -fsSL https://raw.githubusercontent.com/dvjn/ears/main/packaging/ears.gpg | sudo pacman-key --add -
sudo pacman-key --lsign-key 4DDA82BEE1876C012B370C206EE7D0F38E85F53D
printf '\n[ears]\nServer = https://github.com/dvjn/ears/releases/latest/download\n' | sudo tee -a /etc/pacman.conf
sudo pacman -Syu ears
```

or install `ears-bin` from the AUR with your AUR helper (`ears-stt-bin` and
`ears-llm-bin` for the servers).

start ears with your session:

```sh
systemctl --user enable --now ears
```

if it says "dependency failed", your compositor doesn't run as a systemd
session: start `ears` from its autostart instead.

for a hotkey, bind `ears toggle` in your desktop's or compositor's keyboard
shortcuts.

to pick a microphone by name, ears needs pulseaudio (pipewire-pulse on
pipewire desktops); on plain alsa it records from the system default.

</details>

<details>
<summary><b>debian, ubuntu, fedora and other linux</b></summary>

install the `.deb` or `.rpm`, or run the `.AppImage` (all x86_64).

the deb and rpm packages include a systemd user unit to start ears with your
session:

```sh
systemctl --user enable --now ears
```

if it says "dependency failed", your compositor doesn't run as a systemd
session: start `ears` from its autostart instead.

with the AppImage, add it to your desktop's autostart instead.

for a hotkey, bind `ears toggle` in your desktop's or compositor's keyboard
shortcuts. with the AppImage, use its full path in place of `ears`.

to pick a microphone by name, ears needs pulseaudio (pipewire-pulse on
pipewire desktops); on plain alsa it records from the system default.

</details>

<details>
<summary><b>macos</b></summary>

install the `.dmg` for apple silicon (`aarch64`) or intel (`x64`). the app
isn't notarized, so the first launch is blocked; allow it under system
settings → privacy & security → open anyway.

- allow ears when it asks for the microphone.
- for **type at the cursor**, also allow it under system settings → privacy &
  security → accessibility.
- for **read the screen**, macos asks for the screen recording permission.

for a hotkey, create a shortcut in the shortcuts app with a "run shell
script" action running `/Applications/ears.app/Contents/MacOS/ears toggle`,
and assign it a keyboard shortcut.

to start ears at login, add it under system settings → general → login items.

</details>

<details>
<summary><b>windows</b></summary>

install the `.msi` or the `-setup.exe`. the installer isn't signed, so
smartscreen may warn; choose more info → run anyway.

ears can't type into apps running as administrator; with **copy to
clipboard** on, the result is still on the clipboard.

for a hotkey, create a desktop shortcut to `ears.exe toggle` and set a
shortcut key in its properties. `ears.exe` is in `%LOCALAPPDATA%\ears`
(setup installer) or `C:\Program Files\ears` (msi).

to start ears at login, put a shortcut to `ears.exe` in the startup folder
(`shell:startup`).

</details>

start ears. it has no window at first, only a tray icon.

### 2. choose where speech is transcribed

choose settings in the tray menu to open the window, then settings →
transcription. it lists your servers and **this device**; the one you select
is the one ears uses.

- **your own server**: [install ears-stt](#the-servers) on a linux gpu
  machine. if that is this machine, **this computer** in the list is already
  set up for it. if not, choose **+ add server**.
- **a hosted api**: choose **+ add server**.
- **this device**: select it. the model (35 mb) downloads the first time, and
  dictation works offline after that.

what to enter for a server:

| | server url | api key |
|---|---|---|
| ears-stt on this machine | `http://localhost:13278/v1` (the default) | none |
| ears-stt on another machine | `http://<host>:13278/v1` | the server's `EARS_STT_API_KEY` ([setup](#serving-other-machines)) |
| a hosted api | the api's url, like `https://api.openai.com/v1` | your key (can't be empty) |

the line under the fields says if ears can connect; the ↻ button checks
again. once it's connected, pick a **model** and a **language**.

### 3. dictate

click the tray icon, or choose start recording from its menu. speak. the
live preview shows your words as they are recognised. the recording ends
when you click again, after 3 seconds of silence, or after 2 minutes; **stop
after silence** and **longest recording** under settings → recording change
both limits.

the text is copied to the clipboard and shown in a notification. to have it
typed at the cursor instead of pasting it yourself, turn on **type at the
cursor** under settings → output.

with a hotkey bound, `ears toggle` does the same as clicking the tray icon:
it starts a recording, or stops the one that is running.

## the servers

ears-stt and ears-llm run on a linux x86_64 machine. they need the gpu's
vulkan driver (`nvidia-utils`, `vulkan-radeon` or `vulkan-intel`); without
one they run on the cpu.

<details>
<summary><b>arch linux</b></summary>

from the `[ears]` repository. if this machine doesn't have it yet, add it
first (the first three commands):

```sh
curl -fsSL https://raw.githubusercontent.com/dvjn/ears/main/packaging/ears.gpg | sudo pacman-key --add -
sudo pacman-key --lsign-key 4DDA82BEE1876C012B370C206EE7D0F38E85F53D
printf '\n[ears]\nServer = https://github.com/dvjn/ears/releases/latest/download\n' | sudo tee -a /etc/pacman.conf
sudo pacman -Syu ears-stt ears-llm
install -Dm600 /usr/share/doc/ears-stt/env.example ~/.config/ears-stt/env
install -Dm600 /usr/share/doc/ears-llm/env.example ~/.config/ears-llm/env
systemctl --user enable --now ears-stt ears-llm
```

</details>

<details>
<summary><b>other linux</b></summary>

the `ears-stt-*-x86_64.tar.gz` and `ears-llm-*-x86_64.tar.gz` release assets
hold the binary, the systemd unit and the example env file; the run sections
of [stt/README.md](stt/README.md#run) and [llm/README.md](llm/README.md#run)
show where each goes.

</details>

the first start downloads the default model, so it takes a while.

ears-stt listens on port 13278 and ears-llm on 13279, on 127.0.0.1 by
default, so only the app on the same machine can reach them, with no key.

### serving other machines

to let apps on other machines connect, each server needs a listen address
other machines can reach and an api key; it refuses a non-loopback address
without one. the key is any secret you choose, shared by the server and every
app that connects to it.

1. make a key for each server:

   ```sh
   openssl rand -hex 32
   ```

2. in `~/.config/ears-stt/env` (and likewise `~/.config/ears-llm/env` with
   the `EARS_LLM_` names), set the address and the key:

   ```sh
   # every address; a lan or tailscale address works too
   EARS_STT_HOST=0.0.0.0
   EARS_STT_API_KEY=<the key>
   ```

3. restart them: `systemctl --user restart ears-stt ears-llm`.
4. in each app, choose **+ add server** under settings → transcription, with
   `http://<server>:13278/v1` as the server url and the same key as its api
   key. do the same under settings → clean-up for ears-llm, with `:13279/v1`.

## clean-up and screen context

clean-up is off by default. to turn it on, switch on **clean up transcripts**
under settings → clean-up and select a server. **this computer** is ears-llm
on this machine (`http://localhost:13279/v1`); for ears-llm elsewhere or an
openai-compatible api, choose **+ add server**, as for transcription. the
finished transcript then goes to a language model before it is copied or
typed.

general models follow the **instructions**, which you can edit. models trained
only to fix dictation (like `speakoflow-mini`) use their own prompt and no
screen text.

**read the screen** takes a screenshot and reads its text with local ocr, so
on-screen jargon and names are spelled correctly. this sends text read from
your screen to the clean-up server.

- **linux**: grim if it is installed (for wlroots compositors), otherwise the
  desktop's screenshot portal. the **capture method** setting picks between
  them.
- **macos**: the primary monitor. macos asks for the screen recording
  permission.
- **windows**: the primary monitor.

the **capture method** setting does nothing outside linux. if the screen
can't be read, clean-up goes on without it; if clean-up fails, ears falls back
to the raw transcript.

## develop

the app (`app/`) is a [gpui](https://www.gpui.rs) front end over its backend
crate (`core/`). on linux, install the headers it builds against (debian and
ubuntu: `libasound2-dev libfontconfig-dev libfreetype-dev libwayland-dev
libxkbcommon-x11-dev libx11-xcb-dev libxcb1-dev`); at runtime it needs a
vulkan or opengl driver. the icons are in git lfs. then:

```sh
git lfs pull                       # icons
mise install                       # rust, cmake
EARS_SHOW=1 cargo run -p ears      # opens the main window at start
cargo test -p ears -p ears-core    # the app and its backend
```

the android app, a work in progress, is in [android/](android), with how to
install it.

installers come from [cargo-packager](https://github.com/crabnebula-dev/cargo-packager)
(`cargo packager -p ears --release` after `cargo build --release -p ears`)
and, for the rpm, `cargo generate-rpm -p app`.

the servers build on linux only:

```sh
git submodule update --init       # whisper.cpp, llama.cpp
cargo test -p ears-stt -p ears-llm   # needs the vulkan headers, see stt/README.md
```

## license

[mit](LICENSE)
