//! Network namespaces, each held by a thread that lives in it. Nothing outside them changes,
//! and they go when the threads do.

use std::path::Path;
use std::process::Command;
use std::sync::mpsc::{Sender, channel};

type Job = Box<dyn FnOnce() + Send>;

pub struct Namespace {
    /// The thread's id, which names its namespaces under `/proc`.
    thread: i32,
    jobs: Sender<Job>,
}

impl Namespace {
    pub fn new() -> Self {
        let (tell, told) = channel();
        let (jobs, work) = channel::<Job>();
        std::thread::spawn(move || {
            tell.send(enter()).unwrap();
            while let Ok(job) = work.recv() {
                job();
            }
        });
        let thread = told.recv().unwrap().expect("network namespaces need root");
        let ns = Self { thread, jobs };
        ns.ip("link set lo up");
        ns
    }

    /// Run `f` in here. Threads and processes it starts stay in here.
    pub fn run<T: Send + 'static>(&self, f: impl FnOnce() -> T + Send + 'static) -> T {
        let (tx, rx) = channel();
        self.jobs
            .send(Box::new(move || {
                let _ = tx.send(f());
            }))
            .unwrap();
        rx.recv().expect("the job panicked")
    }

    /// `ip <args>` in here.
    pub fn ip(&self, args: &str) {
        let (ok, said) = self.command("ip", args);
        assert!(ok, "ip {args}: {said}");
    }

    pub fn has_link(&self, name: &str) -> bool {
        self.command("ip", &format!("link show {name}")).0
    }

    /// A cable from `name` in here to `peer` in `to`.
    pub fn link(&self, name: &str, mac: &str, to: &Namespace, peer: &str) {
        let there = to.thread;
        self.ip(&format!(
            "link add {name} address {mac} type veth peer name {peer} netns {there}"
        ));
    }

    fn command(&self, program: &'static str, args: &str) -> (bool, String) {
        let args: Vec<String> = args.split(' ').map(str::to_owned).collect();
        self.run(move || {
            let out = Command::new(program).args(args).output().unwrap();
            let said = String::from_utf8_lossy(&out.stderr).into_owned();
            (out.status.success(), said)
        })
    }

    /// Show programs in here this namespace's interfaces in `/sys`, and one DNS server.
    /// Mounts in here are this namespace's own.
    pub fn mount_system(&self, dir: &Path, dns: &str) {
        let file = dir.join("resolv.conf");
        std::fs::write(&file, format!("nameserver {dns}\n")).unwrap();
        let mount = |args: &str| {
            let (ok, said) = self.command("mount", args);
            assert!(ok, "mount {args}: {said}");
        };
        mount("-t sysfs sysfs /sys");
        // Often a link to a file of systemd-resolved, which also lists servers per interface
        // number: those are about the machine's interfaces, not these.
        let resolved = Path::new("/run/systemd/resolve");
        let target = std::fs::canonicalize("/etc/resolv.conf").unwrap();
        if resolved.exists() {
            mount(&format!("-t tmpfs tmpfs {}", resolved.display()));
        }
        if target.starts_with(resolved) {
            self.run(move || std::fs::copy(file, target).unwrap());
        } else {
            mount(&format!("--bind {} {}", file.display(), target.display()));
        }
    }
}

/// Move this thread into new network and mount namespaces.
#[allow(unsafe_code)]
fn enter() -> std::io::Result<i32> {
    use rustix::mount::{MountPropagationFlags, mount_change};
    use rustix::thread::{UnshareFlags, unshare_unsafe};
    // SAFETY: only `FILES` could pull file descriptors from under other threads.
    unsafe { unshare_unsafe(UnshareFlags::NEWNET | UnshareFlags::NEWNS)? };
    // Mounts made in here stay in here.
    mount_change(
        "/",
        MountPropagationFlags::PRIVATE | MountPropagationFlags::REC,
    )?;
    Ok(rustix::thread::gettid().as_raw_nonzero().get())
}
