//! Whole posts, from the articles to the files in their folder.

use std::time::Duration;

use apitorrent_fetch::Progress;
use rars::ArchiveVersion;
use rars::builder::Builder;

use super::*;
use crate::download::tests::{a_folder, account, way};
use crate::fake::{self, FakeServer, Options, Post};
use crate::finish::{Finished, clear, finish};
use crate::repair::tests::{data, with_par2};

type Files = Vec<(String, Vec<u8>)>;

/// What a film is posted as: RAR volumes, PAR2 files with `spare` blocks, and a text.
fn a_film(password: Option<&str>, spare: u32) -> (Files, Files) {
    let inside = vec![
        ("film.mkv".to_owned(), data(60_000, 1)),
        ("Subs/en.srt".to_owned(), data(900, 2)),
    ];
    let mut builder = Builder::new(ArchiveVersion::Rar50)
        .volume_size(Some(10_000))
        .password(password.map(|p| p.as_bytes().to_vec()));
    for (name, bytes) in &inside {
        builder
            .add_bytes(name.as_bytes().to_vec(), bytes.clone(), None, None)
            .unwrap();
    }
    let volumes = builder.build_volumes(None).unwrap();
    assert!(volumes.len() > 4);
    let volumes = volumes.into_iter().enumerate();
    let volumes: Files = volumes
        .map(|(n, bytes)| (format!("film.part{}.rar", n + 1), bytes))
        .collect();
    let mut post = with_par2(&volumes, spare, 1000);
    post.push(("film.nfo".to_owned(), b"about it".to_vec()));
    (post, inside)
}

struct Test {
    root: tempfile::TempDir,
    news: FakeServer,
    post: Post,
    names: Vec<String>,
    unpacking: Option<Unpacking>,
}

impl Test {
    async fn new(files: &Files) -> Self {
        let named: Vec<_> = files.iter().map(|(n, d)| (n.as_str(), &**d)).collect();
        let post = fake::post(&named, 1000);
        let news = FakeServer::start(Options::default()).await;
        news.add(&post);
        Self {
            root: tempfile::tempdir().unwrap(),
            news,
            post,
            names: files.iter().map(|(n, _)| n.clone()).collect(),
            unpacking: Some(Unpacking {
                passwords: Vec::new(),
                room: Arc::new(|_| Ok(())),
            }),
        }
    }

    /// Lose this article of a file. They count from 1.
    fn lose(&self, name: &str, article: usize) {
        let file = self.names.iter().position(|n| n == name).unwrap();
        self.news
            .set(&format!("{file}.{article}@news.example.com"), None);
    }

    fn part(&self) -> PathBuf {
        self.root.path().join("part")
    }

    async fn get(&self) -> Result<Ended, Stopped> {
        let get = Get {
            pool: Arc::new(Pool::new(vec![account(self.news.server(), 4, 0)]).hasty()),
            way: way(),
            nzb: Arc::new(self.post.nzb()),
            unpacking: self.unpacking.clone(),
            steps: Arc::default(),
        };
        let work = Work {
            part: self.part(),
            pace: Arc::new(|_| Duration::ZERO),
            progress: Arc::new(Progress::default()),
            stop: CancellationToken::new(),
        };
        get.run(&work).await
    }

    fn finish(&self, keep: bool) -> Finished {
        let dir = self.root.path().join("done");
        let done = finish(&self.part(), &self.post.nzb(), &dir, "Film", keep).unwrap();
        clear(&self.part()).unwrap();
        assert!(!self.part().exists());
        assert_eq!(files_in(&done.folder).unwrap(), sorted(&done.files));
        done
    }

    /// The names of the files that were asked for.
    fn asked(&self) -> BTreeSet<&str> {
        let ids = self.news.asked();
        let files = ids.iter().map(|id| id.trim_start_matches('<'));
        files
            .map(|id| id.split_once('.').unwrap().0.parse::<usize>().unwrap())
            .map(|n| self.names[n].as_str())
            .collect()
    }
}

fn sorted(names: &[String]) -> Vec<String> {
    let mut names = names.to_vec();
    names.sort();
    names
}

fn check(done: &Finished, files: &Files) {
    for (name, bytes) in files {
        assert!(
            fs::read(below(&done.folder, name)).unwrap() == *bytes,
            "{name}"
        );
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_whole_post_is_unpacked_and_tidied_up() {
    let (files, inside) = a_film(None, 10);
    let test = Test::new(&files).await;
    assert_eq!(test.get().await, Ok(Ended::Complete));
    let volumes = test.asked().into_iter().filter(|n| n.contains(".vol"));
    assert_eq!(volumes.count(), 0, "nothing was missing");
    let done = test.finish(false);
    assert_eq!(sorted(&done.files), ["Subs/en.srt", "film.mkv", "film.nfo"]);
    check(&done, &inside);
}

#[tokio::test(flavor = "multi_thread")]
async fn only_as_much_recovery_data_is_fetched_as_it_takes() {
    let (files, inside) = a_film(None, 40);
    let test = Test::new(&files).await;
    // An article has 1000 bytes, and so has a block.
    test.lose("film.part1.rar", 3);
    test.lose("film.part2.rar", 1);
    test.lose("film.par2", 1);
    assert_eq!(test.get().await, Ok(Ended::Complete));
    let asked = test.asked();
    let all = test.names.iter().filter(|n| n.contains(".vol"));
    assert!(asked.iter().any(|n| n.contains(".vol")));
    assert!(asked.iter().filter(|n| n.contains(".vol")).count() < all.count());
    let done = test.finish(false);
    assert_eq!(sorted(&done.files), ["Subs/en.srt", "film.mkv", "film.nfo"]);
    check(&done, &inside);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_whole_file_that_is_lost_is_rebuilt() {
    let (files, inside) = a_film(None, 30);
    let test = Test::new(&files).await;
    for article in 1..=10 {
        test.lose("film.part3.rar", article);
    }
    test.lose("film.nfo", 1);
    assert_eq!(test.get().await, Ok(Ended::Complete));
    let done = test.finish(false);
    // The text is lost, and it isn't worth failing for.
    assert_eq!(sorted(&done.files), ["Subs/en.srt", "film.mkv"]);
    check(&done, &inside);
}

#[tokio::test(flavor = "multi_thread")]
async fn too_much_is_missing() {
    let (files, inside) = a_film(None, 2);
    let test = Test::new(&files).await;
    let lost = [1, 2, 3, 4];
    for article in lost {
        test.lose("film.part2.rar", article);
    }
    let Err(Stopped::Incomplete(why)) = test.get().await else {
        panic!("it can't be repaired");
    };
    assert!(why.to_string().contains("recovery data"), "{why}");
    // They turn up after all.
    test.news.add(&test.post);
    assert_eq!(test.get().await, Ok(Ended::Complete));
    check(&test.finish(false), &inside);
}

#[tokio::test(flavor = "multi_thread")]
async fn asks_for_the_password() {
    let (files, inside) = a_film(Some("s3cret"), 4);
    let mut test = Test::new(&files).await;
    assert!(matches!(test.get().await, Err(Stopped::NeedsPassword(_))));
    test.unpacking.as_mut().unwrap().passwords = vec!["wrong".into()];
    assert!(matches!(test.get().await, Err(Stopped::NeedsPassword(_))));
    let asked = test.news.asked().len();
    test.unpacking.as_mut().unwrap().passwords = vec!["wrong".into(), "s3cret".into()];
    assert_eq!(test.get().await, Ok(Ended::Complete));
    assert_eq!(test.news.asked().len(), asked, "it was here already");
    check(&test.finish(false), &inside);
}

#[tokio::test(flavor = "multi_thread")]
async fn archives_and_par2_files_can_stay() {
    let (files, inside) = a_film(None, 4);
    let test = Test::new(&files).await;
    assert_eq!(test.get().await, Ok(Ended::Complete));
    let done = test.finish(true);
    check(&done, &inside);
    let packed: Files = files
        .iter()
        .filter(|(n, _)| !n.contains(".vol"))
        .cloned()
        .collect();
    check(&done, &packed);

    let mut test = Test::new(&files).await;
    test.unpacking = None;
    assert_eq!(test.get().await, Ok(Ended::Complete));
    let done = test.finish(false);
    assert!(done.files.contains(&"film.part1.rar".to_owned()));
    assert!(
        !done
            .files
            .iter()
            .any(|f| f.contains("par2") || f == "film.mkv")
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_damaged_archive_without_par2_says_so() {
    let (files, _) = a_film(None, 4);
    let mut files: Files = files
        .into_iter()
        .filter(|(n, _)| !n.contains("par2"))
        .collect();
    files[2].1[5_000] ^= 1;
    let test = Test::new(&files).await;
    assert!(matches!(test.get().await, Err(Stopped::CantUnpack(_))));
    // One volume isn't in the post at all.
    files.remove(1);
    let test = Test::new(&files).await;
    let Err(Stopped::CantUnpack(why)) = test.get().await else {
        panic!("it can't be unpacked");
    };
    assert!(why.to_string().contains("film.part2.rar"), "{why}");
}

#[test]
fn files_with_the_same_name_all_stay() {
    let root = tempfile::tempdir().unwrap();
    let part = root.path().join("part");
    let files: Files = ["a.rar", "b.rar", "X.txt"]
        .map(|n| (n.into(), b"1".to_vec()))
        .into();
    let nzb = a_folder(&part, &files);
    for (folder, name) in [("0", "x.txt"), ("0", "y/z"), ("1", "x.txt"), ("1", "y/z")] {
        let at = below(&part, &format!("{UNPACKED}/{folder}/{name}"));
        fs::create_dir_all(at.parent().unwrap()).unwrap();
        fs::write(at, folder).unwrap();
    }
    let done = finish(&part, &nzb, root.path(), "x", false).unwrap();
    assert_eq!(
        done.files,
        ["x.txt", "y/z", "b (2)/x.txt", "b (2)/y/z", "X (2).txt"]
    );
    assert_eq!(fs::read(below(&done.folder, "b (2)/y/z")).unwrap(), b"1");
}
