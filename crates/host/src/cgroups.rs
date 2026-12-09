//! Memory groups (Linux control groups): each session's processes in a group
//! of their own, so one that eats the memory is stopped alone.
//!
//! Without this the host, every agent and every command they run share the
//! service's one group. When the computer runs out of memory, what guards it
//! (`systemd-oomd`, or systemd acting on a kernel kill) stops the whole
//! group: the host restarts and every running turn is cut off.
//!
//! When the service hands the host its group to manage (`Delegate=yes`, and
//! `AGENTHOST_CGROUPS=1` to say so; `scripts/install.sh` writes both), the
//! host moves itself into a `host` group under it and starts each session's
//! agent in `ses_…`, each workspace's browser in `browser_…`, terminals in
//! `terminals` and approved commands in `commands`:
//!
//! - a session's group has a ceiling ([`Limits`]). At it the kernel stops the
//!   largest process in that group (usually the build, not the agent);
//! - `systemd-oomd` picks among the groups rather than taking them all, and
//!   is asked to leave the host's for last.
//!
//! Elsewhere (macOS, a host run by hand, an older unit) every call here does
//! nothing and things are as they were.

use std::ffi::CString;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

/// Set by the service unit beside `Delegate=yes`.
pub const ENV: &str = "AGENTHOST_CGROUPS";
/// The most memory one session may hold (`8G`, `512M`, bytes, or `max` for no ceiling).
pub const ENV_MEMORY_MAX: &str = "AGENTHOST_SESSION_MEMORY_MAX";
/// The most swap one session may fill (same forms).
pub const ENV_SWAP_MAX: &str = "AGENTHOST_SESSION_SWAP_MAX";

const GIB: u64 = 1 << 30;

static GROUPS: OnceLock<Groups> = OnceLock::new();

/// A session's ceilings, in bytes; `None` is none.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Limits {
    pub memory_max: Option<u64>,
    pub swap_max: Option<u64>,
}

impl Limits {
    /// Half the memory (4 GiB at least, never more than there is) and a
    /// quarter of the swap: two sessions building at once still fit, and one
    /// that runs away is stopped long before the computer is full.
    pub fn for_machine(mem_total: u64, swap_total: u64) -> Limits {
        Limits {
            memory_max: (mem_total > 0).then(|| (mem_total / 2).max(4 * GIB).min(mem_total)),
            swap_max: (mem_total > 0).then_some(swap_total / 4),
        }
    }

    /// `for_machine`, with what the environment says in its place.
    fn from_env(mem_total: u64, swap_total: u64) -> Limits {
        let mut l = Limits::for_machine(mem_total, swap_total);
        let var = |name: &str| std::env::var(name).ok().and_then(|v| parse_size(&v));
        if let Some(v) = var(ENV_MEMORY_MAX) {
            l.memory_max = v;
        }
        if let Some(v) = var(ENV_SWAP_MAX) {
            l.swap_max = v;
        }
        l
    }
}

/// `8G`, `512M`, `1024K`, plain bytes; `max` or `off` is `Some(None)`: no ceiling.
/// `None` for anything else.
pub fn parse_size(s: &str) -> Option<Option<u64>> {
    let s = s.trim();
    if s.eq_ignore_ascii_case("max") || s.eq_ignore_ascii_case("off") {
        return Some(None);
    }
    let (digits, unit) = match s.char_indices().find(|(_, c)| !c.is_ascii_digit()) {
        Some((i, _)) => s.split_at(i),
        None => (s, ""),
    };
    let n: u64 = digits.parse().ok()?;
    let mul = match unit.trim().to_ascii_uppercase().as_str() {
        "" | "B" => 1,
        "K" | "KB" | "KIB" => 1 << 10,
        "M" | "MB" | "MIB" => 1 << 20,
        "G" | "GB" | "GIB" => GIB,
        _ => return None,
    };
    n.checked_mul(mul).map(Some)
}

/// `MemTotal` and `SwapTotal` of a `/proc/meminfo`, in bytes.
fn meminfo(text: &str) -> (u64, u64) {
    let kb = |key: &str| {
        text.lines()
            .find_map(|l| l.strip_prefix(key))
            .and_then(|v| v.split_whitespace().next())
            .and_then(|n| n.parse::<u64>().ok())
            .unwrap_or(0)
            * 1024
    };
    (kb("MemTotal:"), kb("SwapTotal:"))
}

/// The service's group, once the host has taken charge of it.
#[derive(Debug)]
pub struct Groups {
    base: PathBuf,
    limits: Limits,
}

impl Groups {
    /// Take charge of `base`: move this process (and anything else in it)
    /// into `base/host`, then let the groups under `base` be measured. The
    /// kernel only allows the second once `base` itself holds no process.
    pub fn adopt(base: &Path, limits: Limits) -> std::io::Result<Groups> {
        let host = base.join("host");
        mkdir(&host)?;
        std::fs::write(host.join("cgroup.procs"), std::process::id().to_string())?;
        if let Ok(others) = std::fs::read_to_string(base.join("cgroup.procs")) {
            for pid in others.split_whitespace() {
                let _ = std::fs::write(host.join("cgroup.procs"), pid);
            }
        }
        let have = std::fs::read_to_string(base.join("cgroup.controllers"))?;
        if !have.split_whitespace().any(|c| c == "memory") {
            return Err(std::io::Error::other("the memory controller is not handed to this service"));
        }
        std::fs::write(base.join("cgroup.subtree_control"), "+memory")?;
        // Best effort: systemd-oomd takes any other group first.
        set_xattr(&host, "user.oomd_avoid", "1");
        Ok(Groups { base: base.to_path_buf(), limits })
    }

    /// The group called `name`, made if it is not there; `capped` gives it a
    /// session's ceilings.
    pub fn open(&self, name: &str, capped: bool) -> Option<Group> {
        // A name is one path component of the host's own making.
        if name.is_empty() || name.contains(['/', '.']) {
            return None;
        }
        let dir = self.base.join(name);
        if let Err(e) = mkdir(&dir) {
            tracing::warn!(group = name, "memory group: {e}");
            return None;
        }
        if capped {
            let set = |file: &str, v: Option<u64>| {
                let text = v.map(|n| n.to_string()).unwrap_or_else(|| "max".into());
                if let Err(e) = std::fs::write(dir.join(file), text) {
                    tracing::warn!(group = name, file, "memory group: {e}");
                }
            };
            set("memory.max", self.limits.memory_max);
            set("memory.swap.max", self.limits.swap_max);
        }
        let procs = CString::new(dir.join("cgroup.procs").into_os_string().into_encoded_bytes()).ok()?;
        let killed_before = kills(&dir);
        Some(Group { dir, procs, killed_before })
    }
}

/// One group of processes.
#[derive(Debug, Clone)]
pub struct Group {
    dir: PathBuf,
    procs: CString,
    /// Out-of-memory kills there had been in it when it was opened.
    killed_before: u64,
}

impl Group {
    /// Put the calling process in the group. For a child between fork and
    /// exec: only async-signal-safe calls, nothing allocated. A child that
    /// cannot join runs in the host's group, as it would have before.
    pub fn join(&self) {
        // SAFETY: `procs` is a valid C string; open, write and close are
        // async-signal-safe. Writing "0" moves the writer itself.
        unsafe {
            let fd = libc::open(self.procs.as_ptr(), libc::O_WRONLY | libc::O_CLOEXEC);
            if fd >= 0 {
                libc::write(fd, b"0".as_ptr().cast(), 1);
                libc::close(fd);
            }
        }
    }

    /// Whether something in the group was stopped for want of memory since
    /// it was opened: by the kernel at the group's ceiling, or by
    /// `systemd-oomd` when the computer was full.
    pub fn ran_out_of_memory(&self) -> bool {
        kills(&self.dir) > self.killed_before
    }

    /// Stop everything left in the group and remove it. The removal waits,
    /// off this thread, for the processes to be gone.
    pub fn close(&self) {
        let _ = std::fs::write(self.dir.join("cgroup.kill"), "1");
        let dir = self.dir.clone();
        std::thread::spawn(move || {
            for _ in 0..40 {
                match std::fs::remove_dir(&dir) {
                    Ok(()) => return,
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => return,
                    Err(_) => std::thread::sleep(std::time::Duration::from_millis(50)),
                }
            }
        });
    }
}

fn mkdir(dir: &Path) -> std::io::Result<()> {
    match std::fs::create_dir(dir) {
        Err(e) if e.kind() != std::io::ErrorKind::AlreadyExists => Err(e),
        _ => Ok(()),
    }
}

/// Kernel kills (`oom_kill` in `memory.events`) plus `systemd-oomd`'s (it
/// counts them in an attribute on the group it stops).
fn kills(dir: &Path) -> u64 {
    let kernel = std::fs::read_to_string(dir.join("memory.events"))
        .ok()
        .and_then(|t| t.lines().find_map(|l| l.strip_prefix("oom_kill ")?.trim().parse::<u64>().ok()))
        .unwrap_or(0);
    let oomd = get_xattr(dir, "user.oomd_ooms").and_then(|v| v.trim().parse::<u64>().ok()).unwrap_or(0);
    kernel + oomd
}

#[cfg(target_os = "linux")]
fn set_xattr(path: &Path, name: &str, value: &str) {
    let (Ok(p), Ok(n)) = (CString::new(path.as_os_str().as_encoded_bytes()), CString::new(name)) else { return };
    // SAFETY: valid C strings and a buffer of the stated length.
    unsafe {
        libc::setxattr(p.as_ptr(), n.as_ptr(), value.as_ptr().cast(), value.len(), 0);
    }
}

#[cfg(target_os = "linux")]
fn get_xattr(path: &Path, name: &str) -> Option<String> {
    let p = CString::new(path.as_os_str().as_encoded_bytes()).ok()?;
    let n = CString::new(name).ok()?;
    let mut buf = [0u8; 64];
    // SAFETY: valid C strings and a buffer of the stated length.
    let len = unsafe { libc::getxattr(p.as_ptr(), n.as_ptr(), buf.as_mut_ptr().cast(), buf.len()) };
    (len > 0).then(|| String::from_utf8_lossy(&buf[..len as usize]).into_owned())
}

#[cfg(not(target_os = "linux"))]
fn set_xattr(_: &Path, _: &str, _: &str) {}

#[cfg(not(target_os = "linux"))]
fn get_xattr(_: &Path, _: &str) -> Option<String> {
    None
}

/// This process's group, from `/proc/self/cgroup` (`0::/path`).
fn own_group() -> Option<PathBuf> {
    let text = std::fs::read_to_string("/proc/self/cgroup").ok()?;
    let rel = text.lines().find_map(|l| l.strip_prefix("0::"))?.trim();
    Some(Path::new("/sys/fs/cgroup").join(rel.trim_start_matches('/')))
}

/// Once, as the host starts and before it starts anything else: take charge
/// of the service's group if the unit handed it over.
pub fn init() {
    if !cfg!(target_os = "linux") || std::env::var(ENV).ok().as_deref() != Some("1") {
        return;
    }
    let Some(base) = own_group() else {
        tracing::warn!("memory groups: off (could not read this process's group)");
        return;
    };
    let (mem, swap) = meminfo(&std::fs::read_to_string("/proc/meminfo").unwrap_or_default());
    let limits = Limits::from_env(mem, swap);
    match Groups::adopt(&base, limits) {
        Ok(g) => {
            tracing::info!(
                session_memory_max = ?limits.memory_max,
                session_swap_max = ?limits.swap_max,
                "memory groups: on, each session in its own"
            );
            let _ = GROUPS.set(g);
        }
        Err(e) => tracing::warn!("memory groups: off ({e}); is Delegate=yes set on the service?"),
    }
}

/// A session's group, with its ceilings.
pub fn session(session_id: &str) -> Option<Group> {
    GROUPS.get()?.open(session_id, true)
}

/// A group without a ceiling: `terminals`, `commands`, `browser_<workspace>`.
pub fn shared(name: &str) -> Option<Group> {
    GROUPS.get()?.open(name, false)
}

/// Live OS resource counters for a session's Linux cgroup (when cgroups are active).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CgroupMetrics {
    pub current_bytes: Option<u64>,
    pub peak_bytes: Option<u64>,
    pub limit_bytes: Option<u64>,
    pub oom_kills: Option<u64>,
    pub cpu_ms: Option<u64>,
}

/// Read live cgroup memory & CPU counters for `session_id` (Linux only, `None` when inactive).
pub fn session_metrics(session_id: &str) -> Option<CgroupMetrics> {
    let g = GROUPS.get()?;
    let dir = g.base.join(session_id);
    if !dir.is_dir() {
        return None;
    }
    let read_u64 = |name: &str| -> Option<u64> {
        let s = std::fs::read_to_string(dir.join(name)).ok()?;
        s.trim().parse::<u64>().ok()
    };
    let oom_kills = std::fs::read_to_string(dir.join("memory.events"))
        .ok()
        .and_then(|s| {
            s.lines()
                .find_map(|l| l.strip_prefix("oom_kill "))
                .and_then(|v| v.trim().parse::<u64>().ok())
        });
    let cpu_ms = std::fs::read_to_string(dir.join("cpu.stat"))
        .ok()
        .and_then(|s| {
            s.lines()
                .find_map(|l| l.strip_prefix("usage_usec "))
                .and_then(|v| v.trim().parse::<u64>().ok())
                .map(|usec| usec / 1000)
        });
    Some(CgroupMetrics {
        current_bytes: read_u64("memory.current"),
        peak_bytes: read_u64("memory.peak"),
        limit_bytes: read_u64("memory.max").or(g.limits.memory_max),
        oom_kills,
        cpu_ms,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A folder laid out as the kernel lays out a group handed to a service.
    fn fake_base(name: &str) -> PathBuf {
        let root = std::env::var_os("AGENTHOST_TEST_TMP").map(PathBuf::from).unwrap_or_else(std::env::temp_dir);
        let dir = root.join(format!("cg-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("cgroup.controllers"), "cpu memory pids\n").unwrap();
        std::fs::write(dir.join("cgroup.procs"), "").unwrap();
        dir
    }

    #[test]
    fn sizes_parse() {
        assert_eq!(parse_size("8G"), Some(Some(8 * GIB)));
        assert_eq!(parse_size(" 512m "), Some(Some(512 << 20)));
        assert_eq!(parse_size("1024"), Some(Some(1024)));
        assert_eq!(parse_size("max"), Some(None));
        assert_eq!(parse_size("off"), Some(None));
        assert_eq!(parse_size("lots"), None);
        assert_eq!(parse_size("8T"), None);
        assert_eq!(parse_size(""), None);
    }

    #[test]
    fn ceilings_follow_the_machine() {
        // 20 GiB with 20 GiB of swap: half and a quarter.
        let l = Limits::for_machine(20 * GIB, 20 * GIB);
        assert_eq!(l, Limits { memory_max: Some(10 * GIB), swap_max: Some(5 * GIB) });
        // A small machine: 4 GiB at least, but never more than it has.
        assert_eq!(Limits::for_machine(6 * GIB, 0).memory_max, Some(4 * GIB));
        assert_eq!(Limits::for_machine(2 * GIB, 0).memory_max, Some(2 * GIB));
        // Unknown: no ceiling rather than one of nothing.
        assert_eq!(Limits::for_machine(0, 0), Limits::default());
    }

    #[test]
    fn meminfo_reads_totals() {
        let text = "MemTotal:       20231040 kB\nMemFree:  1 kB\nSwapCached: 5 kB\nSwapTotal:      20231164 kB\n";
        assert_eq!(meminfo(text), (20231040 * 1024, 20231164 * 1024));
        assert_eq!(meminfo(""), (0, 0));
    }

    #[test]
    fn adopting_moves_the_host_and_turns_measuring_on() {
        let base = fake_base("adopt");
        std::fs::write(base.join("cgroup.procs"), "4242\n").unwrap();
        let g = Groups::adopt(&base, Limits::default()).unwrap();
        // The last write wins in a plain file: the stray process followed the host in.
        assert_eq!(std::fs::read_to_string(base.join("host/cgroup.procs")).unwrap(), "4242");
        assert_eq!(std::fs::read_to_string(base.join("cgroup.subtree_control")).unwrap(), "+memory");
        assert_eq!(g.base, base);
        // Again (a host restarted in a group that is still there).
        Groups::adopt(&base, Limits::default()).unwrap();
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn adopting_needs_the_memory_controller() {
        let base = fake_base("nomem");
        std::fs::write(base.join("cgroup.controllers"), "cpu pids\n").unwrap();
        assert!(Groups::adopt(&base, Limits::default()).is_err());
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn a_session_group_gets_its_ceilings_and_others_none() {
        let base = fake_base("open");
        let g = Groups::adopt(&base, Limits { memory_max: Some(10 * GIB), swap_max: None }).unwrap();
        let s = g.open("ses_1", true).unwrap();
        assert_eq!(std::fs::read_to_string(base.join("ses_1/memory.max")).unwrap(), (10 * GIB).to_string());
        assert_eq!(std::fs::read_to_string(base.join("ses_1/memory.swap.max")).unwrap(), "max");
        g.open("terminals", false).unwrap();
        assert!(!base.join("terminals/memory.max").exists());
        // Opening one that is there (an agent restarted in its session) is fine.
        assert!(g.open("ses_1", true).is_some());
        // Never outside the service's group.
        assert!(g.open("../x", false).is_none());
        assert!(g.open("a/b", false).is_none());
        assert!(g.open("", false).is_none());

        // A process that joins writes itself ("0") to the group's list
        // (which the kernel has there; a plain folder needs it made).
        std::fs::write(base.join("ses_1/cgroup.procs"), "").unwrap();
        s.join();
        assert_eq!(std::fs::read_to_string(base.join("ses_1/cgroup.procs")).unwrap(), "0");
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn kills_since_opening_are_seen() {
        let base = fake_base("kills");
        let g = Groups::adopt(&base, Limits::default()).unwrap();
        std::fs::create_dir_all(base.join("ses_2")).unwrap();
        std::fs::write(base.join("ses_2/memory.events"), "low 0\nhigh 0\nmax 3\noom 1\noom_kill 1\noom_group_kill 0\n").unwrap();
        // One from before it was opened (an earlier agent of the session) does not count.
        let s = g.open("ses_2", true).unwrap();
        assert!(!s.ran_out_of_memory());
        std::fs::write(base.join("ses_2/memory.events"), "low 0\nhigh 0\nmax 9\noom 2\noom_kill 2\noom_group_kill 0\n").unwrap();
        assert!(s.ran_out_of_memory());
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn closing_removes_the_group() {
        let base = fake_base("close");
        let g = Groups::adopt(&base, Limits::default()).unwrap();
        // An empty one, as the kernel's is once its processes are gone.
        std::fs::create_dir_all(base.join("ses_3")).unwrap();
        let procs = CString::new(base.join("ses_3/cgroup.procs").into_os_string().into_encoded_bytes()).unwrap();
        let s = Group { dir: base.join("ses_3"), procs, killed_before: 0 };
        let _ = g;
        // (A plain folder keeps the file `close` writes, so clear it as the kernel would.)
        std::thread::spawn({
            let dir = base.join("ses_3");
            move || {
                std::thread::sleep(std::time::Duration::from_millis(120));
                let _ = std::fs::remove_file(dir.join("cgroup.kill"));
            }
        });
        s.close();
        for _ in 0..100 {
            if !base.join("ses_3").exists() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(30));
        }
        assert!(!base.join("ses_3").exists());
        let _ = std::fs::remove_dir_all(&base);
    }
}
