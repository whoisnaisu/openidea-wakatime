//! Which editor events WakaTime counts, the rule that drops repeats, and the
//! wakatime-cli arguments for a heartbeat. Pure: no host calls, so all of it
//! is tested without the IDE.
//!
//! The rule is WakaTime's own for every editor plugin
//! (<https://wakatime.com/help/creating-plugin>): a save always sends; other
//! activity sends when the file changed since the last heartbeat or two
//! minutes have passed.

use openidea_plugin::Event;
use serde_json::{Value, json};

/// Activity on the same file sends nothing new for this many seconds, unless
/// the file was saved.
pub const RESEND_AFTER_SECS: f64 = 120.0;

/// At most this many unsent heartbeats are kept; the oldest go first.
pub const PENDING_MAX: usize = 500;

#[derive(Clone, Debug, PartialEq)]
pub struct Heartbeat {
    /// Absolute path of the file.
    pub entity: String,
    /// Unix time in seconds.
    pub time: f64,
    /// The file was saved.
    pub is_write: bool,
    /// 1-based line of the caret, when known.
    pub lineno: Option<u32>,
    /// 1-based column of the caret, when known.
    pub cursorpos: Option<u32>,
}

/// The file and time of the last heartbeat sent or queued.
#[derive(Clone, Debug, PartialEq)]
pub struct Last {
    pub entity: String,
    pub time: f64,
}

/// Activity on a file, read from one editor event.
#[derive(Clone, Debug, PartialEq)]
pub struct Activity {
    pub path: String,
    pub is_write: bool,
    /// 0-based line and column, from `caret-moved`.
    pub position: Option<(u32, u32)>,
}

/// `C:\…`, `C:/…`, `\\server\…` or `/…`: a file on disk, not a virtual document.
pub fn is_absolute(path: &str) -> bool {
    let b = path.as_bytes();
    path.starts_with('/')
        || path.starts_with("\\\\")
        || (b.len() > 2 && b[0].is_ascii_alphabetic() && b[1] == b':' && (b[2] == b'\\' || b[2] == b'/'))
}

/// The activity an event stands for: opening or focusing a file, moving the
/// caret in it (typing moves it too), or saving it.
pub fn activity(event: &Event) -> Option<Activity> {
    let (path, is_write, position) = match event {
        Event::FileOpened(path) | Event::EditorFocused(Some(path)) => (path.clone(), false, None),
        Event::FileSaved(path) => (path.clone(), true, None),
        Event::Other { kind, data } if kind == "caret-moved" => {
            let v: Value = serde_json::from_str(data).ok()?;
            let path = v.get("path")?.as_str()?.to_owned();
            let number = |key: &str| v.get(key).and_then(Value::as_u64).and_then(|n| u32::try_from(n).ok());
            (path, false, number("line").zip(number("col")))
        }
        _ => return None,
    };
    is_absolute(&path).then_some(Activity { path, is_write, position })
}

/// The heartbeats a batch of events sends at `now`, oldest first. Applies the
/// resend rule against `last` and moves `last` forward.
pub fn select(events: &[Event], now: f64, last: &mut Option<Last>) -> Vec<Heartbeat> {
    let mut out = Vec::new();
    for a in events.iter().filter_map(activity) {
        let due = match last {
            None => true,
            // `abs`: a clock set back does not silence the same file for hours.
            Some(l) => a.is_write || a.path != l.entity || (now - l.time).abs() >= RESEND_AFTER_SECS,
        };
        if due {
            *last = Some(Last { entity: a.path.clone(), time: now });
            out.push(Heartbeat {
                entity: a.path,
                time: now,
                is_write: a.is_write,
                lineno: a.position.map(|(line, _)| line + 1),
                cursorpos: a.position.map(|(_, col)| col + 1),
            });
        }
    }
    out
}

/// The `--plugin` text: `<editor>/<version> <editor>-wakatime/<version>`,
/// which WakaTime reads the editor and the plugin from.
pub fn plugin_text(api_version: &str, plugin_version: &str) -> String {
    format!("openidea/{api_version} openidea-wakatime/{plugin_version}")
}

/// The wakatime-cli arguments that send `hb`. `extra`: more heartbeats follow
/// on stdin as JSON ([`encode_heartbeats`]).
pub fn cli_args(hb: &Heartbeat, plugin: &str, project_folder: Option<&str>, extra: bool, verbose: bool) -> Vec<String> {
    let mut args = vec![
        "--entity".to_owned(),
        hb.entity.clone(),
        "--time".to_owned(),
        format!("{:.3}", hb.time),
        "--plugin".to_owned(),
        plugin.to_owned(),
    ];
    if hb.is_write {
        args.push("--write".to_owned());
    }
    if let Some(line) = hb.lineno {
        args.extend(["--lineno".to_owned(), line.to_string()]);
    }
    if let Some(col) = hb.cursorpos {
        args.extend(["--cursorpos".to_owned(), col.to_string()]);
    }
    if let Some(folder) = project_folder {
        args.extend(["--project-folder".to_owned(), folder.to_owned()]);
    }
    if extra {
        args.push("--extra-heartbeats".to_owned());
    }
    if verbose {
        args.push("--verbose".to_owned());
    }
    args
}

/// Heartbeats as the JSON array `--extra-heartbeats` reads from stdin (the
/// field names of wakatime-cli's `pkg/params`). Unsent heartbeats are stored
/// in the same form.
pub fn encode_heartbeats(heartbeats: &[Heartbeat]) -> String {
    Value::Array(
        heartbeats
            .iter()
            .map(|h| {
                let mut o = json!({
                    "entity": h.entity,
                    "type": "file",
                    "category": "coding",
                    "time": h.time,
                    "is_write": h.is_write,
                });
                if let Some(line) = h.lineno {
                    o["lineno"] = json!(line);
                }
                if let Some(col) = h.cursorpos {
                    o["cursorpos"] = json!(col);
                }
                o
            })
            .collect(),
    )
    .to_string()
}

/// Reads [`encode_heartbeats`] back; anything unreadable is left out.
pub fn decode_heartbeats(text: &str) -> Vec<Heartbeat> {
    let Ok(Value::Array(items)) = serde_json::from_str::<Value>(text) else {
        return Vec::new();
    };
    let number = |o: &Value, key: &str| o.get(key).and_then(Value::as_u64).and_then(|n| u32::try_from(n).ok());
    items
        .iter()
        .filter_map(|o| {
            Some(Heartbeat {
                entity: o.get("entity")?.as_str()?.to_owned(),
                time: o.get("time")?.as_f64()?,
                is_write: o.get("is_write").and_then(Value::as_bool).unwrap_or(false),
                lineno: number(o, "lineno"),
                cursorpos: number(o, "cursorpos"),
            })
        })
        .collect()
}

/// Keeps the newest [`PENDING_MAX`] heartbeats.
pub fn cap(mut heartbeats: Vec<Heartbeat>) -> Vec<Heartbeat> {
    if heartbeats.len() > PENDING_MAX {
        heartbeats.drain(..heartbeats.len() - PENDING_MAX);
    }
    heartbeats
}

pub fn encode_last(last: &Last) -> String {
    json!({ "entity": last.entity, "time": last.time }).to_string()
}

pub fn decode_last(text: &str) -> Option<Last> {
    let v: Value = serde_json::from_str(text).ok()?;
    Some(Last { entity: v.get("entity")?.as_str()?.to_owned(), time: v.get("time")?.as_f64()? })
}

/// Today's total from `wakatime-cli --today --today-hide-categories true`
/// (`3 hrs 12 mins`): its first non-empty line, at most 60 characters.
pub fn today_text(stdout: &str) -> String {
    match stdout.lines().map(str::trim).find(|l| !l.is_empty()) {
        Some(line) => line.chars().take(60).collect(),
        None => "0 mins".to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: &str = "/project/src/a.rs";
    const B: &str = "/project/src/b.rs";

    fn caret(path: &str, line: u32, col: u32) -> Event {
        Event::Other {
            kind: "caret-moved".into(),
            data: format!(r#"{{"path":"{path}","line":{line},"col":{col},"settled":true}}"#),
        }
    }

    fn entities(beats: &[Heartbeat]) -> Vec<(&str, bool)> {
        beats.iter().map(|h| (h.entity.as_str(), h.is_write)).collect()
    }

    #[test]
    fn the_first_activity_sends() {
        let mut last = None;
        let beats = select(&[Event::EditorFocused(Some(A.into()))], 1000.0, &mut last);
        assert_eq!(entities(&beats), [(A, false)]);
        assert_eq!(last, Some(Last { entity: A.into(), time: 1000.0 }));
    }

    #[test]
    fn the_same_file_within_two_minutes_sends_nothing() {
        let mut last = Some(Last { entity: A.into(), time: 1000.0 });
        assert!(select(&[caret(A, 3, 1)], 1000.0 + RESEND_AFTER_SECS - 1.0, &mut last).is_empty());
        assert_eq!(last.as_ref().unwrap().time, 1000.0, "a dropped heartbeat does not move the clock");
    }

    #[test]
    fn the_same_file_after_two_minutes_sends() {
        let mut last = Some(Last { entity: A.into(), time: 1000.0 });
        let beats = select(&[caret(A, 3, 1)], 1000.0 + RESEND_AFTER_SECS, &mut last);
        assert_eq!(entities(&beats), [(A, false)]);
    }

    #[test]
    fn another_file_sends_at_once() {
        let mut last = Some(Last { entity: A.into(), time: 1000.0 });
        let beats = select(&[Event::FileOpened(B.into())], 1001.0, &mut last);
        assert_eq!(entities(&beats), [(B, false)]);
    }

    #[test]
    fn a_save_always_sends_as_a_write() {
        let mut last = Some(Last { entity: A.into(), time: 1000.0 });
        let beats = select(&[Event::FileSaved(A.into())], 1001.0, &mut last);
        assert_eq!(entities(&beats), [(A, true)]);
    }

    #[test]
    fn a_batch_keeps_its_order_and_applies_the_rule_inside_it() {
        let mut last = None;
        let events = [
            Event::EditorFocused(Some(A.into())),
            caret(A, 1, 1),
            caret(A, 2, 1),
            Event::FileSaved(A.into()),
            caret(B, 0, 0),
        ];
        let beats = select(&events, 1000.0, &mut last);
        assert_eq!(entities(&beats), [(A, false), (A, true), (B, false)]);
    }

    #[test]
    fn a_clock_set_back_does_not_silence_the_file() {
        let mut last = Some(Last { entity: A.into(), time: 10_000.0 });
        assert_eq!(select(&[caret(A, 0, 0)], 1000.0, &mut last).len(), 1);
    }

    #[test]
    fn caret_positions_become_one_based() {
        let mut last = None;
        let beats = select(&[caret(A, 9, 4)], 1000.0, &mut last);
        assert_eq!((beats[0].lineno, beats[0].cursorpos), (Some(10), Some(5)));
    }

    #[test]
    fn events_that_are_not_file_activity_are_ignored() {
        let mut last = None;
        let events = [
            Event::EditorFocused(None),
            Event::Scheduled,
            Event::VcsChanged("/project".into()),
            Event::Other { kind: "caret-moved".into(), data: "not json".into() },
            Event::Other { kind: "settings-changed".into(), data: "[]".into() },
            Event::FileOpened("untitled:1".into()),
            Event::FileOpened("src/relative.rs".into()),
        ];
        assert!(select(&events, 1000.0, &mut last).is_empty());
        assert_eq!(last, None);
    }

    #[test]
    fn windows_and_network_paths_count() {
        for path in [r"C:\work\main.rs", "C:/work/main.rs", r"\\server\share\main.rs", "/home/me/main.rs"] {
            assert!(is_absolute(path), "{path}");
        }
        for path in ["main.rs", "untitled:1", "C:", ""] {
            assert!(!is_absolute(path), "{path}");
        }
    }

    #[test]
    fn the_plugin_text_names_the_editor_and_the_plugin() {
        assert_eq!(plugin_text("1.19", "0.1.0"), "openidea/1.19 openidea-wakatime/0.1.0");
    }

    #[test]
    fn cli_arguments() {
        let hb = Heartbeat { entity: A.into(), time: 1700000000.25, is_write: true, lineno: Some(3), cursorpos: Some(7) };
        let args = cli_args(&hb, "openidea/1.19 openidea-wakatime/0.1.0", Some("/project"), true, true);
        assert_eq!(
            args,
            [
                "--entity",
                A,
                "--time",
                "1700000000.250",
                "--plugin",
                "openidea/1.19 openidea-wakatime/0.1.0",
                "--write",
                "--lineno",
                "3",
                "--cursorpos",
                "7",
                "--project-folder",
                "/project",
                "--extra-heartbeats",
                "--verbose",
            ]
        );
        let plain = Heartbeat { is_write: false, lineno: None, cursorpos: None, ..hb };
        let args = cli_args(&plain, "p", None, false, false);
        assert_eq!(args, ["--entity", A, "--time", "1700000000.250", "--plugin", "p"]);
    }

    #[test]
    fn extra_heartbeats_use_wakatime_clis_field_names() {
        let beats = [
            Heartbeat { entity: A.into(), time: 1.5, is_write: false, lineno: Some(2), cursorpos: Some(1) },
            Heartbeat { entity: B.into(), time: 2.0, is_write: true, lineno: None, cursorpos: None },
        ];
        let v: Value = serde_json::from_str(&encode_heartbeats(&beats)).unwrap();
        assert_eq!(
            v,
            json!([
                { "entity": A, "type": "file", "category": "coding", "time": 1.5, "is_write": false, "lineno": 2, "cursorpos": 1 },
                { "entity": B, "type": "file", "category": "coding", "time": 2.0, "is_write": true },
            ])
        );
        assert_eq!(decode_heartbeats(&encode_heartbeats(&beats)), beats);
    }

    #[test]
    fn unreadable_storage_reads_as_nothing() {
        assert!(decode_heartbeats("garbage").is_empty());
        assert_eq!(decode_heartbeats(r#"[{"entity":"/a"},{"entity":"/b","time":3}]"#).len(), 1);
        assert_eq!(decode_last("{}"), None);
        let last = Last { entity: A.into(), time: 12.5 };
        assert_eq!(decode_last(&encode_last(&last)), Some(last));
    }

    #[test]
    fn the_queue_keeps_the_newest() {
        let beats: Vec<Heartbeat> = (0..PENDING_MAX + 3)
            .map(|i| Heartbeat { entity: A.into(), time: i as f64, is_write: false, lineno: None, cursorpos: None })
            .collect();
        let kept = cap(beats);
        assert_eq!(kept.len(), PENDING_MAX);
        assert_eq!(kept[0].time, 3.0);
    }

    #[test]
    fn today_text_is_the_first_line() {
        assert_eq!(today_text("3 hrs 12 mins\n"), "3 hrs 12 mins");
        assert_eq!(today_text("\n  1 min \r\nmore"), "1 min");
        assert_eq!(today_text(""), "0 mins");
    }
}
