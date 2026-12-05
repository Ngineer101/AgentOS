//! The memory groups against the real kernel. Needs a group handed to this
//! process, so it only runs when asked for, as a service would run the host:
//!
//! ```sh
//! bin=$(cargo test -p agenthost-host --test cgroups_real --no-run --message-format=json \
//!   | sed -n 's/.*"executable":"\([^"]*cgroups_real[^"]*\)".*/\1/p')
//! systemd-run --user --wait --pipe -p Delegate=yes -p OOMPolicy=continue \
//!   -E AGENTHOST_CGROUPS=1 -E AGENTHOST_TEST_CGROUPS=1 \
//!   -E AGENTHOST_SESSION_MEMORY_MAX=200M -E AGENTHOST_SESSION_SWAP_MAX=0 "$bin" --nocapture
//! ```
#![cfg(target_os = "linux")]

use agenthost_host::cgroups;
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::process::Command;

fn group_of(pid: u32) -> String {
    std::fs::read_to_string(format!("/proc/{pid}/cgroup")).unwrap().trim().to_string()
}

#[test]
fn a_session_that_eats_the_memory_is_stopped_alone() {
    if std::env::var("AGENTHOST_TEST_CGROUPS").ok().as_deref() != Some("1") {
        eprintln!("skipped: needs a delegated group (see the top of this file)");
        return;
    }
    let before = group_of(std::process::id());
    cgroups::init();
    let mine = group_of(std::process::id());
    assert_eq!(mine, format!("{before}/host"), "the host did not move into its own group");

    let run = |group: &cgroups::Group, script: &str| {
        let g = group.clone();
        let mut cmd = Command::new("python3");
        cmd.args(["-c", script]);
        unsafe {
            cmd.pre_exec(move || {
                g.join();
                Ok(())
            });
        }
        cmd.spawn().unwrap()
    };

    // A session within its ceiling (200 MB here) runs, in its own group.
    let hungry = cgroups::session("ses_hungry").expect("no session group");
    let modest = cgroups::session("ses_modest").expect("no session group");
    let mut ok = run(&modest, "import time; a = bytearray(b'x') * 20_000_000; time.sleep(3)");
    assert_eq!(group_of(ok.id()), format!("{before}/ses_modest"));

    // One that takes 600 MB is stopped by the kernel.
    let mut big = run(&hungry, "import time; a = bytearray(b'x') * 600_000_000; time.sleep(30)");
    assert_eq!(group_of(big.id()), format!("{before}/ses_hungry"));
    let status = big.wait().unwrap();
    assert_eq!(status.signal(), Some(libc::SIGKILL), "the hungry one was not killed: {status:?}");
    assert!(hungry.ran_out_of_memory());

    // The other session and the host were left alone.
    assert!(!modest.ran_out_of_memory());
    assert!(ok.wait().unwrap().success(), "the modest session was stopped too");
    assert_eq!(group_of(std::process::id()), mine);

    // A shared group has no ceiling.
    let shared = cgroups::shared("commands").expect("no shared group");
    let mut free = run(&shared, "a = bytearray(b'x') * 300_000_000");
    assert!(free.wait().unwrap().success());

    // Closing stops what is left in a group and removes it.
    let mut left = run(&modest, "import time; time.sleep(60)");
    modest.close();
    assert_eq!(left.wait().unwrap().signal(), Some(libc::SIGKILL));
    hungry.close();
    shared.close();
    let base = format!("/sys/fs/cgroup{}", before.trim_start_matches("0::"));
    for _ in 0..60 {
        if !std::path::Path::new(&base).join("ses_modest").exists() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    for name in ["ses_modest", "ses_hungry", "commands"] {
        assert!(!std::path::Path::new(&base).join(name).exists(), "{name} is still there");
    }
    eprintln!("ok: in {before}");
}
