# WakaTime for OpenIDEA

Tracks your coding time in [OpenIDEA](https://github.com/l0ng-ai/openidea) with [WakaTime](https://wakatime.com), the way WakaTime's plugins for other editors do. It also shows today's coding time in the status bar.

The plugin sends heartbeats through **wakatime-cli**, WakaTime's own command-line program. That means it shares wakatime-cli's config file (API key, a Wakapi or self-hosted `api_url`, excludes, `hide_file_names`) and its offline queue with every other editor where you use WakaTime.

The config file is `~/.wakatime.cfg`. When that file doesn't exist, newer versions of wakatime-cli (2.28.4, for example) create `~/.config/wakatime/wakatime.cfg` instead. "The config file" below means whichever of the two yours is.

## What it sends, and when

A heartbeat is sent:

- when you open or focus a file, or move the caret in it (typing moves it too), if the file changed since the last heartbeat or two minutes have passed;
- every time you save a file.

These are WakaTime's rules for every editor plugin. wakatime-cli adds the project, language and git branch itself, and applies the `exclude` and `hide_file_names` settings in the config file.

## Requirements

- OpenIDEA with plugin API 1.19 or later (OpenIDEA 0.1.56 or later).
- **wakatime-cli on your `PATH`**, set up as shown at the start of [Set up](#set-up). The copy another editor's WakaTime plugin downloads (`~/.wakatime/wakatime-cli-<os>-<arch>`) also works, but it isn't on your `PATH`, so you pick it by hand in step 2.
- A WakaTime API key, from <https://wakatime.com/api-key>.

## Set up

**First, install wakatime-cli, then start (or restart) OpenIDEA.** OpenIDEA reads your `PATH` when it starts, and looks for `wakatime-cli` there when you allow the plugin's permissions.

On Windows, run this in PowerShell:

```powershell
irm https://raw.githubusercontent.com/whoisnaisu/openidea-wakatime/main/install-windows.ps1 | iex
```

It downloads wakatime-cli if `~/.wakatime` doesn't have it yet, copies it to `%USERPROFILE%\.wakatime\openidea\wakatime-cli.exe` and adds that folder to your `PATH`. No admin rights needed. (`winget install Wakatime.CLIWakatime` isn't enough: without admin rights or Developer Mode, it puts the program on your `PATH` as `wakatime-cli-windows-amd64`, a name OpenIDEA doesn't look for.)

On macOS and Linux:

```sh
brew install wakatime-cli
```

1. Install the plugin: in **Settings › Plugins › Marketplace**, search for **WakaTime**. Or download the `.oiplugin` file from this repository's [releases](https://github.com/whoisnaisu/openidea-wakatime/releases) and use **Install Plugin from Package File…** in the gear menu of **Settings › Plugins**. When OpenIDEA asks, review the permissions and allow them.
2. **Only if the status bar reads WakaTime: needs permission.** OpenIDEA found no `wakatime-cli` on your `PATH` when you allowed the permissions, and it doesn't look again by itself. If you installed wakatime-cli after that, restart OpenIDEA, then clear the `process:wakatime-cli` permission and allow it again. If yours has another name or is elsewhere, open **Settings › Plugins**, the **Installed** tab, and select **WakaTime**. Under **Permissions**, on the `process:wakatime-cli` row, click **Choose executable…**, pick the file, then click **Allow** in **Approve plugin executable**. The file's path then shows on that row.
3. Run **WakaTime: Set API Key** from Find Action (`Ctrl+Shift+A` / `⌘⇧A`). This writes the key to the config file. Skip this step if the file already has one.
4. Open a file in a **trusted** project and start typing. Within a few minutes, the status bar shows today's time and your [dashboard](https://wakatime.com/dashboard) lists the editor `openidea`.

### When wakatime-cli updates itself

OpenIDEA pins the exact file you approved, and refuses it if it changes: after you run the Windows setup again or `brew upgrade`, or, for the `~/.wakatime/wakatime-cli-*` copy, whenever another editor's WakaTime plugin updates it. After an update, the status bar reads **WakaTime: needs permission** and a notification offers **Open Plugin Permissions**: there, clear `process:wakatime-cli` and allow it again, or click **Choose executable…** and pick the same file again, which approves its new version. Heartbeats wait meanwhile and are sent once you do.

The copies from the Windows setup and from brew change only when you update them yourself, so this is rare with them.

## Why it asks for each permission

| Permission | Why |
| --- | --- |
| `events` | Notices when you open, focus, edit (the caret moves) and save files: the activity WakaTime counts. |
| `project.read` | Finds which open project a file belongs to, so WakaTime files the time under that project (`--project-folder`). |
| `storage` | Remembers the last heartbeat, heartbeats still waiting to be sent, and today's total, across restarts. |
| `process:wakatime-cli` (high risk) | Runs WakaTime's own program, which sends the heartbeats with the API key in the config file, keeps them while you are offline, and reads today's total. It runs only `wakatime-cli`, with these arguments: `--entity`, `--time`, `--plugin`, `--write`, `--lineno`, `--cursorpos`, `--project-folder`, `--extra-heartbeats`, `--verbose` (heartbeats); `--today --today-hide-categories true` (today's total); `--config-write api_key=…` (only from **Set API Key**). |

The plugin itself has no network access: only wakatime-cli talks to WakaTime. It never logs your API key.

OpenIDEA runs programs only in **trusted** projects. In a project opened in Restricted Mode, nothing is sent and the status bar reads **WakaTime: project not trusted**.

## Status bar

Click the item for **Open Dashboard**, **Refresh Today's Time**, **Set API Key**, **Show Log** and **Pause / Resume Tracking**.

| It reads | Meaning |
| --- | --- |
| `WakaTime: 3 hrs 12 mins` | Today's coding time on WakaTime. |
| `WakaTime: paused` | Tracking is paused; nothing is sent. |
| `WakaTime: needs permission` | OpenIDEA did not start wakatime-cli: not allowed, not found, or the file changed. |
| `WakaTime: project not trusted` | The project is in Restricted Mode. |
| `WakaTime: invalid API key` | No key in the config file, or WakaTime refused it. |
| `WakaTime: offline, queued` | WakaTime could not be reached; wakatime-cli keeps the heartbeats and sends them later. |
| `WakaTime: error` | wakatime-cli failed; **Show Log** says why. |

## Settings

In **Settings › Plugins › WakaTime**:

- **Show today's coding time in the status bar** (on by default).
- **Dashboard URL**: what **Open Dashboard** opens. Change it for Wakapi or another server, and set `api_url` in the config file to match.
- **Verbose wakatime-cli log**: adds `--verbose`, so `~/.wakatime/wakatime.log` records each heartbeat.

## Wakapi and self-hosted servers

wakatime-cli sends to the `api_url` in the config file:

```ini
[settings]
api_url = https://wakapi.example.com/api
api_key = <your key>
```

## Development

The plugin is a Rust crate built to a WebAssembly component (`wasm32-wasip2`) against the OpenIDEA plugin SDK, pinned to the tag of the OpenIDEA release it targets.

```sh
# The plugin tool, at the same tag as the SDK in Cargo.toml
cargo install --locked --git https://github.com/l0ng-ai/openidea --tag v0.1.56 ide-host --bin openidea-plugin

cargo test               # heartbeat rules, arguments, status bar; runs against the SDK's mock host
openidea-plugin build    # builds dist/plugin.wasm and checks the package as installing would
openidea-plugin link     # loads this folder into OpenIDEA; after each build, use Reload from disk

# A release: builds, signs and checks dist/<id>-<version>.oiplugin and prints its SHA-256.
# It rewrites local paths in the compiled code, so the package carries no home folder or user name.
./release.sh path/to/publisher.key
```

Code layout:

- `src/heartbeat.rs` decides which events become heartbeats and builds wakatime-cli's arguments. It has no host calls.
- `src/cli.rs` starts wakatime-cli without waiting and reads its exit codes.
- `src/status.rs` holds the status bar text and menu.
- `src/lib.rs` is the plugin itself.

## License

Apache-2.0
