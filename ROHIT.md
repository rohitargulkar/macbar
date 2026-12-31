# Macbar

Dock, glass, menu bar and Spotlight for this PC. Rohit's own version of [Limani](https://github.com/ckagias/limani) 0.9.20 (MIT, keep the LICENSE file).

## What differs from the original
- The menu bar always shows, with a blurred background (`settings.rs`, `glass.rs`, `lens.rs`).
- A tap of the Windows key opens Spotlight. Win+S too. Ctrl+Esc still opens Start.
- Spotlight also searches your own folders in `C:\Users\rohit` (`Projects`, `My Files`), up to 40,000 files each, but not `Backups` (`search_sources.rs`, `search.rs`), and matches faster.
- Off: minimize effects, shake to find the pointer, the bottom-left hot corner, and Win+H (left to Windows' voice typing).
- The wallpaper is read once a minute and when Windows says it changed, not every 5 seconds (`lens.rs`).
- Lag: Wi-Fi, sound, battery and Recycle Bin are asked for on a background thread (`status.rs`), and search icons too (`spotlight.rs`).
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
- Control Center also has Battery, Search, Keyboard Language, muting, and the choice of speakers or headphones (`control.rs`). Its Bluetooth opens a menu with the devices and sending files.
- Windows' own speaker, Bluetooth, network, battery and microphone icons are left out while Macbar shows the same (`doubles` in `tray.rs`).
- The orange microphone dot goes by Windows' own microphone icon: this Windows no longer writes down who uses the microphone. The green camera dot doesn't work for the same reason.
- Lighter at rest: the bar keeps its texts between drawings (`words` in `menubar.rs`), windows get only the part that changed (`surface.rs`), the glass is looked at when a window moves and otherwise every 2 seconds instead of 4 times a second (`stir` in `running.rs`, `lens_wait` in `main.rs`), and the network speed asks only the real adapters (`stats.rs`).
- Much lighter in memory (about 14 MB, not 26): app icons are made by a short-lived helper and kept in small files next to the settings (`icon_helper.rs`, `icon_store.rs`, `dock_icons.rs`: `icons-dock.bin`, `icons-apps.bin`, made anew every week), so Windows' own large icon pictures never stay in Macbar. Apps keeps nothing while it's closed.
- The apps are looked through only when one may have come or gone, and what's known of a window or an app is remembered for five minutes (`may_change_apps`, `KNOWN` in `running.rs`, `unpinned` in `apps.rs`).
- Processor, memory and network are in Control Center ("System"), read only while it's open; the timer is there too (`control.rs`, `move_system` in `settings.rs`).
- Panels fade in and out (`fade.rs`); the words wait until the glass is on the screen, a few frames later (`ready` in `glass.rs`). They come with the normal arrow pointer and pressed looks; sizes they share are in `design.rs`. Digits that change are all equally wide (`text.rs`). An open menu follows the pointer along the top bar (`opens_by_going_there` in `main.rs`).
- A click on the island keeps the same player open until a click elsewhere (`keep_open`); a download or copy shows as a ring (`Task` in `island.rs`).
- A window can't stay with its title under the top bar (`uncover` in `shell.rs`).
- The calculator reads 1,250 as a thousand and some, 100+10% as 110, and "15% of 80" (`calc.rs`). The date goes by the region.
- Rohit chose to keep Windows' font, Segoe, on 29 December 2026: the lightest choice.
- Spotlight does things: sleep, lock, restart, dark mode, Do Not Disturb, volume, a screenshot, "timer 12 min" (`actions.rs`); restarting, shutting down and emptying the bin ask first. It converts units (`units.rs`) and money: the European Central Bank's rates, fetched at most once a day and only when a sum of money is typed (`rates.rs`), nothing about Rohit is sent. Recent things show when it's empty (arrow down), open windows are found too, results scroll, Space shows a Quick Look.
- Spotlight's clipboard list also has pictures and files, 6 MB of pictures at most and none larger than a 4K screen, in memory only; Return pastes into the app he came from (`clipboard.rs`). Copies that apps mark as private stay out.
- The look is "Coast", the design made with GPT on 29 December 2026: `design/coast` (kept out of git, 16 MB). Every panel is one plain sheet of glass, no bending and no pictures of the screen behind it (`glass.rs`); only the Dock and the bar keep the blurred wallpaper (`lens.rs`).
- The look is "Clear" since 31 December 2026: GPT's design that Rohit picked (`design/style-board` and `design/clear-control-center`, kept out of git), after he found the bent rim and the boxes on glass ugly. One sheet of glass per panel in one colour (`TINT` in `glass.rs`), white light falling on it from the top left (`WASH` in `design.rs`), a fine line along its top and a fainter one along its bottom, and no glass or outline on anything that stands on it. What's on is in `theme::active`, deep blue in light and pale in dark. Control Center has one row per connection with a switch, and the pencil beside its name edits it. The symbols in `signs.rs` are GPT's. The dark tint is a little denser than in the design (78 % for 74 %), as a test holds faint words at 4.5:1 over a white window. The open island still draws its gauges and travelling line (`island/live.rs`).
- Spotify needs no account here: what it plays shows in the island as any player's does. Spotlight steers whatever plays ("pause", "next song", "previous song" in `actions.rs`) and "spotify lofi" searches in Spotify's own app through its `spotify:search:` address.
- The guard starts a crashed Dock again up to three times in a row (`guard.rs`); after that Alt+/ does.
- Control Center's tiles stand in groups (`control_layout.rs`). An order Rohit made himself stays as it is; the old standard order shows in the new groups without its file being changed.
- To see a panel beside the design: the ignored tests named `preview` and `preview_design`, one at a time (`--test-threads=1`), with `MACBAR_REFERENCE` as the folder of the design's pictures. They write to `target/coast` (`reference.rs`).
- Until 30 December 2026 Macbar crashed when a song's state was read just as Windows changed it, a fault in Windows' `Windows.Media.MediaControl.dll`. It's now read only in the events that tell of a change, and once for a new player (`Told` in `media.rs`): never call `GetPlaybackInfo` or `GetTimelineProperties` anywhere else. After a crash the guard starts the Dock again (`crashed` in `guard.rs`). Crash files: `%LOCALAPPDATA%\CrashDumps`.
- Folders: "Show in File Explorer" goes to File Pilot when Windows opens folders with it (`file_pilot` in `shell.rs`); File Pilot shows the folder, not the marked file. "spotify" in Spotlight finds Needle and "task manager" finds Activity (`also` in `search_sources.rs`).
- `figures.rs` is no longer used.
- Windows' notifications are in the panel under the clock, over the widgets, by app (`toasts.rs` reads and clears them, `news.rs` is their card). Windows doesn't tell a program like this one when another comes, so they're read once after the start, when the panel opens and every 5 seconds while it's open, never otherwise. They're in memory only. A click opens the app, not the very message, and Windows' own buttons on them can't be pressed from here; for messages of Windows itself and of scripts it opens Windows' own list.
- Codex (GPT) gave Apps, the dialogs, the app switcher, window previews, stacks, the player, the screenshot bar and Quick Look the same look on 30 December 2026.
- With Windows' animations off, or on battery saver, nothing moves: the Dock doesn't magnify either (`grow` in `main.rs`).
- Known and left: whole-interface high contrast and Narrator aren't supported; a too tall Control Center shrinks instead of scrolling; "Restart?" takes a fresh press of Return as yes and goes ahead after 60 seconds, as on a Mac.
- `whole_bar.rs` is only tests: it paints the whole bar in thousands of states and looks for doubles, overlaps and icons out of reach.
- "Check for Updates" goes nowhere, as an update would replace this build with the original (`OWN_BUILD` in `update.rs`).

## Build and install
```
cargo test --release
cargo build --release
target\release\macbar.exe --install --quiet
```
Run the install from a normal terminal. Started from inside the Claude app, it gets a private copy of AppData and the registry.

To find what blocks the Dock, or what it spends its time on: `cargo build --release --features trace` writes everything over 5 ms to `target/trace.log`, every half minute what each kind of work took, and every minute what the memory is made of.

Settings: `%APPDATA%\Macbar\settings.ini`, or Macbar Settings in the menu at the top left.
Quit: right-click an empty part of the Dock. Uninstall: Windows Settings, Apps.
