use std::fmt::Debug;
use std::time::Duration;

use super::*;
#[cfg(unix)]
use crate::system::{self, Places};
use crate::testing::Folder;

/// A machine with these files (a directory when the name ends in `/`), and copies of it.
fn machine(files: &[(&str, &str)]) -> (tempfile::TempDir, Folder, Files) {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("root");
    for (name, text) in files {
        let at = root.join(name);
        if name.ends_with('/') {
            std::fs::create_dir_all(&at).unwrap();
        } else {
            std::fs::create_dir_all(at.parent().unwrap()).unwrap();
            std::fs::write(&at, text).unwrap();
        }
    }
    let copies = Files::of_other(dir.path()).unwrap();
    let folder = Folder::new(&root);
    (dir, folder, copies)
}

fn kind_of<T: Debug>(r: io::Result<T>) -> ErrorKind {
    r.unwrap_err().kind()
}

#[tokio::test]
async fn files_that_name_other_files_are_followed() {
    let (_dir, m, files) = machine(&[("a", "/b"), ("b", "/sub/c"), ("sub/c", "found")]);
    let read = |files: &Files| {
        let mut at = "/a".to_owned();
        for _ in 0..2 {
            at = files.read_to_string(Path::new(&at)).unwrap_or(at);
        }
        files.read_to_string(Path::new(&at)).ok()
    };
    assert_eq!(
        files.look(&m, read).await.unwrap().as_deref(),
        Some("found")
    );
    // What is known isn't asked for again, and is as it was.
    let asked = m.asked();
    std::fs::write(m.root.join("sub/c"), "changed").unwrap();
    assert_eq!(
        files.look(&m, read).await.unwrap().as_deref(),
        Some("found")
    );
    assert_eq!(m.asked(), asked);
}

#[tokio::test]
async fn it_says_what_is_there_and_what_is_not() {
    let (_dir, m, files) = machine(&[("d/f", "text"), ("d/e/", "")]);
    files
        .look(&m, |f| {
            let p = Path::new;
            let _ = (
                f.metadata(p("/d/f")),
                f.read_dir(p("/d")),
                f.read(p("/d/e")),
                f.read(p("/d/f")),
            );
            let _ = (f.read(p("/no")), f.metadata(p("/no")), f.read_dir(p("/no")));
        })
        .await
        .unwrap();
    let p = Path::new;
    assert!(files.is_file(p("/d/f")) && !files.is_dir(p("/d/f")));
    assert_eq!(files.metadata(p("/d/f")).unwrap().size, 4);
    assert!(files.written_at(p("/d/f")).is_some());
    assert!(files.starts_with(p("/d/f"), b't') && !files.starts_with(p("/d/f"), b'e'));
    let mut names: Vec<_> = files.read_dir(p("/d")).unwrap();
    names.sort_by(|a, b| a.name.cmp(&b.name));
    assert_eq!(names[0].path, p("/d/e"));
    assert_eq!(names[1].name, "f");
    assert_eq!(kind_of(files.read(p("/no"))), ErrorKind::NotFound);
    assert_eq!(kind_of(files.metadata(p("/no"))), ErrorKind::NotFound);
    assert_eq!(kind_of(files.read_dir(p("/no"))), ErrorKind::NotFound);
    assert!(files.read(p("/d/e")).is_err());
    // From the list of /d, without asking. What isn't a path there is nowhere.
    let asked = m.asked();
    assert_eq!(kind_of(files.read(p("/d/no/deeper"))), ErrorKind::NotFound);
    assert!(files.is_dir(p("/d//./e/")));
    assert_eq!(kind_of(files.read(p("relative"))), ErrorKind::NotFound);
    files.look(&m, |_| ()).await.unwrap();
    assert_eq!(m.asked(), asked);
}

#[tokio::test]
async fn many_files_of_one_folder_cost_one_question() {
    let names: Vec<String> = (0..200).map(|n| format!("data/{n}")).collect();
    let all: Vec<(&str, &str)> = names.iter().map(|n| (n.as_str(), "x")).collect();
    let (_dir, m, files) = machine(&all);
    let there = files
        .look(&m, |f| {
            (0..300)
                .filter(|n| f.exists(Path::new(&format!("/data/{n}"))))
                .count()
        })
        .await
        .unwrap();
    assert_eq!(there, 200);
    assert_eq!(m.asked(), 1);
}

/// A database and its log have to be of one moment.
#[tokio::test]
async fn files_that_belong_together_are_copied_until_they_are_steady() {
    let (dir, m, files) = machine(&[("db", "one"), ("db-log", "two")]);
    let both = |f: &Files| {
        let copy = f.together(Path::new("/db"), &["-log", "-none"])?.unwrap();
        let mut log = copy.clone().into_os_string();
        log.push("-log");
        Ok::<_, io::Error>(std::fs::read_to_string(copy)? + &std::fs::read_to_string(log)?)
    };
    *m.busy.lock().unwrap() = Some(("/db-log".to_owned(), 2));
    assert_eq!(files.look(&m, both).await.unwrap().unwrap(), "onetwo++");

    *m.busy.lock().unwrap() = Some(("/db-log".to_owned(), 99));
    let again = Files::of_other(dir.path()).unwrap();
    let e = again.look(&m, both).await.unwrap().unwrap_err();
    assert!(e.to_string().contains("kept changing"), "{e}");
}

#[tokio::test]
async fn a_broken_connection_ends_it() {
    let (_dir, m, files) = machine(&[("a", "x")]);
    m.lost.store(true, Ordering::Relaxed);
    let read = |f: &Files| f.read(Path::new("/a")).is_ok();
    assert!(matches!(
        files.look(&m, read).await,
        Err(LookError::Machine(MachineError::Lost(_)))
    ));
    // It wasn't taken for an answer.
    m.lost.store(false, Ordering::Relaxed);
    assert!(files.look(&m, read).await.unwrap());
}

/// The copies hold passwords.
#[cfg(unix)]
#[tokio::test]
async fn copies_are_private_and_go_away() {
    use std::os::unix::fs::PermissionsExt as _;
    let (dir, m, files) = machine(&[("a", "secret")]);
    let copy = files
        .look(&m, |f| f.together(Path::new("/a"), &[]))
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    let folder = copy.parent().unwrap().to_path_buf();
    assert_eq!(folder.parent().unwrap(), dir.path());
    let mode = std::fs::metadata(&folder).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o700);
    drop(files);
    assert!(!folder.exists());
}

#[cfg(unix)]
#[tokio::test]
async fn links_are_resolved_as_they_are_there() {
    use std::os::unix::fs::symlink;
    let (_dir, m, files) = machine(&[("srv/client/f", "x"), ("home/", "")]);
    symlink("../srv", m.root.join("home/a")).unwrap();
    symlink("/home/a/client", m.root.join("home/b")).unwrap();
    symlink("/home/round", m.root.join("home/round")).unwrap();
    let resolved = |path: &'static str| {
        let (m, files) = (&m, &files);
        async move {
            let to = files.look(m, |f| f.canonical(Path::new(path))).await;
            to.unwrap().to_str().unwrap().to_owned()
        }
    };
    assert_eq!(resolved("/home/b/f").await, "/srv/client/f");
    assert_eq!(resolved("/srv/client").await, "/srv/client");
    assert_eq!(resolved("/home/round/x").await, "/home/round/x");
    assert_eq!(resolved("/nowhere/x").await, "/nowhere/x");
}

/// A Linux machine with qBittorrent's files at `/home/me`, seen by the account `me`.
#[cfg(unix)]
mod a_client_there {
    use super::*;
    use crate::qbittorrent::discover::{Install, discover, places_there};
    use crate::remote::Installation as _;
    use crate::system::{Running, There};
    use rustix::process::getuid;

    const CONFIG: &str = "/home/me/.config/qBittorrent";

    fn status(pid: u32, uid: u32) -> String {
        format!("Name:\tx\nPid:\t{pid}\nUid:\t{uid}\t{uid}\t{uid}\t{uid}\n")
    }

    /// `more` are its processes besides our own, 50.
    fn linux(more: &[(u32, &str)]) -> (tempfile::TempDir, Folder, Files) {
        let me = getuid().as_raw();
        let (dir, m, files) = machine(&[
            (
                "home/me/.config/qBittorrent/qBittorrent.conf",
                "[Preferences]\nWebUI\\Port=81\n",
            ),
            ("home/me/.local/share/qBittorrent/BT_backup/", ""),
            ("etc/passwd", &format!("me:x:{me}:{me}::/home/me:/bin/sh\n")),
            ("proc/self/status", &status(50, me)),
            ("proc/50/status", &status(50, me)),
            ("proc/50/cmdline", "sftp-server\0"),
        ]);
        for (pid, command) in more {
            let at = m.root.join(format!("proc/{pid}"));
            std::fs::create_dir_all(&at).unwrap();
            std::fs::write(at.join("cmdline"), command).unwrap();
            std::fs::write(at.join("status"), status(*pid, me)).unwrap();
            std::fs::write(at.join("environ"), "HOME=/home/me\0").unwrap();
        }
        (dir, m, files)
    }

    fn there(files: &Files) -> Places {
        places_there(&There {
            files: files.clone(),
            home: PathBuf::from("/home/me"),
        })
    }

    async fn running(m: &Folder, files: &Files) -> Running {
        let look = files.look(m, |f| {
            let (places, dir) = (there(f), Path::new(CONFIG));
            let install = Install::locate(f, dir);
            <Install as crate::remote::Installation>::running(&places, install.as_ref(), dir)
        });
        look.await.unwrap()
    }

    #[tokio::test]
    async fn it_is_found_with_its_process() {
        let (_dir, m, files) = linux(&[(1, "/sbin/init\0"), (7, "/usr/bin/qbittorrent-nox\0")]);
        let found = files.look(&m, |f| discover(&there(f))).await.unwrap();
        let [f] = &found[..] else { panic!("{found:?}") };
        assert_eq!(f.config_dir, Path::new(CONFIG));
        assert_eq!(
            (f.running, f.name.as_str(), f.torrents),
            (true, "me", Some(0))
        );
        assert!(matches!(running(&m, &files).await, Running::Yes(_)));
        assert!(
            Install::locate(&files, Path::new(CONFIG))
                .unwrap()
                .has_torrents()
        );
    }

    /// "Not running" only when it would have been seen.
    #[tokio::test]
    async fn it_counts_as_closed_only_when_that_is_certain() {
        for (first, certain) in [
            (Some("/sbin/init\0splash\0"), true),
            (Some("/usr/lib/systemd/systemd\0--system\0"), true),
            // Processes of others are hidden, and the folder is ours.
            (None, true),
            // A container with only the SSH server in it.
            (Some("/usr/sbin/sshd\0-D\0"), false),
            (Some("/init\0"), false),
        ] {
            let more: Vec<_> = first.iter().map(|&c| (1, c)).collect();
            let (_dir, m, files) = linux(&more);
            let is = running(&m, &files).await;
            assert_eq!(matches!(is, Running::No), certain, "{first:?}: {is:?}");
            assert_eq!(matches!(is, Running::Maybe), !certain, "{first:?}: {is:?}");
        }

        // No processes are shown, ours neither.
        let (_dir, m, files) = linux(&[(1, "/sbin/init\0")]);
        std::fs::remove_file(m.root.join("proc/50/cmdline")).unwrap();
        std::fs::remove_file(m.root.join("proc/50/status")).unwrap();
        std::fs::remove_dir(m.root.join("proc/50")).unwrap();
        assert!(matches!(running(&m, &files).await, Running::Maybe));
        let (_dir, m, files) = machine(&[(&format!("{}/qBittorrent.conf", &CONFIG[1..]), "")]);
        assert!(matches!(running(&m, &files).await, Running::Maybe));
    }

    /// Another user's folder, where only our own processes are shown.
    #[tokio::test]
    async fn a_hidden_process_may_be_another_users() {
        let (_dir, m, files) = linux(&[]);
        let other = getuid().as_raw() + 1;
        std::fs::write(m.root.join("proc/self/status"), status(50, other)).unwrap();
        assert!(matches!(running(&m, &files).await, Running::Maybe));
    }

    #[tokio::test]
    async fn locks_there_say_nothing() {
        let (_dir, m, files) = linux(&[]);
        std::fs::write(m.root.join(&CONFIG[1..]).join("lockfile"), "").unwrap();
        let held = files
            .look(&m, |f| {
                system::lock_held(f, &Path::new(CONFIG).join("lockfile"))
            })
            .await
            .unwrap();
        assert_eq!(held, None);
    }
}

/// Runs take their time in a thread of their own, so others go on meanwhile.
#[tokio::test]
async fn reading_does_not_hold_up_others() {
    let (_dir, m, files) = machine(&[]);
    let slow = files.look(&m, |_| std::thread::sleep(Duration::from_millis(300)));
    let quick = tokio::time::sleep(Duration::from_millis(10));
    tokio::select! {
        biased;
        r = slow => panic!("it held up the other: {r:?}"),
        () = quick => {}
    }
}
