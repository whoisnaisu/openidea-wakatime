//! The plugin's log.
//!
//! Every line goes to the WakaTime tab of the Output panel (WakaTime: Show
//! Log), which OpenIDEA keeps only until it closes. Warnings and errors, and
//! every line while debug is on, also go to stderr: OpenIDEA copies a
//! plugin's stderr into its own log file (`openidea.<date>.log`, kept 7 days),
//! so they are still there after a restart, and after OpenIDEA stopped the
//! plugin. That is where WakaTime's plugins for other editors log too (the
//! JetBrains one to `idea.log`).
//!
//! OpenIDEA keeps at most 256 KiB of one plugin instance's stderr and never
//! empties it; a write past that fails the call. So one instance writes at most
//! [`STDERR_BUDGET`], which leaves room for a panic message.

use std::io::Write;

use openidea_plugin::host;

/// The Output tab's name.
pub const OUTPUT: &str = "WakaTime";

/// Most bytes one plugin instance writes to stderr.
pub const STDERR_BUDGET: usize = 160 << 10;

// Below OpenIDEA's 256 KiB, with room left for a panic message.
const _: () = assert!(STDERR_BUDGET + (64 << 10) <= 256 << 10);

/// Most characters of one line written to stderr.
const LINE_MAX: usize = 2000;

const PREFIX: &str = "[WakaTime]";

/// Written once, when the budget is used up.
const FULL: &str = "[WakaTime] log limit reached: until OpenIDEA restarts the plugin, see WakaTime: Show Log\n";

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Level {
    Debug,
    Info,
    Warn,
    Error,
}

impl Level {
    fn name(self) -> &'static str {
        match self {
            Self::Debug => "DEBUG",
            Self::Info => "INFO",
            Self::Warn => "WARN",
            Self::Error => "ERROR",
        }
    }
}

pub struct Log {
    /// Debug is on: debug lines are kept, and every line goes to stderr.
    pub debug: bool,
    stderr: Box<dyn Write>,
    /// Bytes written to stderr by this instance.
    used: usize,
    full: bool,
    /// The last line written to stderr, and how often it came again since.
    last: Option<String>,
    repeats: u32,
}

impl Log {
    pub fn new(stderr: Box<dyn Write>) -> Self {
        Self { debug: false, stderr, used: 0, full: false, last: None, repeats: 0 }
    }

    pub fn write(&mut self, level: Level, message: &str) {
        if level == Level::Debug && !self.debug {
            return;
        }
        let line = format!("[{}] {message}", level.name());
        let _ = host::output_append(OUTPUT, &format!("{line}\n"));
        if level >= Level::Warn || self.debug {
            self.stderr_line(line);
        }
    }

    /// A line that repeats the previous one is counted, not written: a problem
    /// that lasts (offline, no permission) is one line, not one per heartbeat.
    fn stderr_line(&mut self, line: String) {
        if self.last.as_ref() == Some(&line) {
            self.repeats += 1;
            return;
        }
        if self.repeats > 0 {
            let note = format!("{PREFIX} (the line above came {} more times)", self.repeats);
            self.repeats = 0;
            if !self.put(&note) {
                return;
            }
        }
        let text: String = line.chars().take(LINE_MAX).collect();
        self.last = Some(line);
        self.put(&format!("{PREFIX}{text}"));
    }

    /// Writes one line, or the "limit reached" line once when it would not fit.
    fn put(&mut self, text: &str) -> bool {
        if self.full {
            return false;
        }
        let line = format!("{text}\n");
        if self.used + line.len() + FULL.len() > STDERR_BUDGET {
            self.full = true;
            self.used += FULL.len();
            self.emit(FULL);
            return false;
        }
        self.used += line.len();
        self.emit(&line);
        true
    }

    fn emit(&mut self, text: &str) {
        // A failed write only loses the line; it never stops the plugin.
        let _ = self.stderr.write_all(text.as_bytes());
        let _ = self.stderr.flush();
    }
}

/// A stderr that tests can read.
#[cfg(test)]
#[derive(Clone, Default)]
pub struct Captured(std::rc::Rc<std::cell::RefCell<Vec<u8>>>);

#[cfg(test)]
impl Captured {
    pub fn text(&self) -> String {
        String::from_utf8_lossy(&self.0.borrow()).into_owned()
    }
}

#[cfg(test)]
impl Write for Captured {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.borrow_mut().extend_from_slice(buf);
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use openidea_plugin::mock::MockHost;

    use super::*;

    fn log() -> (Log, Captured) {
        let captured = Captured::default();
        (Log::new(Box::new(captured.clone())), captured)
    }

    #[test]
    fn warnings_and_errors_reach_stderr_and_everything_reaches_the_output_tab() {
        let host = MockHost::install();
        let (mut log, stderr) = log();
        log.write(Level::Debug, "a run");
        log.write(Level::Info, "debug turned off");
        log.write(Level::Warn, "queued");
        log.write(Level::Error, "exited with 1");
        assert_eq!(stderr.text(), "[WakaTime][WARN] queued\n[WakaTime][ERROR] exited with 1\n");
        assert_eq!(host.output()[OUTPUT], "[INFO] debug turned off\n[WARN] queued\n[ERROR] exited with 1\n");
    }

    #[test]
    fn with_debug_on_every_line_reaches_stderr() {
        let _host = MockHost::install();
        let (mut log, stderr) = log();
        log.debug = true;
        log.write(Level::Debug, "a run");
        log.write(Level::Info, "started");
        assert_eq!(stderr.text(), "[WakaTime][DEBUG] a run\n[WakaTime][INFO] started\n");
    }

    #[test]
    fn a_repeated_line_is_counted_once_it_changes() {
        let _host = MockHost::install();
        let (mut log, stderr) = log();
        for _ in 0..4 {
            log.write(Level::Warn, "queued");
        }
        log.write(Level::Error, "exited with 1");
        assert_eq!(
            stderr.text(),
            "[WakaTime][WARN] queued\n[WakaTime] (the line above came 3 more times)\n[WakaTime][ERROR] exited with 1\n"
        );
    }

    #[test]
    fn stderr_stops_before_openideas_limit_and_says_so_once() {
        let _host = MockHost::install();
        let (mut log, stderr) = log();
        log.debug = true;
        // About 240 KiB of lines.
        for i in 0..2000 {
            log.write(Level::Debug, &format!("line {i} {}", "x".repeat(100)));
        }
        let text = stderr.text();
        assert!(text.len() <= STDERR_BUDGET);
        assert!(text.ends_with(FULL));
        assert_eq!(text.matches("log limit reached").count(), 1);
    }

    #[test]
    fn a_long_line_is_clipped() {
        let _host = MockHost::install();
        let (mut log, stderr) = log();
        log.write(Level::Error, &"y".repeat(10_000));
        assert!(stderr.text().len() < LINE_MAX + 20);
    }
}
