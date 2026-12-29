//! Running apps taken out of the dock by dragging their icon onto the Recycle Bin or off the
//! dock. Only the icon goes: the app keeps running, and nothing is deleted. Kept in memory
//! only, so the dock shows every running app again when it next starts.

use crate::apps::App;
use crate::running::Window;

/// The apps taken out, until they close, are kept in the dock, or want the user.
#[derive(Default)]
pub struct Dismissed(Vec<App>);

/// Whether `app` can't be taken out of the dock: it's Windows asking for permission or a
/// password (`is_prompt`), which something waits for, or an app Windows won't tell the
/// program of, which could be that.
pub fn must_stay(app: &App, windows: &[Window], is_prompt: impl Fn(&Window) -> bool) -> bool {
    (app.aumid.is_none() && app.exe.is_none())
        || windows.iter().any(|w| app.owns(w) && is_prompt(w))
}

impl Dismissed {
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn add(&mut self, app: App) {
        if !self.has(&app) {
            self.0.push(app);
        }
    }

    fn has(&self, app: &App) -> bool {
        self.0.iter().any(|out| out.key() == app.key())
    }

    /// The apps running at the last look (`before`) that have closed since, which join the
    /// recent apps. One that was taken out doesn't: it would be back for having closed.
    pub fn closed<'a>(&self, before: &'a [App], running: &[App]) -> Vec<&'a App> {
        before
            .iter()
            .filter(|app| !running.iter().any(|r| r.key() == app.key()))
            .filter(|app| !self.has(app))
            .collect()
    }

    /// `running`, the running apps that aren't kept in the dock, less those taken out of it.
    /// One that has closed or is kept now is forgotten, so it shows when it's next opened; so
    /// is one that must stay, which shows again at once.
    pub fn leave_out(&mut self, running: Vec<App>, must_stay: impl Fn(&App) -> bool) -> Vec<App> {
        self.0.retain(|out| {
            let still = running.iter().find(|app| app.key() == out.key());
            still.is_some_and(|app| !must_stay(app))
        });
        running.into_iter().filter(|app| !self.has(app)).collect()
    }

    /// Forgets the apps that own any of `asking`, windows that want the user. Returns whether
    /// there were any, which are to have their icons back.
    pub fn bring_back(&mut self, asking: &[Window]) -> bool {
        let before = self.0.len();
        self.0.retain(|out| !asking.iter().any(|w| out.owns(w)));
        self.0.len() != before
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dock_list::Kept;
    use windows::Win32::Foundation::HWND;

    fn app(id: &str) -> App {
        App::from_kept(&Kept {
            name: id.into(),
            target: id.into(),
            aumid: Some(id.into()),
            exe: None,
        })
    }

    fn window(id: &str) -> Window {
        Window {
            hwnd: HWND::default(),
            aumid: Some(id.into()),
            exe: None,
            exe_name: None,
        }
    }

    fn names<'a>(apps: impl IntoIterator<Item = &'a App>) -> Vec<String> {
        apps.into_iter().map(|app| app.name.clone()).collect()
    }

    /// A dock with nothing kept in it, looking at the running apps again and again.
    #[derive(Default)]
    struct Dock {
        out: Dismissed,
        before: Vec<App>,
    }

    impl Dock {
        /// Looks with `open` running, of which `prompts` ask for permission, in the order
        /// `refresh` does. Returns the apps that join the recent ones, and those that show.
        fn look(&mut self, open: &[&str], prompts: &[&str]) -> (Vec<String>, Vec<String>) {
            let running: Vec<App> = open.iter().map(|id| app(id)).collect();
            let windows: Vec<Window> = open.iter().map(|id| window(id)).collect();
            let recent = names(self.out.closed(&self.before, &running));
            self.before = running.clone();
            let is_prompt = |w: &Window| prompts.contains(&w.aumid.as_deref().unwrap());
            let shown = self
                .out
                .leave_out(running, |app| must_stay(app, &windows, is_prompt));
            (recent, names(&shown))
        }
    }

    const NONE: [&str; 0] = [];

    #[test]
    fn a_dismissed_app_stays_out_until_it_closes_and_shows_when_opened_again() {
        let mut dock = Dock::default();
        assert_eq!(dock.look(&["a", "b"], &[]).1, ["a", "b"]);
        dock.out.add(app("a"));
        // Out of the dock at every look, whatever else opens or closes.
        assert_eq!(dock.look(&["a", "b"], &[]).1, ["b"]);
        assert_eq!(dock.look(&["c", "a"], &[]).1, ["c"]);
        // Closed: forgotten, and not one of the recent apps either.
        let (recent, shown) = dock.look(&["c"], &[]);
        assert_eq!((recent, shown), (vec![], vec!["c".to_owned()]));
        assert!(dock.out.is_empty());
        // Opened again it shows, and closing it now does make it a recent app.
        assert_eq!(dock.look(&["c", "a"], &[]).1, ["c", "a"]);
        assert_eq!(dock.look(&["c"], &[]).0, ["a"]);
    }

    #[test]
    fn an_app_that_closes_while_it_is_dragged_out_does_not_come_back_as_recent() {
        let mut dock = Dock::default();
        dock.look(&["a", "b"], &[]);
        // Let go over the bin with its window gone since the last look.
        dock.out.add(app("a"));
        assert_eq!(dock.look(&["b"], &[]).0, NONE);
        assert!(dock.out.is_empty());
        // The others join the recent apps as ever.
        assert_eq!(dock.look(&[], &[]).0, ["b"]);
    }

    #[test]
    fn a_recent_app_taken_out_shows_when_opened() {
        let mut dock = Dock::default();
        dock.look(&["b"], &[]);
        dock.out.add(app("a"));
        assert_eq!(dock.look(&["b"], &[]).1, ["b"]);
        assert_eq!(dock.look(&["b", "a"], &[]).1, ["b", "a"]);
    }

    #[test]
    fn a_dismissed_app_kept_in_the_dock_is_forgotten() {
        let mut dock = Dock::default();
        dock.look(&["a"], &[]);
        dock.out.add(app("a"));
        dock.look(&["a"], &[]);
        // Kept, it isn't among the apps that are only running; let go of again, it shows.
        dock.look(&[], &[]);
        assert_eq!(dock.look(&["a"], &[]).1, ["a"]);
    }

    #[test]
    fn a_dismissed_app_whose_window_wants_the_user_comes_back() {
        let mut dock = Dock::default();
        dock.look(&["a", "b"], &[]);
        dock.out.add(app("a"));
        dock.out.add(app("b"));
        assert_eq!(dock.look(&["a", "b"], &[]).1, NONE);
        // Another app's window brings nothing back.
        assert!(!dock.out.bring_back(&[window("c")]));
        assert_eq!(dock.look(&["a", "b"], &[]).1, NONE);
        // Its own does, even one that belongs to another app's.
        assert!(dock.out.bring_back(&[window("b"), window("c")]));
        assert_eq!(dock.look(&["a", "b"], &[]).1, ["b"]);
        assert!(!dock.out.bring_back(&[window("b")]));
    }

    #[test]
    fn a_window_known_only_by_its_program_brings_its_app_back() {
        let program = r"c:\setup\setup.exe".to_owned();
        let mut setup = app("setup");
        setup.exe = Some(program.clone());
        let mut out = Dismissed::default();
        out.add(setup);
        let asking = Window {
            hwnd: HWND::default(),
            aumid: None,
            exe: Some(program),
            exe_name: Some("setup.exe".into()),
        };
        assert!(out.bring_back(&[asking]));
        assert!(out.is_empty());
    }

    #[test]
    fn a_permission_prompt_cannot_be_kept_out() {
        let mut dock = Dock::default();
        dock.look(&["a", "consent"], &["consent"]);
        // It shows at the very next look, though it was taken out.
        dock.out.add(app("consent"));
        assert_eq!(
            dock.look(&["a", "consent"], &["consent"]).1,
            ["a", "consent"]
        );
        // An app taken out before it asked comes back when it does.
        dock.out.add(app("a"));
        assert_eq!(dock.look(&["a"], &[]).1, NONE);
        assert_eq!(dock.look(&["a"], &["a"]).1, ["a"]);
        assert_eq!(dock.look(&["a"], &[]).1, ["a"]);
    }

    #[test]
    fn an_app_windows_will_not_name_must_stay() {
        let mut unnamed = app("");
        unnamed.aumid = None;
        assert!(must_stay(&unnamed, &[], |_| false));
        assert!(!must_stay(&app("a"), &[window("a")], |_| false));
        // Only its own windows count.
        assert!(!must_stay(&app("a"), &[window("b")], |_| true));
        assert!(must_stay(&app("a"), &[window("a")], |_| true));
        let mut out = Dismissed::default();
        out.add(unnamed.clone());
        let shown = out.leave_out(vec![unnamed], |app| must_stay(app, &[], |_| false));
        assert_eq!(shown.len(), 1);
    }
}
