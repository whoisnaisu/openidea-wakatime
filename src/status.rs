//! The status bar item: what it says, its tooltip and its menu, and what a
//! failed start of wakatime-cli means for it.

use openidea_plugin::host;
use openidea_plugin::{Error, StatusItem, StatusMenuEntry};

pub const ITEM: &str = "wakatime";

/// What to do when OpenIDEA won't start wakatime-cli: the tooltip and the notification say it.
pub const NEEDS_CLI_FIX: &str = "If wakatime-cli isn't installed, install it (Windows, in PowerShell: irm https://raw.githubusercontent.com/whoisnaisu/openidea-wakatime/main/install-windows.ps1 | iex; macOS and Linux: brew install wakatime-cli) and restart OpenIDEA. Then in Settings › Plugins › WakaTime › Permissions, clear process:wakatime-cli and allow it again, or choose the wakatime-cli file. Heartbeats wait until then.";

/// Where a problem's details are, as WakaTime's plugins for other editors say it.
const LOGS: &str = "Details: ~/.wakatime/wakatime.log and WakaTime: Show Log. For more, turn on WakaTime: Debug.";

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Status {
    /// Today's total as wakatime-cli prints it; `None` before the first answer.
    Today(Option<String>),
    Paused,
    /// OpenIDEA did not start wakatime-cli: not granted, not found, or the
    /// approved file changed. Holds the host's reason.
    NeedsPermission(String),
    /// OpenIDEA runs programs only in trusted projects.
    NotTrusted,
    /// No API key, or WakaTime refused it.
    InvalidKey,
    /// wakatime-cli could not read its config file; holds its message.
    ConfigError(String),
    /// WakaTime could not be reached; wakatime-cli queued the heartbeats.
    Offline,
    /// wakatime-cli failed; holds its message.
    Failed(String),
}

impl Status {
    pub fn text(&self) -> String {
        match self {
            Self::Today(Some(total)) => format!("WakaTime: {total}"),
            Self::Today(None) => "WakaTime".to_owned(),
            Self::Paused => "WakaTime: paused".to_owned(),
            Self::NeedsPermission(_) => "WakaTime: needs permission".to_owned(),
            Self::NotTrusted => "WakaTime: project not trusted".to_owned(),
            Self::InvalidKey => "WakaTime: invalid API key".to_owned(),
            Self::ConfigError(_) => "WakaTime: config file error".to_owned(),
            Self::Offline => "WakaTime: offline, queued".to_owned(),
            Self::Failed(_) => "WakaTime: error".to_owned(),
        }
    }

    pub fn tooltip(&self) -> String {
        match self {
            Self::Today(_) => "Coding time today on WakaTime. Click for options.".to_owned(),
            Self::Paused => "Tracking is paused: nothing is sent until you resume it.".to_owned(),
            Self::NeedsPermission(why) => format!(
                "OpenIDEA did not start wakatime-cli ({why}).\n{NEEDS_CLI_FIX}"
            ),
            Self::NotTrusted => {
                "OpenIDEA runs programs only in trusted projects, so time in this project is not sent.".to_owned()
            }
            Self::InvalidKey => "WakaTime has no API key or refused it. Use Set API Key.".to_owned(),
            Self::ConfigError(why) => format!(
                "wakatime-cli could not read its config file ({why}).\nFix ~/.wakatime.cfg, or ~/.config/wakatime/wakatime.cfg if that is yours. {LOGS}"
            ),
            Self::Offline => format!(
                "WakaTime could not be reached. wakatime-cli keeps the heartbeats and sends them later.\n{LOGS}"
            ),
            Self::Failed(why) => format!("wakatime-cli failed: {why}\n{LOGS}"),
        }
    }
}

/// What a failed start means: a missing grant or program, an untrusted
/// project, or something else.
pub fn start_problem(e: &Error) -> Status {
    let text = e.to_string();
    let lower = text.to_lowercase();
    if lower.contains("trust") {
        return Status::NotTrusted;
    }
    match e {
        Error::Denied(_) | Error::NotFound(_) => Status::NeedsPermission(text),
        _ if ["approv", "grant", "permission", "changed"].iter().any(|w| lower.contains(w)) => {
            Status::NeedsPermission(text)
        }
        _ => Status::Failed(text),
    }
}

/// The item's menu. Every command it names is declared in plugin.toml.
pub fn menu(status: &Status, paused: bool) -> Vec<StatusMenuEntry> {
    let mut menu = Vec::new();
    if matches!(status, Status::NeedsPermission(_)) {
        menu.push(StatusMenuEntry::action("Open Plugin Permissions", "open-permissions"));
        menu.push(StatusMenuEntry::Separator);
    }
    menu.push(StatusMenuEntry::action("Open Dashboard", "open-dashboard"));
    menu.push(StatusMenuEntry::action("Refresh Today's Time", "refresh-today"));
    menu.push(StatusMenuEntry::action("Set API Key", "set-api-key"));
    menu.push(StatusMenuEntry::action("Show Log", "show-log"));
    menu.push(StatusMenuEntry::Separator);
    menu.push(StatusMenuEntry::action(if paused { "Resume Tracking" } else { "Pause Tracking" }, "toggle"));
    menu
}

/// Shows the item (with its menu) in every window, or removes it.
pub fn show(status: &Status, paused: bool, visible: bool) {
    if !visible {
        host::remove_status_item(ITEM);
        return;
    }
    let item = StatusItem { text: status.text(), tooltip: Some(status.tooltip()), command: Some("open-dashboard".into()) };
    if host::set_status_item_menu(ITEM, &item, &menu(status, paused)).is_err() {
        host::set_status_item(ITEM, &item);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The commands plugin.toml declares (`[[contributes.commands]]` ids).
    fn declared_commands() -> Vec<String> {
        include_str!("../plugin.toml")
            .lines()
            .collect::<Vec<_>>()
            .windows(2)
            .filter(|w| w[0].trim() == "[[contributes.commands]]")
            .filter_map(|w| w[1].trim().strip_prefix("id = ").map(|id| id.trim_matches('"').to_owned()))
            .collect()
    }

    #[test]
    fn every_menu_command_is_declared() {
        let declared = declared_commands();
        assert_eq!(declared.len(), 7);
        let status = Status::NeedsPermission("x".into());
        for entry in menu(&status, false).into_iter().chain(menu(&Status::Today(None), true)) {
            if let StatusMenuEntry::Action { command, .. } = entry {
                assert!(declared.contains(&command), "{command} is not declared in plugin.toml");
            }
        }
    }

    #[test]
    fn the_permission_entry_comes_first_only_when_needed() {
        let needs = menu(&Status::NeedsPermission("x".into()), false);
        assert!(matches!(&needs[0], StatusMenuEntry::Action { command, .. } if command == "open-permissions"));
        let fine = menu(&Status::Today(Some("1 min".into())), false);
        assert!(matches!(&fine[0], StatusMenuEntry::Action { command, .. } if command == "open-dashboard"));
    }

    #[test]
    fn the_toggle_names_what_it_does() {
        let label = |paused| match menu(&Status::Today(None), paused).pop() {
            Some(StatusMenuEntry::Action { label, .. }) => label,
            other => panic!("{other:?}"),
        };
        assert_eq!(label(false), "Pause Tracking");
        assert_eq!(label(true), "Resume Tracking");
    }

    #[test]
    fn failed_starts() {
        assert_eq!(
            start_problem(&Error::Denied("process:wakatime-cli".into())),
            Status::NeedsPermission("permission denied: process:wakatime-cli is not granted".into())
        );
        assert!(matches!(start_problem(&Error::NotFound("wakatime-cli".into())), Status::NeedsPermission(_)));
        assert!(matches!(
            start_problem(&Error::Failed("the program changed since it was approved".into())),
            Status::NeedsPermission(_)
        ));
        assert_eq!(start_problem(&Error::Denied("the project is not trusted".into())), Status::NotTrusted);
        assert_eq!(start_problem(&Error::Failed("Restricted Mode: trust the project".into())), Status::NotTrusted);
        assert_eq!(start_problem(&Error::Failed("boom".into())), Status::Failed("boom".into()));
    }

    #[test]
    fn texts() {
        assert_eq!(Status::Today(Some("3 hrs 12 mins".into())).text(), "WakaTime: 3 hrs 12 mins");
        assert_eq!(Status::Today(None).text(), "WakaTime");
        assert_eq!(Status::Offline.text(), "WakaTime: offline, queued");
        assert_eq!(Status::ConfigError("x".into()).text(), "WakaTime: config file error");
        for status in [Status::Offline, Status::Failed("x".into()), Status::ConfigError("x".into())] {
            assert!(status.tooltip().contains("~/.wakatime/wakatime.log"), "{status:?}");
        }
    }
}
