//! Windows' notifications: read when the panel under the clock opens and while it's open, and
//! cleared from it. Windows tells programs like this one nothing by itself when another comes,
//! so nothing here runs while the panel is closed. What they say is kept in memory only: it's
//! never written to a file or a log.

use std::collections::{HashMap, HashSet};
use std::sync::mpsc::{Sender, channel};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::time::Duration;

use tiny_skia::Pixmap;
use windows::UI::Notifications::Management::{
    UserNotificationListener, UserNotificationListenerAccessStatus as Access,
};
use windows::UI::Notifications::{NotificationKinds, UserNotification};
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx};
use windows::Win32::UI::WindowsAndMessaging::PostMessageW;
use windows::core::h;

/// The most letters of one that are kept: far more than two lines show.
const LONGEST: usize = 300;
/// How long Windows gets to take cleared ones off its list before that's read again.
const SETTLES: Duration = Duration::from_millis(150);

/// One notification.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Toast {
    /// Windows' number for it.
    pub id: u32,
    /// The ID of the app it's from, and that app's name.
    pub app: String,
    pub name: String,
    pub title: String,
    pub body: String,
    /// When it came, as Windows counts: tenths of a microsecond since 1601, in UTC.
    pub at: i64,
}

/// What was last read.
#[derive(Clone, Default)]
pub struct Reading {
    /// Newest first.
    pub toasts: Vec<Arc<Toast>>,
    /// The apps' icons by their IDs, `None` for one that has none.
    pub icons: HashMap<String, Option<Arc<Pixmap>>>,
    /// Windows' settings don't let Macbar read them.
    pub refused: bool,
}

#[derive(Default)]
struct Shared {
    reading: Option<Reading>,
    /// Those cleared here that Windows may still have.
    cleared: HashSet<u32>,
}

static SHARED: Mutex<Option<Shared>> = Mutex::new(None);

fn shared<R>(f: impl FnOnce(&mut Shared) -> R) -> R {
    let mut shared = SHARED.lock().unwrap_or_else(PoisonError::into_inner);
    f(shared.get_or_insert_default())
}

/// What was last read, without what has been cleared since; None before the first time.
pub fn latest() -> Option<Reading> {
    shared(|s| {
        let mut reading = s.reading.clone()?;
        reading.toasts.retain(|t| !s.cleared.contains(&t.id));
        Some(reading)
    })
}

enum Ask {
    /// Reads them, with icons this many pixels big, and posts the message to the window if
    /// anything is different.
    Read(u32, isize, u32),
    Clear(Vec<u32>),
}

/// Has the worker do something: Windows takes a good tenth of a second over each.
fn ask(what: Ask) {
    static WORKER: OnceLock<Sender<Ask>> = OnceLock::new();
    let worker = WORKER.get_or_init(|| {
        let (send, asked) = channel::<Ask>();
        std::thread::spawn(move || {
            let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
            while let Ok(what) = asked.recv() {
                match what {
                    Ask::Read(side, hwnd, message) => read_now(side, || tell(hwnd, message)),
                    Ask::Clear(ids) => clear_now(&ids),
                }
            }
        });
        send
    });
    let _ = worker.send(what);
}

fn tell(hwnd: isize, message: u32) {
    if hwnd != 0 {
        let hwnd = HWND(hwnd as *mut _);
        let _ = unsafe { PostMessageW(Some(hwnd), message, WPARAM(0), LPARAM(0)) };
    }
}

/// Reads them again on another thread, with icons `side` pixels big, and posts `message` to
/// `hwnd` for each time there's something new.
pub fn read(side: u32, hwnd: HWND, message: u32) {
    ask(Ask::Read(side, hwnd.0 as isize, message));
}

/// Takes `ids` off Windows' list; [`latest`] is without them at once.
pub fn clear(ids: Vec<u32>) {
    shared(|s| s.cleared.extend(&ids));
    ask(Ask::Clear(ids));
}

fn clear_now(ids: &[u32]) {
    if let Ok(listener) = UserNotificationListener::Current() {
        for &id in ids {
            // One that's gone already is no trouble.
            let _ = listener.RemoveNotification(id);
        }
    }
    std::thread::sleep(SETTLES);
}

/// Windows' list as it is, None if its settings keep that from Macbar, or an error if it just
/// didn't work this time.
fn listed() -> windows::core::Result<Option<Vec<UserNotification>>> {
    let listener = UserNotificationListener::Current()?;
    if listener.GetAccessStatus()? != Access::Allowed {
        return Ok(None);
    }
    let all = listener.GetNotificationsAsync(NotificationKinds::Toast)?;
    Ok(Some(all.join()?.into_iter().collect()))
}

/// Reads the list, calling `changed` whenever there's something new in [`latest`].
fn read_now(side: u32, changed: impl Fn()) {
    // What was there stays until it works again.
    let Ok(listed) = listed() else {
        return;
    };
    let before = shared(|s| s.reading.clone());
    let known = before.clone().unwrap_or_default();
    let mut now = Reading {
        icons: known.icons,
        ..Default::default()
    };
    match listed {
        Some(all) => {
            // Only new ones are looked into: each takes Windows a hundredth of a second.
            let old: HashMap<u32, Arc<Toast>> =
                known.toasts.into_iter().map(|t| (t.id, t)).collect();
            now.toasts = all
                .iter()
                .filter_map(|one| {
                    let id = one.Id().ok()?;
                    let at = one.CreationTime().ok()?.universal_time;
                    match old.get(&id).filter(|t| t.at == at) {
                        Some(toast) => Some(toast.clone()),
                        None => Some(Arc::new(look_into(one, id, at)?)),
                    }
                })
                .collect();
            now.toasts.sort_by_key(|t| std::cmp::Reverse((t.at, t.id)));
        }
        None => now.refused = true,
    }
    // Those Windows has let go of needn't be hidden any longer.
    let here: HashSet<u32> = now.toasts.iter().map(|t| t.id).collect();
    shared(|s| s.cleared.retain(|id| here.contains(id)));
    let news = before.is_none_or(|b| b.toasts != now.toasts || b.refused != now.refused);
    let mut missing: Vec<String> = Vec::new();
    for toast in &now.toasts {
        if !now.icons.contains_key(&toast.app) && !missing.contains(&toast.app) {
            missing.push(toast.app.clone());
        }
    }
    // The words first: an icon that isn't on file takes longer.
    if news {
        shared(|s| s.reading = Some(now.clone()));
        changed();
    }
    if !missing.is_empty() {
        for app in missing {
            let icon = icon(&app, side).map(Arc::new);
            now.icons.insert(app, icon);
        }
        shared(|s| s.reading = Some(now));
        changed();
    }
}

/// `one`'s words and app; None if it's gone meanwhile.
fn look_into(one: &UserNotification, id: u32, at: i64) -> Option<Toast> {
    let visual = one.Notification().ok()?.Visual().ok()?;
    let binding = visual
        .GetBinding(h!("ToastGeneric"))
        .or_else(|_| visual.Bindings()?.GetAt(0));
    let texts = binding.and_then(|b| b.GetTextElements());
    let mut texts = texts
        .into_iter()
        .flatten()
        .filter_map(|text| Some(one_line(&text.Text().ok()?.to_string_lossy())))
        .filter(|text| !text.is_empty());
    let title = texts.next().unwrap_or_default();
    let body = one_line(&texts.collect::<Vec<_>>().join(" "));
    let app = one.AppInfo().ok();
    let name = app
        .as_ref()
        .and_then(|app| app.DisplayInfo().ok()?.DisplayName().ok());
    let key = app.as_ref().and_then(|app| app.AppUserModelId().ok());
    Some(Toast {
        id,
        app: key.map(|key| key.to_string_lossy()).unwrap_or_default(),
        name: name
            .map(|name| one_line(&name.to_string_lossy()))
            .filter(|name| !name.is_empty())
            .unwrap_or_else(|| "Windows".to_owned()),
        title,
        body,
        at,
    })
}

/// `text` without line breaks and other marks that don't show, and not too long.
fn one_line(text: &str) -> String {
    let mut line = String::new();
    for word in text.split(|c: char| c.is_whitespace() || c.is_control()) {
        if word.is_empty() {
            continue;
        }
        if !line.is_empty() {
            line.push(' ');
        }
        line.push_str(word);
        if let Some((cut, _)) = line.char_indices().nth(LONGEST) {
            line.truncate(cut);
            break;
        }
    }
    line
}

/// What opens the app with the ID `app`, as the Start menu names it. None for one that isn't
/// there: Windows' own messages, and scripts, which send theirs as PowerShell.
pub fn opens(app: &str) -> Option<String> {
    let lower = app.to_lowercase();
    let nothing = lower.is_empty()
        || lower.starts_with("windows.")
        || lower.starts_with("notifyicongenerated")
        || lower.contains("powershell")
        || lower.starts_with("{1ac14e77-02e7-4e5d-b744-2eb1ae5198b7}");
    if nothing {
        return None;
    }
    // Phone Link has an ID for each app of the phone's.
    let own = match app.split_once('!') {
        Some((family, id)) if id.starts_with("YourPhone") => format!("{family}!App"),
        _ => app.to_owned(),
    };
    Some(format!(r"shell:AppsFolder\{own}"))
}

/// The app's icon, `side` pixels big: the one Apps has on file, or made by the helper.
fn icon(app: &str, side: u32) -> Option<Pixmap> {
    let settings = r"shell:AppsFolder\windows.immersivecontrolpanel_cw5n1h2txyewy!microsoft.windows.immersivecontrolpanel";
    let source = opens(app).unwrap_or_else(|| settings.to_owned());
    crate::apps_view::kept_icon(&source, side)
        .or_else(|| crate::icon_helper::one(side, crate::icon_helper::Address::name(&source)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Data::Xml::Dom::XmlDocument;
    use windows::UI::Notifications::{ToastNotification, ToastNotificationManager};

    #[test]
    fn words_come_on_one_line_and_not_without_end() {
        assert_eq!(one_line("  two\r\n lines\u{7} "), "two lines");
        assert_eq!(one_line(""), "");
        let long = one_line(&"é".repeat(5000));
        assert_eq!(long.chars().count(), LONGEST);
        assert_eq!(one_line(&"ab ".repeat(900)).chars().count(), LONGEST);
    }

    #[test]
    fn what_isnt_an_app_isnt_opened() {
        assert_eq!(opens(""), None);
        assert_eq!(opens("Windows.SystemToast.HelloFace"), None);
        assert_eq!(opens("NotifyIconGeneratedAumid_10369782"), None);
        let script =
            r"{1AC14E77-02E7-4E5D-B744-2EB1AE5198B7}\WindowsPowerShell\v1.0\powershell.exe";
        assert_eq!(opens(script), None);
        let phone = "Microsoft.YourPhone_8wekyb3d8bbwe!YourPhoneNotifications_com.google.Gmail";
        let link = r"shell:AppsFolder\Microsoft.YourPhone_8wekyb3d8bbwe!App";
        assert_eq!(opens(phone).as_deref(), Some(link));
        let claude = r"shell:AppsFolder\Claude_pzs8sxrjxfjjc!Claude";
        assert_eq!(
            opens("Claude_pzs8sxrjxfjjc!Claude").as_deref(),
            Some(claude)
        );
    }

    /// Puts one of its own on Windows' list, without a popup or a sound, reads and clears it.
    /// Prints counts, times and apps' names only, never a word of anyone's notification.
    #[test]
    #[ignore = "reads Windows' notifications, and adds and clears one of its own"]
    fn live() {
        let time = |what: &str| {
            let start = std::time::Instant::now();
            let told = std::cell::Cell::new(0);
            read_now(40, || told.set(told.get() + 1));
            println!("{what}: {:?}, told {}", start.elapsed(), told.get());
        };
        time("first");
        time("again");
        let all = latest().unwrap();
        let mut apps: Vec<(String, usize, bool)> = Vec::new();
        for toast in &all.toasts {
            match apps.iter_mut().find(|(name, ..)| *name == toast.name) {
                Some(app) => app.1 += 1,
                None => {
                    let icon = all.icons[&toast.app].is_some();
                    apps.push((toast.name.clone(), 1, icon));
                }
            }
        }
        println!("{} from {apps:?}", all.toasts.len());
        let xml = XmlDocument::new().unwrap();
        xml.LoadXml(h!("<toast><visual><binding template='ToastGeneric'><text>Macbar test</text><text>gone in a moment</text></binding></visual><audio silent='true'/></toast>")).unwrap();
        let toast = ToastNotification::CreateToastNotification(&xml).unwrap();
        toast.SetSuppressPopup(true).unwrap();
        let app =
            h!("{1AC14E77-02E7-4E5D-B744-2EB1AE5198B7}\\WindowsPowerShell\\v1.0\\powershell.exe");
        let notifier = ToastNotificationManager::CreateToastNotifierWithId(app).unwrap();
        notifier.Show(&toast).unwrap();
        std::thread::sleep(Duration::from_millis(700));
        time("with one more");
        let own = latest().unwrap().toasts[0].clone();
        assert_eq!(
            (&*own.title, &*own.body),
            ("Macbar test", "gone in a moment")
        );
        shared(|s| s.cleared.insert(own.id));
        assert!(latest().unwrap().toasts.iter().all(|t| t.id != own.id));
        clear_now(&[own.id]);
        time("cleared");
        assert!(shared(|s| s.cleared.is_empty()), "Windows let go of it");
        assert_eq!(latest().unwrap().toasts, all.toasts);
    }
}
