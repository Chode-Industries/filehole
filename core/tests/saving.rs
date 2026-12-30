//! Names from strangers, and files that must never be harmed.
use hole_core::disk::*;
use hole_core::engine::*;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering::SeqCst};
use std::sync::Arc;

const STRAIGHT: bool = true;
const SEALED: bool = false;

struct Dir(PathBuf);
impl Dir { fn new() -> Dir { static N: AtomicU64 = AtomicU64::new(0); let p = std::env::temp_dir().join(format!("hole-save-{}-{}", std::process::id(), N.fetch_add(1, SeqCst))); fs::create_dir_all(&p).unwrap(); Dir(p) } }
impl Drop for Dir { fn drop(&mut self) { let _ = fs::remove_dir_all(&self.0); } }

fn one(s: &str) -> String { safe_paths(&[vec![s.into()]])[0][0].clone() }
fn all(p: &[&[&str]]) -> Vec<String> { safe_paths(&p.iter().map(|p| p.iter().map(|s| s.to_string()).collect()).collect::<Vec<_>>()).iter().map(|p| p.join("/")).collect() }
fn files(list: &[(&str, u64)]) -> Vec<(Vec<String>, u64)> { list.iter().map(|(p, n)| (p.split('/').map(String::from).collect(), *n)).collect() }
fn names(p: &Path) -> Vec<String> { let mut v: Vec<String> = fs::read_dir(p).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect(); v.sort(); v }

/// Writes everything, piece by piece, from `data`.
fn fill(s: &DiskSink, data: &[u8]) {
    s.prepare().unwrap(); s.begin(&[], data.len() as u64).unwrap();
    for (i, c) in data.chunks(PIECE).enumerate() { s.write(i as u32, c).unwrap() }
}

#[test]
fn names_that_mean_something_else() {
    for (from, to) in [
        ("a.txt", "a.txt"), ("..", "__"), (".", "_"), ("", "_"), ("../../x", ".._.._x"), ("C:\\x", "C__x"), ("/etc/passwd", "_etc_passwd"), ("a\0b\nc", "a_b_c"), ("a. . ", "a____"), ("name.", "name_"),
        ("CON", "_CON"), ("con.txt", "_con.txt"), ("Aux.tar.gz", "_Aux.tar.gz"), ("COM1", "_COM1"), ("com¹.log", "_com¹.log"), ("LPT9 .txt", "_LPT9 .txt"), ("CONIN$", "_CONIN$"), ("COM10", "COM10"), ("console", "console"), ("nul", "_nul"),
        ("photo\u{202e}gpj.exe", "photogpj.exe"), ("\u{200b}\u{feff}", "_"), ("a\u{ad}b", "ab"), ("a:stream", "a_stream"), (".hidden", ".hidden"), ("naïve 😀.txt", "naïve 😀.txt"), ("what?*|<>\"", "what______"),
    ] { assert_eq!(one(from), to, "{from:?}") }
}

#[test]
fn very_long_names_keep_their_ending() {
    let n = one(&format!("{}.jpeg", "é".repeat(400)));
    assert!(n.len() <= 235 && n.ends_with(".jpeg"), "{}", n.len());
    assert!(one(&".".repeat(5000)).len() <= 235);
    assert!(one(&format!("a.{}", "b".repeat(900))).len() <= 235);
    let deep: Vec<String> = (0..100).map(|k| format!("{k}{}", "x".repeat(200))).collect();
    let p = safe_paths(&[deep.clone(), deep]);
    assert!(p[0].join("/").len() < 900 && p[0] != p[1]);
}

#[test]
fn names_that_clash() {
    assert_eq!(all(&[&["a.txt"], &["A.TXT"], &["a.txt"], &["a (2).txt"]]), ["a.txt", "A (2).TXT", "a (3).txt", "a (2) (2).txt"]);
    // A file can't have the name of a folder.
    assert_eq!(all(&[&["x"], &["x", "y"], &["X", "Y"]]), ["x (2)", "x/y", "X/Y (2)"]);
    let many: Vec<Vec<String>> = vec![vec!["same".into()]; 100_000];
    let t = std::time::Instant::now();
    let safe = safe_paths(&many);
    assert_eq!(safe.iter().collect::<std::collections::HashSet<_>>().len(), many.len());
    assert!(t.elapsed().as_secs() < 5);
}

/// Whatever comes in: safe on every system, no two alike, and doing it again changes nothing.
#[test]
fn any_name_at_all() {
    let mut x = 12345u64;
    let mut next = || { x ^= x << 13; x ^= x >> 7; x ^= x << 17; x };
    let odd: Vec<char> = "./\\:*?\"<>| \0\n\u{7f}aAcoOnNuULlpPtT1$é\u{202e}\u{200d}ſK\u{fe0f}".chars().collect();
    let paths: Vec<Vec<String>> = (0..20_000).map(|_| (0..1 + next() % 4).map(|_| (0..next() % 6).map(|_| odd[next() as usize % odd.len()]).collect()).collect()).collect();
    let safe = safe_paths(&paths);
    let low: std::collections::HashSet<String> = safe.iter().map(|p| p.join("/").to_lowercase()).collect();
    assert_eq!(low.len(), paths.len());
    for p in safe.iter() {
        for s in p {
            assert!(!s.is_empty() && s.len() <= 255 && !s.ends_with(['.', ' ']) && !s.chars().any(|c| c.is_control() || "<>:\"/\\|?*".contains(c)), "{s:?}");
            let stem = s.split('.').next().unwrap().trim_end().to_lowercase();
            assert!(!["con", "prn", "aux", "nul", "com1", "lpt1"].contains(&stem.as_str()), "{s:?}");
        }
        for k in 1..p.len() { assert!(!low.contains(&p[..k].join("/").to_lowercase())) }
        assert_eq!(&safe_paths(std::slice::from_ref(p))[0], p);
    }
}

#[test]
fn never_over_anything() { for how in [STRAIGHT, SEALED] { never_over_anything_(how) } }
fn never_over_anything_(how: bool) {
    let d = Dir::new();
    fs::write(d.0.join("a.txt"), "mine").unwrap();
    fs::write(d.0.join("a (2).txt.part"), "mine too").unwrap();
    // Another length, the same length, and one that shows up while we're at it.
    for (k, text) in ["longer", "four"].iter().enumerate() {
        let s = DiskSink::new(&d.0, "whatever", true, &files(&[("a.txt", text.len() as u64)]), how);
        fill(&s, text.as_bytes());
        assert_eq!(s.renamed(), 1);
        assert_eq!(fs::read_to_string(d.0.join(format!("a ({}).txt", k + 2))).unwrap(), *text);
        assert!(s.place().ends_with(&format!("a ({}).txt", k + 2)));
    }
    let s = DiskSink::new(&d.0, "b", true, &files(&[("b.txt", 3)]), how);
    s.prepare().unwrap(); s.begin(&[], 3).unwrap();
    fs::write(d.0.join("b.txt"), "someone else").unwrap();
    s.write(0, b"new").unwrap();
    assert_eq!((fs::read_to_string(d.0.join("b.txt")).unwrap().as_str(), fs::read_to_string(d.0.join("b (2).txt")).unwrap().as_str()), ("someone else", "new"));
    assert_eq!(fs::read_to_string(d.0.join("a.txt")).unwrap(), "mine");
    assert_eq!(fs::read_to_string(d.0.join("a (2).txt.part")).unwrap(), "mine too");
}

#[test]
fn a_folder_that_is_there_already() { for how in [STRAIGHT, SEALED] { a_folder_that_is_there_already_(how) } }
fn a_folder_that_is_there_already_(how: bool) {
    let d = Dir::new();
    fs::create_dir(d.0.join("stuff")).unwrap(); fs::write(d.0.join("stuff/other"), "x").unwrap();
    let s = DiskSink::new(&d.0, "stuff", false, &files(&[("a", 1), ("b/c", 1), ("empty", 0)]), how);
    fill(&s, b"12");
    assert_eq!(names(&d.0), ["stuff", "stuff (2)"]);
    assert_eq!(names(&d.0.join("stuff (2)")), ["a", "b", "empty"]);
    // The same files again: what's there is right, so nothing new is made.
    let s = DiskSink::new(&d.0.join("stuff (2)"), "b", false, &files(&[("c", 1)]), how);
    assert!(s.prepare().unwrap());
    assert_eq!(s.old(0), Some(b"2".to_vec()));
    s.begin(&[1], 1).unwrap();
    assert_eq!(names(&d.0.join("stuff (2)")), ["a", "b", "empty"]);
}

/// Files that end like unfinished ones themselves don't get in the way of unfinished ones.
#[test]
fn files_called_like_unfinished_ones() { for how in [STRAIGHT, SEALED] { files_called_like_unfinished_ones_(how) } }
fn files_called_like_unfinished_ones_(how: bool) {
    let d = Dir::new();
    let s = DiskSink::new(&d.0, "s", false, &files(&[("a", PIECE as u64), ("a.filehole", PIECE as u64), ("a.filehole.filehole", 5)]), how);
    let data: Vec<u8> = (0..2 * PIECE + 5).map(|i| (i / 999) as u8).collect();
    s.prepare().unwrap(); s.begin(&[], data.len() as u64).unwrap();
    for i in [2, 0, 1] { s.write(i, &data[i as usize * PIECE..data.len().min((i as usize + 1) * PIECE)]).unwrap() }
    assert_eq!(names(&d.0.join("s")), ["a", "a.filehole", "a.filehole.filehole"]);
    assert_eq!(s.renamed(), 0);
    assert!(fs::read(d.0.join("s/a")).unwrap() == data[..PIECE] && fs::read(d.0.join("s/a.filehole")).unwrap() == data[PIECE..2 * PIECE]);
}

#[test]
fn stop_leaves_only_what_is_finished() {
    let d = Dir::new();
    fs::create_dir(d.0.join("s")).unwrap(); // empty, and not ours
    let n = PIECE as u64;
    let s = DiskSink::new(&d.0, "s", false, &files(&[("done", n), ("x/y/half", 2 * n), ("z/later", n)]), STRAIGHT);
    s.prepare().unwrap(); s.begin(&[], 4 * n).unwrap();
    s.write(0, &vec![1; PIECE]).unwrap(); s.write(1, &vec![2; PIECE]).unwrap();
    assert_eq!(names(&d.0.join("s/x/y")), ["half.filehole"]);
    assert_eq!(s.load(1).unwrap().unwrap(), vec![2; PIECE]); // can be passed on already
    assert!(s.load(2).unwrap().is_none());
    s.stop();
    assert_eq!(names(&d.0.join("s")), ["done"]);
    assert!(s.write(2, &vec![2; PIECE]).is_err() && s.load(0).unwrap().is_none());
}

/// Someone edits a finished file while we're passing it on: nobody gets the wrong bytes.
#[test]
fn a_finished_file_that_changes_is_not_passed_on() { for how in [STRAIGHT, SEALED] { a_finished_file_that_changes_is_not_passed_on_(how) } }
fn a_finished_file_that_changes_is_not_passed_on_(how: bool) {
    let d = Dir::new();
    let s = DiskSink::new(&d.0, "s", true, &files(&[("f", 2 * PIECE as u64)]), how);
    fill(&s, &vec![3; 2 * PIECE]);
    assert!(s.load(1).unwrap().is_some());
    fs::write(d.0.join("f"), vec![4; 2 * PIECE + 1]).unwrap();
    assert!(s.load(1).unwrap().is_none());
}

#[cfg(unix)]
#[test]
fn links_lead_nowhere() { for how in [STRAIGHT, SEALED] { links_lead_nowhere_(how) } }
#[cfg(unix)]
fn links_lead_nowhere_(how: bool) {
    use std::os::unix::fs::symlink;
    let (d, out) = (Dir::new(), Dir::new());
    // Receiving: a link where a folder should be.
    fs::create_dir(d.0.join("s")).unwrap(); fs::write(d.0.join("s/a"), "1").unwrap();
    symlink(&out.0, d.0.join("s/dir")).unwrap(); symlink(out.0.join("new"), d.0.join("s/f")).unwrap();
    let s = DiskSink::new(&d.0, "s", false, &files(&[("a", 1), ("dir/evil", 1), ("f", 1)]), how);
    assert!(s.prepare().unwrap()); s.begin(&[], 3).unwrap();
    assert!(s.write(0, b"123").is_err());
    assert!(names(&out.0).is_empty());
    let s = DiskSink::new(&d.0, "s", false, &files(&[("a", 1), ("f", 1)]), how);
    s.prepare().unwrap(); s.begin(&[], 2).unwrap(); s.write(0, b"12").unwrap();
    assert!(names(&out.0).is_empty());
    assert_eq!(fs::read(d.0.join("s/f (2)")).unwrap(), b"2");
    // Sending: links inside a folder are left out, one that was picked is followed.
    fs::write(out.0.join("secret"), "s").unwrap();
    symlink(out.0.join("secret"), d.0.join("s/l1")).unwrap(); symlink(&d.0, d.0.join("s/loop")).unwrap();
    let src = Source::gather(&[d.0.join("s")]).unwrap();
    assert_eq!(src.files.iter().map(|f| f.path.join("/")).collect::<Vec<_>>(), ["a", "f (2)"]);
    assert_eq!(src.skipped, 4);
    let src = Source::gather(&[d.0.join("s/l1")]).unwrap();
    assert!(src.one && src.name == "secret");
}

#[test]
fn what_is_offered() {
    let d = Dir::new();
    fs::create_dir_all(d.0.join("pics/deep")).unwrap(); fs::create_dir(d.0.join("none")).unwrap();
    for (n, b) in [("pics/b", "bb"), ("pics/deep/a", "aaa"), ("pics/.DS_Store", "x"), ("pics/empty", ""), ("one.txt", "1")] { fs::write(d.0.join(n), b).unwrap() }
    let s = Source::gather(&[d.0.join("pics")]).unwrap();
    assert_eq!((s.name.as_str(), s.one, s.total, s.count()), ("pics", false, 5, 1));
    assert_eq!(s.load(0).unwrap().unwrap(), b"bbaaa");
    let s = Source::gather(&[d.0.join("one.txt"), d.0.join("pics"), d.0.join("pics")]).unwrap();
    assert_eq!((s.name.as_str(), s.one, s.files.len()), ("one.txt and 1 more", false, 4));
    let mut s = Source::gather(&[d.0.join("one.txt")]).unwrap();
    assert!(s.one);
    s.set_pad(true);
    let b = s.load(0).unwrap().unwrap();
    assert!(s.pad == 262143 && b.len() == 262144 && b[0] == b'1' && b[1..].iter().all(|b| *b == 0));
    assert_eq!(Source::gather(&[d.0.join("none")]).err(), Some(Trouble::new(Kind::Nothing)));
    let gone = Source::gather(&[d.0.join("not there")]).err().unwrap();
    assert!(gone.kind == Kind::CantRead && !gone.to_string().contains("not there"));
}

/// Pieces at the far end of a 100 GB file, without 100 GB.
#[cfg(unix)]
#[test]
fn a_very_big_file() {
    use std::os::unix::fs::MetadataExt;
    let d = Dir::new();
    let n = 100_000_000_001u64;
    let s = DiskSink::new(&d.0, "s", true, &files(&[("big", n)]), STRAIGHT);
    let last = piece_count(n) - 1;
    s.prepare().unwrap(); s.begin(&[], n).unwrap();
    s.write(last, &vec![9; (n - last as u64 * PIECE as u64) as usize]).unwrap(); s.write(90_000, &vec![8; PIECE]).unwrap();
    let m = fs::metadata(d.0.join("big.filehole")).unwrap();
    assert!(m.len() == n && m.blocks() * 512 < 4 << 20);
    assert_eq!(s.load(90_000).unwrap().unwrap(), vec![8; PIECE]);
}

/// A real disk that's really full: `HOLE_SMALL_DISK=/a/small/disk cargo test --test saving full -- --ignored`
#[test]
#[ignore]
fn a_full_disk() {
    let d = PathBuf::from(std::env::var("HOLE_SMALL_DISK").unwrap());
    let s: Arc<DiskSink> = DiskSink::new(&d, "s", false, &files(&[("a", 1000), ("big", 1 << 30)]), STRAIGHT);
    s.prepare().unwrap(); s.begin(&[], (1 << 30) + 1000).unwrap();
    let e = (0..4096).find_map(|i| s.write(i, &vec![1; PIECE]).err());
    assert_eq!(e, Some(Trouble::at(Kind::Full, 1)));
    s.stop();
    assert_eq!(names(&d.join("s")), ["a"]);
}

/// A file that was there already and is right, until somebody swaps or removes it.
#[test]
fn a_file_we_relied_on_is_gone() { for how in [STRAIGHT, SEALED] { a_file_we_relied_on_is_gone_(how) } }
fn a_file_we_relied_on_is_gone_(how: bool) {
    for swapped in [false, true] {
        let d = Dir::new();
        let data = vec![5u8; PIECE + 10];
        fs::create_dir_all(d.0.join("s")).unwrap(); fs::write(d.0.join("s/a"), &data).unwrap();
        let s = DiskSink::new(&d.0, "s", false, &files(&[("a", data.len() as u64)]), how);
        assert!(s.prepare().unwrap()); assert!(s.old(0).unwrap() == data[..PIECE] && s.old(1).unwrap() == data[PIECE..]);
        fs::remove_file(d.0.join("s/a")).unwrap();
        if swapped { fs::write(d.0.join("s/a"), vec![6u8; data.len() - 1]).unwrap() }
        assert_eq!(s.begin(&[3], data.len() as u64).unwrap_err().kind, Kind::Moved);
        // Looked at again, there's nothing of ours: it's fetched, and the other file stays.
        s.prepare().unwrap(); s.begin(&[0], data.len() as u64).unwrap(); fill(&s, &data);
        assert!(fs::read(d.0.join(if swapped { "s/a (2)" } else { "s/a" })).unwrap() == data);
    }
}

/// Two people write to a file that was partly there. The part that was right is never lost.
#[test]
fn two_at_once_on_a_file_that_was_there() { for how in [STRAIGHT, SEALED] { two_at_once_on_a_file_that_was_there_(how) } }
fn two_at_once_on_a_file_that_was_there_(how: bool) {
    for round in 0..200u8 {
        let d = Dir::new();
        let n = 6 * PIECE;
        let new: Vec<u8> = (0..n).map(|k| (k / 1000) as u8 ^ round).collect();
        let mut old = new.clone(); for i in [1, 4] { old[i * PIECE] ^= 1 }
        fs::create_dir_all(d.0.join("s")).unwrap(); fs::write(d.0.join("s/a"), &old).unwrap();
        let s = DiskSink::new(&d.0, "s", false, &files(&[("a", n as u64)]), how);
        s.prepare().unwrap(); s.begin(&[0], n as u64).unwrap();
        let go = std::sync::Barrier::new(3);
        std::thread::scope(|t| for w in 0..3 { let (s, new, go) = (&s, &new, &go); t.spawn(move || { go.wait(); for i in (w..6).step_by(3) { s.write(i as u32, &new[i * PIECE..(i + 1) * PIECE]).unwrap() } }); });
        assert!(fs::read(d.0.join("s/a (2)")).unwrap() == new && fs::read(d.0.join("s/a")).unwrap() == old);
    }
}

/// Another program's unfinished download isn't touched, however much it looks like ours.
#[test]
fn someone_elses_part_file() { for how in [STRAIGHT, SEALED] { someone_elses_part_file_(how) } }
fn someone_elses_part_file_(how: bool) {
    let d = Dir::new();
    let data = vec![7u8; 2 * PIECE];
    let mut theirs = data.clone(); theirs[PIECE] = 1;
    fs::write(d.0.join("a.part"), &theirs).unwrap();
    let s = DiskSink::new(&d.0, "a", true, &files(&[("a", data.len() as u64)]), how);
    assert!(!s.prepare().unwrap()); s.begin(&[0], data.len() as u64).unwrap(); s.write(0, &data[..PIECE]).unwrap(); s.stop();
    assert_eq!(names(&d.0), ["a.part"]); assert!(fs::read(d.0.join("a.part")).unwrap() == theirs);
}

/// Every name anyone thought of, and a lot nobody did: what we make of them always gets past the guard, and none is replaced by "file 1".
#[test]
fn both_lists_agree() {
    let nasty = ["", ".", "..", "a.", "a ", "C:\\windows", "\\\\srv\\share", "//srv/x", "\\\\?\\C:\\x", "a:b", "a\0b", "a\u{1f}b", "a\u{200b}b", "a\u{202e}b", "a\u{feff}b", "con", "CON.txt", "nul .x", "com1", "COM\u{b9}", "lpt\u{b2}.a", "conin$", "CONOUT$.log", "PROGRA~1", "a~12.txt", "x~1234", "x~12345", "e\u{301}", "\u{e9}", "\u{3a3}igma", "\u{3c2}igma", "\u{3c3}igma", "~1", "...", " ", "a\nb", "\u{fb01}", "\u{212b}", "A\u{30a}"];
    for a in nasty { for b in nasty {
        let out = all(&[&[a, b], &[b, a], &[a], &[b], &[&format!("{a}{b}")]]);
        assert!(!out.iter().any(|p| p.starts_with("file ")), "{a:?} {b:?}: {out:?}");
    } }
    assert_eq!(one("PROGRA~1"), "PROGRA-1"); assert_eq!(one("notes~final.txt"), "notes~final.txt"); assert_eq!(one("e\u{301}.txt"), "\u{e9}.txt");
    assert_eq!(all(&[&["e\u{301}"], &["\u{e9}"], &["\u{c9}"]]), ["\u{e9}", "\u{e9} (2)", "\u{c9} (3)"]);
}

// ---------- encrypted until they're whole ----------

fn contains(hay: &[u8], needle: &[u8]) -> bool { hay.windows(needle.len()).any(|w| w == needle) }
fn everything(p: &Path) -> Vec<(String, Vec<u8>)> {
    let mut out = vec![];
    for e in fs::read_dir(p).unwrap() { let e = e.unwrap(); let n = e.file_name().into_string().unwrap(); if e.file_type().unwrap().is_dir() { out.push((n.clone(), vec![])); out.extend(everything(&e.path()).into_iter().map(|(m, b)| (format!("{n}/{m}"), b))) } else { out.push((n, fs::read(e.path()).unwrap_or_default())) } }
    out.sort(); out
}

/// Pulling the plug at any moment leaves neither names nor contents.
#[test]
fn nothing_can_be_read_until_it_is_whole() {
    let d = Dir::new();
    let text = "the goose photo ".repeat(PIECE * 5 / 32);
    let data = text.as_bytes(); // two and a half pieces
    let s = DiskSink::new(&d.0, "Secret trip", false, &files(&[("beach/goose.jpg", data.len() as u64 - 10), ("list.txt", 10)]), SEALED);
    s.prepare().unwrap(); s.begin(&[], data.len() as u64).unwrap();
    let p = |i: usize| &data[i * PIECE..data.len().min((i + 1) * PIECE)];
    s.write(1, p(1)).unwrap(); s.write(0, p(0)).unwrap();
    let there = everything(&d.0);
    assert!(there.iter().any(|f| f.1.len() == data.len() - 10), "{:?}", there.iter().map(|f| &f.0).collect::<Vec<_>>());
    for (n, b) in &there { assert!(n.starts_with("filehole-") && !n.contains("goose") && !contains(b, b"goose"), "{n}") }
    assert!(s.load(1).unwrap().unwrap() == p(1), "and still it can be passed on");
    s.write(2, p(2)).unwrap();
    assert_eq!(names(&d.0), ["Secret trip"]);
    assert!(fs::read(d.0.join("Secret trip/beach/goose.jpg")).unwrap() == data[..data.len() - 10]);
    assert_eq!(fs::read(d.0.join("Secret trip/list.txt")).unwrap(), data[data.len() - 10..]);
    assert!(s.load(1).unwrap().unwrap() == p(1));
    // Stopped halfway: nothing at all.
    let s = DiskSink::new(&d.0, "Another", false, &files(&[("big", data.len() as u64)]), SEALED);
    s.prepare().unwrap(); s.begin(&[], data.len() as u64).unwrap(); s.write(1, p(1)).unwrap();
    assert_eq!(names(&d.0).len(), 2);
    s.stop();
    assert_eq!(names(&d.0), ["Secret trip"]);
}

#[test]
fn what_a_crash_leaves_is_cleared_away() {
    let d = Dir::new();
    let begin = |n: &str| { let s = DiskSink::new(&d.0, n, true, &files(&[(n, 3 * PIECE as u64)]), SEALED); s.prepare().unwrap(); s.begin(&[], 3 * PIECE as u64).unwrap(); s.write(0, &vec![1; PIECE]).unwrap(); s };
    // As if someone crashed: the same files, and nobody has the lock.
    let left = d.0.join("filehole-abcdefghijkl"); fs::create_dir(&left).unwrap(); for f in ["lock", "0-0", "12-3"] { fs::write(left.join(f), "x").unwrap() }
    // These only look a bit like it.
    for (dir, f) in [("filehole-photos", "lock"), ("filehole-mnopqrstuvwx", "0-0"), ("filehole-yzabcdefghij", "mine.txt")] { fs::create_dir(d.0.join(dir)).unwrap(); fs::write(d.0.join(dir).join(f), "x").unwrap() }
    fs::write(d.0.join("filehole-yzabcdefghij/lock"), "").unwrap();
    let a = begin("a");
    let kept = ["filehole-mnopqrstuvwx", "filehole-photos", "filehole-yzabcdefghij"];
    let now = names(&d.0);
    assert!(!left.exists() && kept.iter().all(|k| now.contains(&k.to_string())) && now.len() == 4, "{now:?}");
    // Another one that's still going isn't touched.
    let b = begin("b");
    assert_eq!(names(&d.0).len(), 5);
    for i in 1..3 { a.write(i, &vec![1; PIECE]).unwrap(); b.write(i, &vec![1; PIECE]).unwrap() }
    assert_eq!(names(&d.0), ["a", "b", "filehole-mnopqrstuvwx", "filehole-photos", "filehole-yzabcdefghij"]);
}

/// The sender came back with something else in the same place: the same stretch of key is never used for both.
#[test]
fn no_key_twice() {
    let d = Dir::new();
    let s = DiskSink::new(&d.0, "a", true, &files(&[("a", 2 * PIECE as u64)]), SEALED);
    let on_disk = || everything(&d.0).into_iter().find(|f| f.0.ends_with("0-0")).unwrap().1;
    s.prepare().unwrap(); s.begin(&[], 2 * PIECE as u64).unwrap(); s.write(0, &vec![1; PIECE]).unwrap();
    let one = on_disk();
    s.prepare().unwrap(); assert!(s.old(0).unwrap() == vec![1; PIECE]); s.begin(&[], 2 * PIECE as u64).unwrap(); s.write(0, &vec![2; PIECE]).unwrap();
    let two = on_disk();
    assert!((0..PIECE).filter(|&k| one[k] ^ two[k] == 3).count() < PIECE / 100);
    // What's kept stays readable, and what's new fits in with it.
    s.prepare().unwrap(); s.begin(&[1], 2 * PIECE as u64).unwrap(); s.write(1, &vec![3; PIECE]).unwrap();
    assert!(fs::read(d.0.join("a")).unwrap() == [vec![2; PIECE], vec![3; PIECE]].concat());
}

/// Files of every size, from many hands at once, and passed on all the while: whoever gets a piece gets the right one.
#[test]
fn all_at_once() {
    let mut x = 99u64;
    let mut next = || { x ^= x << 13; x ^= x >> 7; x ^= x << 17; x };
    for round in 0..12 {
        let d = Dir::new();
        let list: Vec<(Vec<String>, u64)> = (0..1 + next() % 30).map(|k| (vec![format!("d{}", next() % 4), format!("f{k}")], match next() % 4 { 0 => 0, 1 => next() % 5000, 2 => next() % (3 * PIECE as u64), _ => PIECE as u64 * (next() % 3) })).collect();
        let n: usize = list.iter().map(|f| f.1 as usize).sum();
        if n == 0 { continue }
        let data: Vec<u8> = (0..n).map(|_| next() as u8).collect();
        let s = DiskSink::new(&d.0, "s", false, &list, round % 3 == 0);
        s.prepare().unwrap(); s.begin(&[], n as u64).unwrap();
        let count = piece_count(n as u64) as usize;
        let mut order: Vec<usize> = (0..count).collect(); for i in (1..count).rev() { order.swap(i, next() as usize % (i + 1)) }
        let (at, over) = (AtomicU64::new(0), AtomicU64::new(0));
        let piece = |i: usize| &data[i * PIECE..n.min((i + 1) * PIECE)];
        std::thread::scope(|t| {
            for _ in 0..4 { t.spawn(|| { while let Some(&i) = order.get(at.fetch_add(1, SeqCst) as usize) { s.write(i as u32, piece(i)).unwrap() } over.fetch_add(1, SeqCst); }); }
            for w in 0..3 { let (s, over, piece) = (&s, &over, &piece); t.spawn(move || { let mut k = w; while over.load(SeqCst) < 4 { k += 7; if let Some(b) = s.load((k % count) as u32).unwrap() { assert!(b == piece(k % count), "piece {}", k % count) } } }); }
        });
        let mut from = 0;
        for (p, len) in &list { let got = fs::read(d.0.join("s").join(&p[0]).join(&p[1])).unwrap(); assert!(got == data[from..from + *len as usize], "{p:?}"); from += *len as usize }
        assert_eq!(names(&d.0), ["s"]);
        for i in 0..count { assert!(s.load(i as u32).unwrap().unwrap() == piece(i)) }
    }
}

/// Issue #13: a folder that was fine a moment ago is swapped for a link to somewhere else.
#[cfg(unix)]
#[test]
fn a_folder_swapped_for_a_link() {
    for how in [STRAIGHT, SEALED] {
        let (d, out) = (Dir::new(), Dir::new());
        let n = PIECE as u64;
        let s = DiskSink::new(&d.0, "s", false, &files(&[("x/a", n), ("x/b", 2 * n), ("x/c", n)]), how);
        s.prepare().unwrap(); s.begin(&[], 4 * n).unwrap();
        s.write(0, &vec![1; PIECE]).unwrap(); s.write(1, &vec![2; PIECE]).unwrap();
        fs::rename(d.0.join("s/x"), d.0.join("s/was x")).unwrap();
        std::os::unix::fs::symlink(&out.0, d.0.join("s/x")).unwrap();
        for i in [2, 3] { let _ = s.write(i, &vec![2; PIECE]); }
        s.stop();
        assert!(names(&out.0).is_empty(), "{:?}", names(&out.0));
    }
}

/// Tampering with staged ciphertext before completion is rejected and never renamed to the final file.
#[test]
fn tampered_stage_file_is_rejected() {
    let d = Dir::new();
    let data = b"secret payload ".repeat(PIECE * 2 / 15);
    let s = DiskSink::new(&d.0, "secret.bin", true, &files(&[("secret.bin", data.len() as u64)]), SEALED);
    s.prepare().unwrap();
    s.begin(&[], data.len() as u64).unwrap();
    s.write(0, &data[..PIECE]).unwrap();
    // Flip a byte in the staged ciphertext on disk.
    let staged = everything(&d.0).into_iter().find(|(n, _)| n.ends_with("/0-0")).unwrap().0;
    let path = d.0.join(&staged);
    let mut raw = fs::read(&path).unwrap();
    raw[123] ^= 0xff;
    fs::write(&path, raw).unwrap();
    // Swarm read of the tampered piece fails closed.
    assert!(s.load(0).unwrap().is_none());
    // Completing the file detects the MAC failure, deletes the staged file, and never writes secret.bin.
    let err = s.write(1, &data[PIECE..]).unwrap_err();
    assert_eq!(err.kind, Kind::Moved);
    assert!(!d.0.join("secret.bin").exists());
}

/// Single-piece files (<= 1 MiB) are also encrypted while staged, never left plaintext on disk.
#[test]
fn single_piece_file_is_encrypted_in_stage() {
    let d = Dir::new();
    let small = b"tiny secret note 12345".to_vec();
    let big = vec![b'B'; 2 * PIECE];
    let s = DiskSink::new(&d.0, "mix", false, &files(&[("small.txt", small.len() as u64), ("big.bin", big.len() as u64)]), SEALED);
    s.prepare().unwrap();
    s.begin(&[], (small.len() + big.len()) as u64).unwrap();
    let mut p0 = small.clone();
    p0.extend_from_slice(&big[..PIECE - small.len()]);
    s.write(0, &p0).unwrap();
    // small.txt finished cleanly, while big.bin stays encrypted in Stage without plaintext leakage.
    assert_eq!(fs::read(d.0.join("mix/small.txt")).unwrap(), small);
    let staged_big = everything(&d.0).into_iter().find(|(n, _)| n.ends_with("/1-0")).unwrap();
    assert!(!contains(&staged_big.1, b"BBBBBBBB"));
    s.stop();
}
