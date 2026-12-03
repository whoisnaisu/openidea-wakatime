//! WakaTime for OpenIDEA: sends the files you open, focus, edit and save to
//! WakaTime through wakatime-cli, as WakaTime's plugins for other editors do,
//! and shows today's coding time in the status bar.
//!
//! wakatime-cli reads the API key (and a Wakapi or self-hosted `api_url`) from
//! its config file (`~/.wakatime.cfg`, or `~/.config/wakatime/wakatime.cfg`,
//! where newer versions create it), keeps heartbeats while offline, and detects the project,
//! language and branch itself. This plugin decides which events become
//! heartbeats and starts the CLI without waiting for it.

pub mod cli;
pub mod heartbeat;
pub mod status;

use std::collections::HashMap;
use std::time::{SystemTime, UNIX_EPOCH};

use cli::{Finished, HostRunner, JobId, Runner};
use heartbeat::Heartbeat;
use openidea_plugin::host::{self, storage};
use openidea_plugin::{
    Context, Error, Event, EventKind, Invocation, NotificationAction, NotificationLevel, Plugin, register_plugin,
};
use status::Status;

// Storage keys.
const LAST: &str = "last";
const PENDING: &str = "pending";
const TODAY_TEXT: &str = "today-text";
const TODAY_AT: &str = "today-at";
const PAUSED: &str = "paused";
const NOTIFIED_AT: &str = "notified-at";

const OUTPUT: &str = "WakaTime";
const DEFAULT_DASHBOARD: &str = "https://wakatime.com/dashboard";
/// Today's total is asked for at most this often (seconds)…
const TODAY_EVERY: f64 = 300.0;
/// …or this soon after heartbeats were sent.
const TODAY_AFTER_SEND: f64 = 60.0;
/// The "can't run wakatime-cli" notification repeats at most this often (seconds).
const NOTIFY_EVERY: f64 = 6.0 * 3600.0;
/// Heartbeat runs at a time; the host allows 8 programs, so some stay free.
const HEARTBEAT_RUNS: usize = 5;
/// How long a call waits for a quick answer, such as today's total (ms).
const QUICK_WAIT_MS: u32 = 1500;
/// How long a command waits for the API key to be saved (ms).
const CONFIG_WAIT_MS: u32 = 3000;
/// How long `deactivate` waits for each heartbeat run still going (ms).
const DEACTIVATE_WAIT_MS: u32 = 400;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Job {
    Heartbeats,
    Today,
    ConfigWrite,
}

pub struct WakaTime {
    runner: Box<dyn Runner>,
    /// What each run still going is for.
    jobs: HashMap<JobId, Job>,
    /// The `--plugin` text, from the versions `activate` receives.
    plugin: String,
    status: Status,
    /// Heartbeats were sent since today's total was last asked for.
    sent_since_today: bool,
}

impl Default for WakaTime {
    fn default() -> Self {
        Self::with_runner(Box::new(HostRunner::default()))
    }
}

fn now() -> f64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs_f64()).unwrap_or(0.0)
}

fn stored(key: &str) -> Option<String> {
    storage::get(key).ok().flatten()
}

fn stored_time(key: &str) -> f64 {
    stored(key).and_then(|v| v.parse().ok()).unwrap_or(0.0)
}

fn first_line(text: &str) -> Option<String> {
    text.lines().map(str::trim).find(|l| !l.is_empty()).map(|l| l.chars().take(200).collect())
}

fn paused() -> bool {
    stored(PAUSED).is_some()
}

/// The invoking window's project root, else the first open project's: where
/// a run not tied to one file starts.
fn some_root(ctx: &Invocation) -> Option<String> {
    ctx.project()
        .and_then(|p| p.root().ok())
        .or_else(|| host::projects().ok()?.first()?.root().ok())
}

impl WakaTime {
    pub fn with_runner(runner: Box<dyn Runner>) -> Self {
        Self {
            runner,
            jobs: HashMap::new(),
            plugin: heartbeat::plugin_text("1", "0.0.0"),
            status: Status::Today(None),
            sent_since_today: false,
        }
    }

    fn log(&self, line: &str) {
        let _ = host::output_append(OUTPUT, &format!("{line}\n"));
    }

    fn show(&self) {
        let visible = host::setting_bool("statusBar").unwrap_or(true);
        let paused = paused();
        let shown = if paused { Status::Paused } else { self.status.clone() };
        status::show(&shown, paused, visible);
    }

    /// Takes in the runs that ended.
    fn collect(&mut self) {
        for finished in self.runner.reap() {
            self.finished(finished);
        }
    }

    /// What an ended run means for the status bar.
    fn finished(&mut self, f: Finished) {
        let job = self.jobs.remove(&f.id);
        let why = || first_line(&f.stderr).or_else(|| first_line(&f.stdout)).unwrap_or_else(|| format!("exit code {}", f.status));
        match (job, f.status) {
            // Not started by this instance: nothing to say about it.
            (None, _) => {}
            (Some(Job::Today), cli::EXIT_OK) => {
                let total = heartbeat::today_text(&f.stdout);
                let _ = storage::set(TODAY_TEXT, &total);
                self.status = Status::Today(Some(total));
            }
            (Some(Job::Heartbeats), cli::EXIT_OK) => {
                self.sent_since_today = true;
                if !matches!(self.status, Status::Today(_)) {
                    self.status = Status::Today(stored(TODAY_TEXT));
                }
            }
            // The command that started it reads the answer itself.
            (Some(Job::ConfigWrite), _) => {}
            (_, cli::EXIT_AUTH) => {
                self.log(&format!("wakatime-cli: no API key, or WakaTime refused it ({})", why()));
                self.status = Status::InvalidKey;
            }
            (Some(Job::Heartbeats), cli::EXIT_API | cli::EXIT_BACKOFF) => {
                self.log(&format!("wakatime-cli queued heartbeats to send later ({})", why()));
                self.status = Status::Offline;
            }
            // Keep the last total while WakaTime can't be reached.
            (Some(Job::Today), cli::EXIT_API | cli::EXIT_BACKOFF) => {}
            (_, code) => {
                let why = why();
                self.log(&format!("wakatime-cli exited with {code}: {why}"));
                self.status = Status::Failed(why);
            }
        }
    }

    /// A start that failed: the status bar says why, and a missing permission
    /// gets a notification with a button to the plugin's permissions.
    fn start_failed(&mut self, e: &Error) {
        self.log(&format!("OpenIDEA did not start wakatime-cli: {e}"));
        self.status = status::start_problem(e);
        let t = now();
        if matches!(self.status, Status::NeedsPermission(_)) && (t - stored_time(NOTIFIED_AT)).abs() >= NOTIFY_EVERY {
            let _ = storage::set(NOTIFIED_AT, &t.to_string());
            let _ = host::notify_with_actions(
                NotificationLevel::Warning,
                "WakaTime can't run wakatime-cli",
                "OpenIDEA did not start wakatime-cli, so your coding time is not being sent. Allow it, or choose the wakatime-cli file, in the plugin's permissions. Heartbeats wait until then.",
                &[NotificationAction::new("Open Plugin Permissions", "open-permissions")],
            );
        }
    }

    /// Sends `new` heartbeats with any still waiting: the newest as the main
    /// heartbeat, the older ones on stdin. What can't start waits in storage.
    fn send(&mut self, new: Vec<Heartbeat>, fallback_root: Option<&str>) {
        let mut queue = stored(PENDING).map(|s| heartbeat::decode_heartbeats(&s)).unwrap_or_default();
        queue.extend(new);
        let Some(main) = queue.last().cloned() else { return };
        let running = self.jobs.values().filter(|j| **j == Job::Heartbeats).count();
        if running >= HEARTBEAT_RUNS {
            self.keep(queue);
            return;
        }
        let extras = &queue[..queue.len() - 1];
        let folder = host::project_of(&main.entity).and_then(|p| p.root().ok());
        let verbose = host::setting_bool("verbose").unwrap_or(false);
        let args = heartbeat::cli_args(&main, &self.plugin, folder.as_deref(), !extras.is_empty(), verbose);
        let stdin = (!extras.is_empty()).then(|| heartbeat::encode_heartbeats(extras));
        match self.runner.start(&args, stdin.as_deref(), folder.as_deref().or(fallback_root)) {
            Ok(id) => {
                self.jobs.insert(id, Job::Heartbeats);
                let _ = storage::delete(PENDING);
            }
            Err(e) => {
                self.keep(queue);
                self.start_failed(&e);
            }
        }
    }

    fn keep(&self, queue: Vec<Heartbeat>) {
        let _ = storage::set(PENDING, &heartbeat::encode_heartbeats(&heartbeat::cap(queue)));
    }

    /// Asks wakatime-cli for today's total when it is due (or `force`d), and
    /// waits briefly for the answer; a slower one is read on a later call.
    fn refresh_today(&mut self, force: bool, root: Option<&str>) {
        if self.jobs.values().any(|j| *j == Job::Today) {
            return;
        }
        let t = now();
        let every = if self.sent_since_today { TODAY_AFTER_SEND } else { TODAY_EVERY };
        if !force && (t - stored_time(TODAY_AT)).abs() < every {
            return;
        }
        self.sent_since_today = false;
        let _ = storage::set(TODAY_AT, &t.to_string());
        let args: Vec<String> =
            ["--today", "--today-hide-categories", "true", "--plugin", self.plugin.as_str()].map(str::to_owned).into();
        match self.runner.start(&args, None, root) {
            Ok(id) => {
                self.jobs.insert(id, Job::Today);
                if let Some(f) = self.runner.wait_for(id, QUICK_WAIT_MS) {
                    self.finished(f);
                }
            }
            Err(e) => self.start_failed(&e),
        }
    }

    fn set_api_key(&mut self, root: Option<&str>) -> Result<Option<String>, Error> {
        let Some(answer) = host::input("WakaTime API key (from https://wakatime.com/api-key)", None)? else {
            return Ok(None);
        };
        let key = answer.trim();
        if key.is_empty() || key.chars().any(|c| c.is_whitespace() || c.is_control()) {
            return Err(Error::Invalid("that is not an API key".into()));
        }
        let args = ["--config-write".to_owned(), format!("api_key={key}")];
        let id = match self.runner.start(&args, None, root) {
            Ok(id) => id,
            Err(e) => {
                self.start_failed(&e);
                return Err(e);
            }
        };
        self.jobs.insert(id, Job::ConfigWrite);
        let Some(f) = self.runner.wait_for(id, CONFIG_WAIT_MS) else {
            return Ok(Some("Saving the WakaTime API key…".into()));
        };
        self.jobs.remove(&id);
        if f.status != cli::EXIT_OK {
            // Never log the key: only what wakatime-cli printed.
            let why = first_line(&f.stderr).unwrap_or_else(|| format!("exit code {}", f.status));
            self.log(&format!("wakatime-cli could not save the API key: {why}"));
            return Err(Error::Failed(format!("wakatime-cli could not save the API key: {why}")));
        }
        self.status = Status::Today(stored(TODAY_TEXT));
        self.refresh_today(true, root);
        Ok(Some("WakaTime API key saved in wakatime-cli's config file.".into()))
    }
}

impl Plugin for WakaTime {
    fn activate(&mut self, ctx: &Context) -> Result<(), Error> {
        self.plugin = heartbeat::plugin_text(&ctx.api_version, &ctx.plugin_version);
        for kind in [
            EventKind::FileOpened,
            EventKind::FileSaved,
            EventKind::EditorFocused,
            EventKind::CaretMoved,
            EventKind::SettingsChanged,
        ] {
            host::subscribe(kind)?;
        }
        self.status = Status::Today(stored(TODAY_TEXT));
        self.show();
        Ok(())
    }

    fn deactivate(&mut self) {
        // Dropping a run's handle kills it: give heartbeats a moment to go out.
        let ids: Vec<JobId> = self.jobs.iter().filter(|(_, j)| **j == Job::Heartbeats).map(|(id, _)| *id).collect();
        for id in ids {
            let _ = self.runner.wait_for(id, DEACTIVATE_WAIT_MS);
        }
    }

    fn run_command(&mut self, id: &str, ctx: &Invocation, _arg: Option<&str>) -> Result<Option<String>, Error> {
        self.collect();
        let root = some_root(ctx);
        let result = match id {
            "set-api-key" => self.set_api_key(root.as_deref()),
            "open-dashboard" => {
                let url = host::setting_string("dashboardUrl")
                    .map(|u| u.trim().to_owned())
                    .filter(|u| !u.is_empty())
                    .unwrap_or_else(|| DEFAULT_DASHBOARD.to_owned());
                host::open_url(&url).map(|()| None)
            }
            "refresh-today" => {
                self.refresh_today(true, root.as_deref());
                Ok(None)
            }
            "show-log" => host::output_reveal(OUTPUT).map(|()| None),
            "toggle" => {
                if paused() {
                    storage::delete(PAUSED)?;
                    Ok(Some("WakaTime tracking resumed.".into()))
                } else {
                    storage::set(PAUSED, "1")?;
                    Ok(Some("WakaTime tracking paused: nothing is sent until you resume it.".into()))
                }
            }
            "open-permissions" => host::open_permissions().map(|()| None),
            _ => Err(Error::NotFound(format!("command {id}"))),
        };
        self.show();
        result
    }

    fn handle_events(&mut self, events: &[Event], ctx: &Invocation) {
        self.collect();
        if !paused() {
            let root = some_root(ctx);
            let mut last = stored(LAST).and_then(|s| heartbeat::decode_last(&s));
            let before = last.clone();
            let beats = heartbeat::select(events, now(), &mut last);
            if last != before
                && let Some(l) = &last
            {
                let _ = storage::set(LAST, &heartbeat::encode_last(l));
            }
            // A scheduled wakeup retries heartbeats that could not start before.
            if !beats.is_empty() || (events.contains(&Event::Scheduled) && stored(PENDING).is_some()) {
                self.send(beats, root.as_deref());
            }
            self.refresh_today(false, root.as_deref());
        }
        self.show();
    }
}

register_plugin!(WakaTime);

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::rc::Rc;

    use openidea_plugin::mock::MockHost;

    use super::*;

    const A: &str = "/project/src/a.rs";
    const B: &str = "/project/src/b.rs";

    type Answer = Box<dyn Fn(&[String]) -> Option<(i32, String)>>;

    /// A started run: its arguments, stdin and project root.
    #[derive(Clone, Debug)]
    struct Started {
        args: Vec<String>,
        stdin: Option<String>,
        root: Option<String>,
    }

    #[derive(Default)]
    struct FakeState {
        started: Vec<Started>,
        ended: Vec<Finished>,
        next: JobId,
        /// Every start fails with this while set.
        fail: Option<Error>,
        /// Ends a run at once with (exit code, stdout); `None` keeps it running.
        answer: Option<Answer>,
    }

    #[derive(Clone, Default)]
    struct Fake(Rc<RefCell<FakeState>>);

    impl Fake {
        fn started(&self) -> Vec<Started> {
            self.0.borrow().started.clone()
        }
        fn heartbeat_runs(&self) -> Vec<Started> {
            self.started().into_iter().filter(|s| s.args.first().map(String::as_str) == Some("--entity")).collect()
        }
        fn today_runs(&self) -> usize {
            self.started().iter().filter(|s| s.args.first().map(String::as_str) == Some("--today")).count()
        }
        fn fail(&self, e: Option<Error>) {
            self.0.borrow_mut().fail = e;
        }
        fn answer(&self, f: impl Fn(&[String]) -> Option<(i32, String)> + 'static) {
            self.0.borrow_mut().answer = Some(Box::new(f));
        }
    }

    impl Runner for Fake {
        fn start(&mut self, args: &[String], stdin: Option<&str>, root: Option<&str>) -> Result<JobId, Error> {
            let mut s = self.0.borrow_mut();
            if let Some(e) = s.fail.clone() {
                return Err(e);
            }
            s.next += 1;
            let id = s.next;
            s.started.push(Started { args: args.to_vec(), stdin: stdin.map(Into::into), root: root.map(Into::into) });
            let answer = s.answer.as_ref().and_then(|f| f(args));
            if let Some((status, stdout)) = answer {
                s.ended.push(Finished { id, status, stdout, stderr: String::new() });
            }
            Ok(id)
        }
        fn reap(&mut self) -> Vec<Finished> {
            std::mem::take(&mut self.0.borrow_mut().ended)
        }
        fn wait_for(&mut self, id: JobId, _timeout_ms: u32) -> Option<Finished> {
            let mut s = self.0.borrow_mut();
            let i = s.ended.iter().position(|f| f.id == id)?;
            Some(s.ended.remove(i))
        }
    }

    /// Every run succeeds; `--today` prints `total`.
    fn all_ok(fake: &Fake, total: &'static str) {
        fake.answer(move |args| {
            Some((0, if args.first().map(String::as_str) == Some("--today") { total.into() } else { String::new() }))
        });
    }

    fn plugin(host: &MockHost, fake: &Fake) -> WakaTime {
        let mut p = WakaTime::with_runner(Box::new(fake.clone()));
        p.activate(&host.context("whoisnaisu.wakatime")).unwrap();
        p
    }

    fn caret(path: &str, line: u32, col: u32) -> Event {
        Event::Other {
            kind: "caret-moved".into(),
            data: format!(r#"{{"path":"{path}","line":{line},"col":{col},"settled":true}}"#),
        }
    }

    fn status_text(host: &MockHost) -> String {
        host.status_items()[status::ITEM].text.clone()
    }

    fn has(args: &[String], flag: &str) -> bool {
        args.iter().any(|a| a == flag)
    }

    fn value<'a>(args: &'a [String], flag: &str) -> Option<&'a str> {
        args.iter().position(|a| a == flag).and_then(|i| args.get(i + 1)).map(String::as_str)
    }

    #[test]
    fn activate_subscribes_and_shows_the_last_total() {
        let host = MockHost::install();
        storage::set(TODAY_TEXT, "2 hrs 5 mins").unwrap();
        let fake = Fake::default();
        plugin(&host, &fake);
        let subs = host.subscriptions();
        for kind in [EventKind::FileOpened, EventKind::FileSaved, EventKind::EditorFocused, EventKind::CaretMoved] {
            assert!(subs.contains(&kind), "{kind:?}");
        }
        assert_eq!(status_text(&host), "WakaTime: 2 hrs 5 mins");
        assert!(fake.started().is_empty(), "activating sends nothing");
    }

    #[test]
    fn a_focused_file_starts_wakatime_cli_in_its_project() {
        let host = MockHost::install();
        let fake = Fake::default();
        let mut p = plugin(&host, &fake);
        p.handle_events(&[Event::EditorFocused(Some(A.into()))], &host.invocation());
        let runs = fake.heartbeat_runs();
        assert_eq!(runs.len(), 1);
        let args = &runs[0].args;
        assert_eq!(value(args, "--entity"), Some(A));
        assert_eq!(value(args, "--project-folder"), Some("/project"));
        let expected = format!("openidea/{} openidea-wakatime/0.0.0", openidea_plugin::API_VERSION);
        assert_eq!(value(args, "--plugin"), Some(expected.as_str()));
        assert!(!has(args, "--write") && !has(args, "--extra-heartbeats") && !has(args, "--verbose"));
        assert_eq!(runs[0].root.as_deref(), Some("/project"));
        assert_eq!(runs[0].stdin, None);
        assert!(host.storage()[LAST].contains(A));
    }

    #[test]
    fn typing_in_the_same_file_sends_once_and_a_save_sends_a_write() {
        let host = MockHost::install();
        let fake = Fake::default();
        let mut p = plugin(&host, &fake);
        p.handle_events(&[caret(A, 0, 0)], &host.invocation());
        p.handle_events(&[caret(A, 1, 0), caret(A, 2, 3)], &host.invocation());
        assert_eq!(fake.heartbeat_runs().len(), 1, "within two minutes");
        p.handle_events(&[Event::FileSaved(A.into())], &host.invocation());
        let runs = fake.heartbeat_runs();
        assert_eq!(runs.len(), 2);
        assert!(has(&runs[1].args, "--write"));
        p.handle_events(&[caret(B, 4, 2)], &host.invocation());
        let runs = fake.heartbeat_runs();
        assert_eq!(value(&runs[2].args, "--entity"), Some(B));
        assert_eq!((value(&runs[2].args, "--lineno"), value(&runs[2].args, "--cursorpos")), (Some("5"), Some("3")));
    }

    #[test]
    fn the_rule_holds_across_an_idle_reclaim() {
        let host = MockHost::install();
        let fake = Fake::default();
        plugin(&host, &fake).handle_events(&[caret(A, 0, 0)], &host.invocation());
        // A new instance, as after the host reclaimed the idle one.
        plugin(&host, &fake).handle_events(&[caret(A, 1, 0)], &host.invocation());
        assert_eq!(fake.heartbeat_runs().len(), 1);
        // Two minutes later (the stored time moved back), the same file sends again.
        storage::set(LAST, &heartbeat::encode_last(&heartbeat::Last { entity: A.into(), time: now() - 121.0 })).unwrap();
        plugin(&host, &fake).handle_events(&[caret(A, 2, 0)], &host.invocation());
        assert_eq!(fake.heartbeat_runs().len(), 2);
    }

    #[test]
    fn a_missing_permission_queues_heartbeats_and_says_so_once() {
        let host = MockHost::install();
        let fake = Fake::default();
        let mut p = plugin(&host, &fake);
        fake.fail(Some(Error::Denied("process:wakatime-cli".into())));
        p.handle_events(&[Event::EditorFocused(Some(A.into()))], &host.invocation());
        p.handle_events(&[Event::FileSaved(A.into())], &host.invocation());
        assert_eq!(status_text(&host), "WakaTime: needs permission");
        let notes = host.notifications_with_actions();
        assert_eq!(notes.len(), 1, "one notification, not one per failure");
        assert_eq!(notes[0].actions[0].command, "open-permissions");
        assert!(matches!(
            &host.status_menu(status::ITEM)[0],
            openidea_plugin::StatusMenuEntry::Action { command, .. } if command == "open-permissions"
        ));
        assert_eq!(heartbeat::decode_heartbeats(&host.storage()[PENDING]).len(), 2);

        // Allowed again: the next activity carries the waiting heartbeats on stdin.
        fake.fail(None);
        p.handle_events(&[Event::FileOpened(B.into())], &host.invocation());
        let runs = fake.heartbeat_runs();
        assert_eq!(runs.len(), 1);
        assert_eq!(value(&runs[0].args, "--entity"), Some(B));
        assert!(has(&runs[0].args, "--extra-heartbeats"));
        let extras = heartbeat::decode_heartbeats(runs[0].stdin.as_deref().unwrap());
        assert_eq!(extras.iter().map(|h| (h.entity.as_str(), h.is_write)).collect::<Vec<_>>(), [(A, false), (A, true)]);
        assert!(!host.storage().contains_key(PENDING));
        assert_eq!(host.notifications_with_actions().len(), 1);
    }

    #[test]
    fn a_scheduled_wakeup_retries_waiting_heartbeats() {
        let host = MockHost::install();
        let fake = Fake::default();
        let mut p = plugin(&host, &fake);
        fake.fail(Some(Error::Denied("process:wakatime-cli".into())));
        p.handle_events(&[Event::EditorFocused(Some(A.into()))], &host.invocation());
        fake.fail(None);
        p.handle_events(&[Event::Scheduled], &host.invocation());
        let runs = fake.heartbeat_runs();
        assert_eq!(runs.len(), 1);
        assert_eq!(value(&runs[0].args, "--entity"), Some(A));
        assert!(!has(&runs[0].args, "--extra-heartbeats"), "the only waiting heartbeat is the main one");
    }

    #[test]
    fn an_untrusted_project_is_named_without_a_notification() {
        let host = MockHost::install();
        let fake = Fake::default();
        let mut p = plugin(&host, &fake);
        fake.fail(Some(Error::Denied("trusted project required".into())));
        p.handle_events(&[Event::EditorFocused(Some(A.into()))], &host.invocation());
        assert_eq!(status_text(&host), "WakaTime: project not trusted");
        assert!(host.notifications_with_actions().is_empty());
    }

    #[test]
    fn exit_codes_reach_the_status_bar() {
        let host = MockHost::install();
        let fake = Fake::default();
        let mut p = plugin(&host, &fake);
        fake.answer(|args| (args[0] == "--entity").then(|| (cli::EXIT_AUTH, String::new())));
        p.handle_events(&[Event::EditorFocused(Some(A.into()))], &host.invocation());
        p.handle_events(&[], &host.invocation());
        assert_eq!(status_text(&host), "WakaTime: invalid API key");

        fake.answer(|args| (args[0] == "--entity").then(|| (cli::EXIT_API, String::new())));
        p.handle_events(&[Event::FileSaved(A.into())], &host.invocation());
        p.handle_events(&[], &host.invocation());
        assert_eq!(status_text(&host), "WakaTime: offline, queued");
        assert!(host.output()[OUTPUT].contains("queued"));

        fake.answer(|args| (args[0] == "--entity").then(|| (1, String::new())));
        p.handle_events(&[Event::FileSaved(A.into())], &host.invocation());
        p.handle_events(&[], &host.invocation());
        assert_eq!(status_text(&host), "WakaTime: error");
        assert!(host.output()[OUTPUT].contains("exited with 1"));
    }

    #[test]
    fn todays_total_is_shown_cached_and_not_asked_for_too_often() {
        let host = MockHost::install();
        let fake = Fake::default();
        all_ok(&fake, "1 hr 5 mins\n");
        let mut p = plugin(&host, &fake);
        p.handle_events(&[Event::EditorFocused(Some(A.into()))], &host.invocation());
        assert_eq!(status_text(&host), "WakaTime: 1 hr 5 mins");
        assert_eq!(host.storage()[TODAY_TEXT], "1 hr 5 mins");
        assert_eq!(fake.today_runs(), 1);
        p.handle_events(&[Event::FileSaved(A.into())], &host.invocation());
        p.handle_events(&[caret(B, 0, 0)], &host.invocation());
        assert_eq!(fake.today_runs(), 1, "at most once a minute after sending");
        p.run_command("refresh-today", &host.invocation(), None).unwrap();
        assert_eq!(fake.today_runs(), 2, "the command always asks");
    }

    #[test]
    fn set_api_key_writes_the_config_and_refreshes() {
        let host = MockHost::install();
        let fake = Fake::default();
        all_ok(&fake, "3 mins");
        let mut p = plugin(&host, &fake);
        host.answer_next_prompt(Some(&["  waka_AAAAAAAA  "]));
        let message = p.run_command("set-api-key", &host.invocation(), None).unwrap();
        assert_eq!(message.as_deref(), Some("WakaTime API key saved in wakatime-cli's config file."));
        assert_eq!(fake.started()[0].args, ["--config-write", "api_key=waka_AAAAAAAA"]);
        assert_eq!(status_text(&host), "WakaTime: 3 mins");
        assert!(!host.output().get(OUTPUT).is_some_and(|log| log.contains("waka_")), "the key is never logged");
    }

    #[test]
    fn set_api_key_dismissed_or_blank_runs_nothing() {
        let host = MockHost::install();
        let fake = Fake::default();
        let mut p = plugin(&host, &fake);
        host.answer_next_prompt(None);
        assert_eq!(p.run_command("set-api-key", &host.invocation(), None), Ok(None));
        host.answer_next_prompt(Some(&["   "]));
        assert!(matches!(p.run_command("set-api-key", &host.invocation(), None), Err(Error::Invalid(_))));
        assert!(fake.started().is_empty());
    }

    #[test]
    fn a_failed_config_write_is_an_error_without_the_key() {
        let host = MockHost::install();
        let fake = Fake::default();
        fake.answer(|_| Some((111, String::new())));
        let mut p = plugin(&host, &fake);
        host.answer_next_prompt(Some(&["waka_AAAAAAAA"]));
        let err = p.run_command("set-api-key", &host.invocation(), None).unwrap_err();
        assert!(matches!(&err, Error::Failed(m) if m.contains("exit code 111") && !m.contains("waka_")));
    }

    #[test]
    fn pausing_stops_heartbeats_until_resumed() {
        let host = MockHost::install();
        let fake = Fake::default();
        let mut p = plugin(&host, &fake);
        p.run_command("toggle", &host.invocation(), None).unwrap();
        p.handle_events(&[Event::EditorFocused(Some(A.into()))], &host.invocation());
        assert!(fake.started().is_empty());
        assert_eq!(status_text(&host), "WakaTime: paused");
        let resumed = p.run_command("toggle", &host.invocation(), None).unwrap();
        assert_eq!(resumed.as_deref(), Some("WakaTime tracking resumed."));
        p.handle_events(&[Event::EditorFocused(Some(A.into()))], &host.invocation());
        assert_eq!(fake.heartbeat_runs().len(), 1);
    }

    #[test]
    fn settings_hide_the_item_and_turn_on_verbose() {
        let host = MockHost::install();
        let fake = Fake::default();
        let mut p = plugin(&host, &fake);
        host.set_setting("statusBar", "false");
        host.set_setting("verbose", "true");
        p.handle_events(&[Event::EditorFocused(Some(A.into()))], &host.invocation());
        assert!(!host.status_items().contains_key(status::ITEM));
        assert!(has(&fake.heartbeat_runs()[0].args, "--verbose"));
    }

    #[test]
    fn the_dashboard_opens_the_configured_url() {
        let host = MockHost::install();
        let fake = Fake::default();
        let mut p = plugin(&host, &fake);
        p.run_command("open-dashboard", &host.invocation(), None).unwrap();
        host.set_setting("dashboardUrl", r#""https://wakapi.example.com/summary""#);
        p.run_command("open-dashboard", &host.invocation(), None).unwrap();
        assert_eq!(host.opened_urls(), [DEFAULT_DASHBOARD, "https://wakapi.example.com/summary"]);
    }

    #[test]
    fn open_permissions_and_unknown_commands() {
        let host = MockHost::install();
        let fake = Fake::default();
        let mut p = plugin(&host, &fake);
        p.run_command("open-permissions", &host.invocation(), None).unwrap();
        assert_eq!(host.opened_permissions(), 1);
        assert!(matches!(p.run_command("nope", &host.invocation(), None), Err(Error::NotFound(_))));
    }

    #[test]
    fn too_many_runs_wait_in_the_queue() {
        let host = MockHost::install();
        let fake = Fake::default();
        let mut p = plugin(&host, &fake);
        // Runs that never end: each new file starts one, up to the limit.
        for i in 0..HEARTBEAT_RUNS + 2 {
            p.handle_events(&[Event::FileOpened(format!("/project/src/f{i}.rs"))], &host.invocation());
        }
        assert_eq!(fake.heartbeat_runs().len(), HEARTBEAT_RUNS);
        assert_eq!(heartbeat::decode_heartbeats(&host.storage()[PENDING]).len(), 2);
    }
}
