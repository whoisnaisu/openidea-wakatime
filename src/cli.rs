//! Running wakatime-cli: the [`Runner`] the plugin starts it through, the
//! real one on `host::start`, and what its exit codes mean.

use openidea_plugin::Error;
use openidea_plugin::host::{self, Child, Command};

/// The program a `process:wakatime-cli` grant approves. On Windows the user
/// usually picks `~/.wakatime/wakatime-cli-windows-amd64.exe` for it in
/// Settings › Plugins.
pub const PROGRAM: &str = "wakatime-cli";

// Exit codes, from wakatime-cli's pkg/exitcode/exitcode.go.
pub const EXIT_OK: i32 = 0;
/// The API returned an error or could not be reached; the CLI queued the heartbeats.
pub const EXIT_API: i32 = 102;
/// The config file could not be parsed.
pub const EXIT_CONFIG_PARSE: i32 = 103;
/// The API key is missing or WakaTime refused it.
pub const EXIT_AUTH: i32 = 104;
/// `--config-read` failed; also when the key has no value.
pub const EXIT_CONFIG_READ: i32 = 110;
/// Rate limited; the CLI queued the heartbeats and sends them later.
pub const EXIT_BACKOFF: i32 = 112;

pub type JobId = u64;

/// A run that ended.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Finished {
    pub id: JobId,
    /// The exit code; -1 when it was killed or could not be read.
    pub status: i32,
    pub stdout: String,
    pub stderr: String,
}

/// Starts wakatime-cli and reports when runs end. The plugin keeps working
/// while a run goes on; tests use a fake.
pub trait Runner {
    /// Starts wakatime-cli with `args`, writes `stdin` to it and closes it.
    /// It runs in the project at `project_root` when one is given.
    fn start(&mut self, args: &[String], stdin: Option<&str>, project_root: Option<&str>) -> Result<JobId, Error>;
    /// The runs that ended since the last call. Never waits.
    fn reap(&mut self) -> Vec<Finished>;
    /// Waits up to `timeout_ms` for run `id` to end; `None` while it still runs.
    fn wait_for(&mut self, id: JobId, timeout_ms: u32) -> Option<Finished>;
}

/// The real runner. A run's handle is kept until it ends: dropping a
/// [`Child`] kills the program.
#[derive(Default)]
pub struct HostRunner {
    next: JobId,
    jobs: Vec<Job>,
}

struct Job {
    id: JobId,
    child: Child,
    stdout: String,
    stderr: String,
}

impl Job {
    /// Reads what the run printed, waiting up to `timeout_ms`; `Some` once it ended.
    fn check(&mut self, timeout_ms: u32) -> Option<Finished> {
        match self.child.wait(timeout_ms) {
            Ok(chunk) => {
                self.stdout.push_str(&chunk.stdout);
                self.stderr.push_str(&chunk.stderr);
                chunk.status.map(|status| self.finished(status))
            }
            Err(e) => {
                self.stderr.push_str(&e.to_string());
                Some(self.finished(-1))
            }
        }
    }

    fn finished(&mut self, status: i32) -> Finished {
        Finished {
            id: self.id,
            status,
            stdout: std::mem::take(&mut self.stdout),
            stderr: std::mem::take(&mut self.stderr),
        }
    }
}

impl Runner for HostRunner {
    fn start(&mut self, args: &[String], stdin: Option<&str>, project_root: Option<&str>) -> Result<JobId, Error> {
        let project = project_root.and_then(host::project_of);
        let child = host::start(&Command::new(PROGRAM).args(args), project.as_ref())?;
        if let Some(text) = stdin {
            child.write(text)?;
        }
        // Fails only when the program has already ended, which is fine.
        let _ = child.close_stdin();
        self.next += 1;
        self.jobs.push(Job { id: self.next, child, stdout: String::new(), stderr: String::new() });
        Ok(self.next)
    }

    fn reap(&mut self) -> Vec<Finished> {
        let mut done = Vec::new();
        self.jobs.retain_mut(|job| match job.check(0) {
            Some(finished) => {
                done.push(finished);
                false
            }
            None => true,
        });
        done
    }

    fn wait_for(&mut self, id: JobId, timeout_ms: u32) -> Option<Finished> {
        let i = self.jobs.iter().position(|j| j.id == id)?;
        let finished = self.jobs[i].check(timeout_ms)?;
        self.jobs.remove(i);
        Some(finished)
    }
}
