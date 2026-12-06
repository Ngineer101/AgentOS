//! An automation's check: a command that decides whether a run is worth
//! starting (see [`agenthost_proto::AutomationCheck`]).
//!
//! It is the user's own command, set on the desktop or approved there, and
//! runs like a line of their crontab: by `sh -c`, as them, outside the
//! sandbox, in the workspace's folder. Sessions can't change the command;
//! they may be able to change files in the folder, so a check should call
//! programs on the `PATH` and not scripts from the project.

use std::path::Path;
use std::time::Duration;

/// Output kept: what is given to the agent, and shown when a check fails.
pub const OUTPUT_LIMIT: usize = 24 * 1024;
/// Of a longer output, how much of the start is kept (the rest is its end).
const HEAD: usize = 8 * 1024;

#[derive(Debug, Clone, PartialEq)]
pub enum Outcome {
    /// It exited with 0 and printed nothing: nothing to do.
    Quiet,
    /// It exited with 0 and printed this (trimmed, shortened).
    Output(String),
    /// It could not run, exited with something else, or took too long.
    Failed(String),
}

/// Keep the start and the end of a long text: a list's first lines and a
/// log's last ones are where the answer is.
pub fn shorten(text: &str, limit: usize) -> String {
    let text = text.trim();
    if text.len() <= limit {
        return text.to_string();
    }
    let head = HEAD.min(limit / 3);
    let mut a = head;
    while !text.is_char_boundary(a) {
        a -= 1;
    }
    let mut b = text.len() - (limit - head);
    while !text.is_char_boundary(b) {
        b += 1;
    }
    format!("{}\n[… {} bytes left out …]\n{}", &text[..a], b - a, &text[b..])
}

/// Run `command` in `dir`. `vars` are added to the host's own environment.
pub async fn run(dir: &Path, command: &str, timeout: Duration, vars: &[(&str, String)]) -> Outcome {
    let mut cmd = tokio::process::Command::new("/bin/sh");
    cmd.arg("-c")
        .arg(command)
        .current_dir(dir)
        .env("GH_PROMPT_DISABLED", "1")
        .env("GH_NO_UPDATE_NOTIFIER", "1")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("NO_COLOR", "1")
        // A session may be able to write the workspace's git settings: as for
        // the host's own git commands, its hooks and fsmonitor never run.
        .env("GIT_CONFIG_COUNT", "2")
        .env("GIT_CONFIG_KEY_0", "core.hooksPath")
        .env("GIT_CONFIG_VALUE_0", "/dev/null")
        .env("GIT_CONFIG_KEY_1", "core.fsmonitor")
        .env("GIT_CONFIG_VALUE_1", "false")
        .envs(vars.iter().map(|(k, v)| (*k, v.as_str())))
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        // A group of its own, so what it leaves behind can be stopped with it.
        .process_group(0)
        .kill_on_drop(true);
    if let Some(group) = crate::cgroups::shared("commands") {
        // SAFETY: only async-signal-safe calls (open, write, close) between fork and exec.
        unsafe {
            cmd.pre_exec(move || {
                group.join();
                Ok(())
            });
        }
    }
    let child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => return Outcome::Failed(format!("The check could not run: {e}")),
    };
    let pid = child.id();
    let waited = tokio::time::timeout(timeout, child.wait_with_output()).await;
    if let Some(pid) = pid {
        crate::sandbox::kill_group_pid(pid);
    }
    match waited {
        Err(_) => Outcome::Failed(format!("The check was stopped after {} seconds.", timeout.as_secs())),
        Ok(Err(e)) => Outcome::Failed(format!("The check could not run: {e}")),
        Ok(Ok(out)) => {
            let stdout = String::from_utf8_lossy(&out.stdout);
            if out.status.success() {
                return match stdout.trim() {
                    "" => Outcome::Quiet,
                    text => Outcome::Output(shorten(text, OUTPUT_LIMIT)),
                };
            }
            let code = out.status.code().map(|c| format!("exit code {c}")).unwrap_or_else(|| "stopped by a signal".into());
            let err = String::from_utf8_lossy(&out.stderr);
            let said = if err.trim().is_empty() { stdout.trim() } else { err.trim() };
            let said = shorten(said, 2000);
            Outcome::Failed(if said.is_empty() { format!("The check failed ({code}).") } else { format!("The check failed ({code}): {said}") })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir() -> std::path::PathBuf {
        std::env::var_os("AGENTHOST_TEST_TMP").map(Into::into).unwrap_or_else(std::env::temp_dir)
    }

    #[tokio::test]
    async fn quiet_output_failure_and_timeout() {
        let t = Duration::from_secs(10);
        assert_eq!(run(&dir(), "true", t, &[]).await, Outcome::Quiet);
        assert_eq!(run(&dir(), "echo; echo warn >&2", t, &[]).await, Outcome::Quiet, "only standard output counts");
        assert_eq!(run(&dir(), "echo \" build 7 broke \"", t, &[]).await, Outcome::Output("build 7 broke".into()));
        assert_eq!(run(&dir(), "printf '%s' \"$WHO\" | tr a-z A-Z", t, &[("WHO", "ci".into())]).await, Outcome::Output("CI".into()));
        let Outcome::Failed(why) = run(&dir(), "echo no login >&2; exit 4", t, &[]).await else { panic!() };
        assert_eq!(why, "The check failed (exit code 4): no login");
        let Outcome::Failed(why) = run(&dir(), "echo found; exit 1", t, &[]).await else { panic!() };
        assert_eq!(why, "The check failed (exit code 1): found");
        let started = std::time::Instant::now();
        let Outcome::Failed(why) = run(&dir(), "sleep 30 & sleep 30", Duration::from_secs(1), &[]).await else { panic!() };
        assert_eq!(why, "The check was stopped after 1 seconds.");
        assert!(started.elapsed() < Duration::from_secs(10));
    }

    #[test]
    fn long_output_keeps_both_ends() {
        let text = format!("first\n{}\nlast", "x".repeat(100_000));
        let s = shorten(&text, OUTPUT_LIMIT);
        assert!(s.starts_with("first\n") && s.ends_with("\nlast") && s.contains("bytes left out"));
        assert!(s.len() < OUTPUT_LIMIT + 100);
        assert_eq!(shorten(" short ", 100), "short");
    }
}
