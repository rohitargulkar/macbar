# Macbar

Dock, glass, menu bar and Spotlight for this PC. Rohit's own version of [Limani](https://github.com/ckagias/limani) 0.9.20 (MIT, keep the LICENSE file).

## What differs from the original
- The menu bar always shows, with a blurred background (`settings.rs`, `glass.rs`, `lens.rs`).
- A tap of the Windows key opens Spotlight. Win+S too. Ctrl+Esc still opens Start.
- Spotlight also searches your own folders in `C:\Users\rohit` (`Projects`, `My Files`), up to 40,000 files each, but not `Backups` (`search_sources.rs`, `search.rs`), and matches faster.
- Off: minimize effects, shake to find the pointer, the bottom-left hot corner, and Win+H (left to Windows' voice typing).
- The wallpaper is read once a minute and when Windows says it changed, not every 5 seconds (`lens.rs`).
- Lag: Wi-Fi, sound, battery and Recycle Bin are asked for on a background thread (`status.rs`), search icons too (`spotlight.rs`), and the bent glass is drawn a row at a time (`lens.rs`).
- A hidden Dock slides up when an app wants attention, and stays up for Windows' permission and password prompts (`want_attention`, `call_for_prompts` in `main.rs`; `is_prompt` in `running.rs`).
- Alt+/ switches between this and Windows' own look. The app quits; only the small guard process stays, holding the shortcut (`guard.rs`).
- Store apps (ChatGPT, Claude, Settings, Terminal) open from the Dock again: this Windows gives them a bare app ID (`openable` in `apps.rs`).
- App icons are all the same rounded tile (`app_tile.rs`), and tray icons one colour (`one_colour` in `menubar.rs`), after Apple's Human Interface Guidelines.
- Built for this PC's processor only (`x86-64-v3` in `.cargo/config.toml`).
- Drag the top bar's icons into any order; it's kept in `%APPDATA%\Macbar\menubar.txt` (`bar_order.rs`). Clock and Control Center stay put.
- Drag an app that isn't kept in the Dock onto the Recycle Bin to take its icon away; the app stays open (`dismissed.rs`).
- A Dynamic Island at the top middle for music, a running timer, and whatever waits for you; hidden and idle otherwise (`island.rs`, switch in Settings, Menu Bar).
- The island also shows what has just happened, for a moment: the volume as its keys change it (in place of Windows' own flyout), the charger going in or out, a battery at 20 % and 10 %, Bluetooth devices connecting, Do Not Disturb (`notice.rs`, a switch under Dynamic Island in Settings). A thread of its own sets the volume and sleeps otherwise (`volume.rs`). Over a full-screen app, or when it can't set the volume, the volume keys stay Windows' own.
- What plays shows in the island even if its site gives only a name, as Netflix does: a tile with the site's first letter, or the app's icon. It says the title for 3 seconds as something starts, then shows bars that move (`island/song.rs`). Under the pointer: a line to click or drag, and only the buttons the app offers, or 10 seconds back and on. The bars stop on the battery saver, with Windows' animations off, and while nobody can see the screen.
- When several apps play or are paused, the one that plays is shown, whichever Windows calls current (`preferred` in `media.rs`).
- Snapped windows move down from under the menu bar when it appears, as after Alt+/ (`refit_others` in `shell.rs`).
- Recent apps that have been deleted leave the Dock (`is_gone` in `apps.rs`).
- Pop-ups of apps in the top bar, like OneDrive's, open under their icon: Macbar answers the apps that ask Windows where their icon and the taskbar are, and moves a window that opens elsewhere all the same (`tray.rs`).
- Right-click the top bar to choose what stays in it; the list stays open while you check things (`choose_bar_items` in `main.rs`, kept in `menubar.txt`). It's in the top left menu and in Settings, Menu Bar, too.
- Unchecked apps go behind the arrow, and so do those the bar has no room for. The arrow closes 3 seconds after the pointer has left the bar (`tray_split` in `menubar.rs`, `TRAY_TIMER`).
- Sound, Search and the keyboard language are in Control Center and no longer in the bar. An older settings file is changed once (`move_basics` in `settings.rs`; the line `basics_in_control_center` says it's done); checking them in the list puts them back.
- Control Center looks as in macOS 27, and also has Battery, Search, Keyboard Language, muting, and the choice of speakers or headphones (`control.rs`). Its Bluetooth opens a menu with the devices and sending files.
- Windows' own speaker, Bluetooth, network, battery and microphone icons are left out while Macbar shows the same (`doubles` in `tray.rs`).
- The orange microphone dot goes by Windows' own microphone icon: this Windows no longer writes down who uses the microphone. The green camera dot doesn't work for the same reason.
- Lighter at rest: the bar keeps its texts between drawings (`words` in `menubar.rs`), windows get only the part that changed (`surface.rs`), the glass is looked at when a window moves and otherwise every 2 seconds instead of 4 times a second (`stir` in `running.rs`, `lens_wait` in `main.rs`), and the network speed asks only the real adapters (`stats.rs`).
- `whole_bar.rs` is only tests: it paints the whole bar in thousands of states and looks for doubles, overlaps and icons out of reach.
- "Check for Updates" goes nowhere, as an update would replace this build with the original (`OWN_BUILD` in `update.rs`).

## Build and install
```
cargo test --release
cargo build --release
target\release\macbar.exe --install --quiet
```
Run the install from a normal terminal. Started from inside the Claude app, it gets a private copy of AppData and the registry.

To find what blocks the Dock, or what it spends its time on: `cargo build --release --features trace` writes everything over 5 ms to `target/trace.log`, and every half minute what each kind of work took.

Settings: `%APPDATA%\Macbar\settings.ini`, or Macbar Settings in the menu at the top left.
Quit: right-click an empty part of the Dock. Uninstall: Windows Settings, Apps.
