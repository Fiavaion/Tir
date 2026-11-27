use super::*;

/// A saved project in a new temp folder.
fn saved(tmp: &Path, name: &str) -> (PathBuf, Project) {
    let dir = tmp.join(format!("{name}.tir"));
    let mut p = Project::new(name);
    p.save(&dir).unwrap();
    (dir, p)
}

fn described(p: &Project, d: &str) -> Project {
    let mut q = p.clone();
    q.meta.description = d.into();
    q
}

fn description(c: &Copy) -> String {
    Project::load(&c.path).unwrap().meta.description
}

/// The descriptions of the copies of `dir` written by `s`, newest first.
fn of(dir: Option<&Path>, s: &Session) -> Vec<String> {
    copies(dir)
        .iter()
        .filter(|c| c.session == s.id())
        .map(description)
        .collect()
}

/// Copies get a whole millisecond of their own (the stamp's resolution).
fn tick() {
    std::thread::sleep(Duration::from_millis(5));
}

fn set_time(p: &Path, t: SystemTime) {
    std::fs::File::options()
        .write(true)
        .open(p)
        .unwrap()
        .set_modified(t)
        .unwrap();
}

#[test]
fn stamps_are_utc_times_that_sort() {
    let t = std::time::UNIX_EPOCH + Duration::from_millis(1_793_871_005_123);
    assert_eq!(stamp(t), "2026-11-05T09-30-05.123Z");
    assert_eq!(stamp(std::time::UNIX_EPOCH), "1970-01-01T00-00-00.000Z");
    assert!(stamp(t) < stamp(t + Duration::from_millis(1)));
}

#[test]
fn every_autosave_is_a_new_copy_named_and_marked_with_its_session() {
    let tmp = tempfile::tempdir().unwrap();
    let (dir, p) = saved(tmp.path(), "p");
    let me = Session::start();
    let a = write(described(&p, "one"), Some(&dir), &me, 7).unwrap();
    let b = write(described(&p, "two"), Some(&dir), &me, 8).unwrap();
    assert_ne!(a, b);
    assert!(
        a.file_name()
            .unwrap()
            .to_string_lossy()
            .contains(&format!("_{}", me.id())),
        "{a:?}"
    );
    let c = copies(Some(&dir));
    assert_eq!(c.len(), 2);
    assert_eq!((c[0].seq, c[1].seq), (2, 1), "newest first by sequence");
    assert_eq!(c[0].session, me.id());
    let meta: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(a.join(META)).unwrap()).unwrap();
    assert_eq!(meta["revision"], 7);
    assert_eq!(meta["project"], dir.to_string_lossy().as_ref());
    assert_eq!(description(&c[1]), "one", "the first copy is untouched");
    // Nothing half-written is listed.
    std::fs::create_dir_all(copies_root(Some(&dir)).join(".writing-x")).unwrap();
    assert_eq!(copies(Some(&dir)).len(), 2);
}

/// A session's own copies are trimmed to the five newest (all in the same hour).
#[test]
fn trimming_keeps_the_five_newest_own_copies() {
    let tmp = tempfile::tempdir().unwrap();
    let (dir, p) = saved(tmp.path(), "p");
    let me = Session::start();
    for i in 0..KEEP + 3 {
        write(described(&p, &i.to_string()), Some(&dir), &me, i as u64).unwrap();
    }
    let left = of(Some(&dir), &me);
    assert_eq!(left.len(), KEEP);
    assert_eq!(
        left[0],
        (KEEP + 2).to_string(),
        "the newest is never removed"
    );
}

/// Reviewer's probe: trimming deleted copies another session (a crash) left. Only the
/// session's own copies are trimmed.
#[test]
fn trimming_never_touches_copies_from_elsewhere() {
    let tmp = tempfile::tempdir().unwrap();
    let (dir, p) = saved(tmp.path(), "p");
    let crashed = Session::crashed();
    for i in 0..3 {
        write(
            described(&p, &format!("crash {i}")),
            Some(&dir),
            &crashed,
            1,
        )
        .unwrap();
    }
    let me = Session::start();
    for i in 0..KEEP + 3 {
        write(described(&p, &i.to_string()), Some(&dir), &me, 1).unwrap();
    }
    assert_eq!(of(Some(&dir), &crashed), ["crash 2", "crash 1", "crash 0"]);
    assert_eq!(of(Some(&dir), &me).len(), KEEP);
}

/// Past the five newest, one copy per hour of age is kept, for at most 24 hours.
#[test]
fn older_copies_thin_out_to_one_an_hour_for_a_day() {
    let now = SystemTime::now();
    let copy = |secs: u64, n: u32| Copy {
        path: PathBuf::from(format!("{secs}-{n}")),
        belongs: None,
        session: "s".into(),
        seq: 0,
        stamp: String::new(),
        written: now - Duration::from_secs(secs),
        host: None,
        host_name: None,
        seq_known: true,
        staging: None,
        superseded: false,
    };
    let mut all: Vec<Copy> = (0..KEEP as u64).map(|i| copy(i * 60, 0)).collect();
    for h in 1..=30u64 {
        all.push(copy(h * 3600 + 60, 0));
        if h == 3 {
            all.push(copy(h * 3600 + 120, 1));
        }
    }
    all.sort_by_key(|c| std::cmp::Reverse(c.written));
    let gone = to_trim(&all, now);
    let kept: Vec<&Copy> = all.iter().filter(|c| !gone.contains(c)).collect();
    assert_eq!(kept.len(), KEEP + KEEP_HOURLY);
    assert_eq!(kept[0], &all[0], "the newest stays");
    assert!(gone.contains(&copy(3 * 3600 + 120, 1)), "one per hour");
    assert!(
        !gone.contains(&copy(3 * 3600 + 60, 0)),
        "the hour's newest stays"
    );
    for h in 25..=30 {
        assert!(
            gone.contains(&copy(h * 3600 + 60, 0)),
            "older than a day: {h} h"
        );
    }
}

#[test]
fn the_newest_readable_copy_from_elsewhere_is_offered_with_the_older_ones() {
    let tmp = tempfile::tempdir().unwrap();
    let (dir, p) = saved(tmp.path(), "p");
    let me = Session::start();
    assert!(find(&[Some(&dir)], &me).is_none(), "nothing unsaved");
    let crashed = Session::crashed();
    write(described(&p, "older"), Some(&dir), &crashed, 1).unwrap();
    write(described(&p, "newer"), Some(&dir), &crashed, 2).unwrap();
    let broken = write(described(&p, "broken"), Some(&dir), &crashed, 3).unwrap();
    std::fs::write(broken.join("project.toml"), "name = [oops").unwrap();
    // The session's own copy is its open work, never offered to it.
    write(described(&p, "mine"), Some(&dir), &me, 1).unwrap();
    let o = find(&[Some(&dir)], &me).expect("offered");
    assert_eq!(
        o.found.project.meta.description, "newer",
        "the broken one is skipped"
    );
    assert_eq!(o.skipped.len(), 1);
    assert_eq!(o.older.len(), 1);
    assert_eq!(
        load_copy(&o.older[0]).unwrap().project.meta.description,
        "older"
    );
    assert_eq!(o.found.project.dir.as_deref(), Some(dir.as_path()));
}

/// Reviewer's probe: offers compared file times with project.toml, so a clock change (or a
/// copy from a machine with another clock) hid unsaved work. No file time plays a part.
#[test]
fn offers_do_not_depend_on_file_times() {
    let tmp = tempfile::tempdir().unwrap();
    let (dir, p) = saved(tmp.path(), "p");
    let (a, b) = (Session::crashed(), Session::crashed());
    let first = write(described(&p, "first"), Some(&dir), &a, 1).unwrap();
    tick();
    let second = write(described(&p, "second"), Some(&dir), &b, 1).unwrap();
    // The saved project looks a day newer than both copies, and the copies' file times are
    // the wrong way round.
    let now = SystemTime::now();
    set_time(&dir.join("project.toml"), now + Duration::from_secs(86_400));
    for (c, t) in [
        (&first, now),
        (&second, now - Duration::from_secs(7 * 86_400)),
    ] {
        set_time(&c.join("project.toml"), t);
    }
    let me = Session::start();
    let o = find(&[Some(&dir)], &me).expect("offered whatever the file times");
    assert_eq!(
        o.found.project.meta.description, "second",
        "newest by its UTC time"
    );
    assert_eq!(o.older.len(), 1);
}

/// Reviewer's probe: at launch an older copy of the last project hid a newer untitled crash
/// copy. Both folders are offered together, newest first.
#[test]
fn the_newest_copy_across_the_project_and_untitled_is_offered_first() {
    let tmp = tempfile::tempdir().unwrap();
    let (dir, p) = saved(tmp.path(), "p");
    let (a, b) = (Session::crashed(), Session::crashed());
    write(described(&p, "project, older"), Some(&dir), &a, 1).unwrap();
    tick();
    let untitled = write(described(&p, "untitled, newer"), None, &b, 1).unwrap();
    let me = Session::start();
    let o = crate::app::launch_offer(Some(&dir), &me).expect("offered");
    let order: Vec<&Copy> = std::iter::once(&o.found.copy).chain(&o.older).collect();
    let at = |s: &Session| order.iter().position(|c| c.session == s.id());
    let (ia, ib) = (
        at(&a).expect("the project's copy"),
        at(&b).expect("the untitled one"),
    );
    assert!(ib < ia, "the newer untitled copy comes first");
    remove_with_older(order[ib]).unwrap();
    assert!(!untitled.exists());
}

/// Reviewer's probe: another window's copies were offered (and could be deleted) while that
/// window was still open. A live session's copies are neither; once it ends without
/// tidying (a crash), they are offered at once.
#[test]
fn a_live_sessions_copies_are_neither_offered_nor_removed() {
    let tmp = tempfile::tempdir().unwrap();
    let (dir, p) = saved(tmp.path(), "p");
    let other = Session::start();
    write(described(&p, "other window"), Some(&dir), &other, 1).unwrap();
    write(described(&p, "other window, untitled"), None, &other, 2).unwrap();
    assert!(is_live(other.id()));
    let me = Session::start();
    let offered = |me: &Session| {
        find(&[Some(&dir), None], me).is_some_and(|o| {
            std::iter::once(&o.found.copy)
                .chain(&o.older)
                .any(|c| c.session == other.id())
        })
    };
    assert!(!offered(&me), "a live window's copies are not offered");
    for i in 0..KEEP + 2 {
        write(described(&p, &i.to_string()), Some(&dir), &me, 1).unwrap();
        write(described(&p, &i.to_string()), None, &me, 1).unwrap();
    }
    remove_own(Some(&dir), &me).unwrap();
    remove_own(None, &me).unwrap();
    assert_eq!(of(Some(&dir), &other), ["other window"]);
    assert_eq!(of(None, &other), ["other window, untitled"]);
    assert!(of(Some(&dir), &me).is_empty() && of(None, &me).is_empty());
    other.crash();
    assert!(!is_live(other.id()), "a crashed session lets go at once");
    assert!(offered(&me), "then its copies are offered");
    for d in [Some(dir.as_path()), None] {
        let c = copies(d)
            .into_iter()
            .find(|c| c.session == other.id())
            .unwrap();
        remove_with_older(&c).unwrap();
    }
}

/// Recovering a copy and saving, or confirming Discard, removes that copy and the older
/// copies of the same session in the same folder, and nothing else.
#[test]
fn a_copy_goes_with_the_older_copies_of_its_own_session_only() {
    let tmp = tempfile::tempdir().unwrap();
    let (dir, p) = saved(tmp.path(), "p");
    let (a, b) = (Session::crashed(), Session::crashed());
    for i in 0..3 {
        write(described(&p, &format!("a{i}")), Some(&dir), &a, 1).unwrap();
    }
    write(described(&p, "b0"), Some(&dir), &b, 1).unwrap();
    let a1 = copies(Some(&dir))
        .into_iter()
        .find(|c| description(c) == "a1")
        .unwrap();
    remove_with_older(&a1).unwrap();
    assert_eq!(of(Some(&dir), &a), ["a2"]);
    assert_eq!(of(Some(&dir), &b), ["b0"]);
    // The last copies go: so does the empty folder.
    for c in copies(Some(&dir)) {
        remove_with_older(&c).unwrap();
    }
    assert!(
        !copies_root(Some(&dir)).exists(),
        "the empty folder is removed"
    );
}

/// Reviewer's probe: a `.tir-recovery` folder without a copy in it counted as unsaved work.
#[test]
fn an_empty_recovery_folder_holds_no_copies() {
    let tmp = tempfile::tempdir().unwrap();
    let (dir, p) = saved(tmp.path(), "p");
    assert!(!has_copies(&dir));
    std::fs::create_dir_all(copies_root(Some(&dir)).join(".writing-left-by-a-crash")).unwrap();
    assert!(!has_copies(&dir), "empty, or only a half-written copy");
    std::fs::create_dir_all(dir.join(OLD_DIRS[0])).unwrap();
    assert!(!has_copies(&dir), "an empty old folder");
    write(p, Some(&dir), &Session::crashed(), 1).unwrap();
    assert!(has_copies(&dir));
}

/// Copies kept by an older Tír (one each, overwritten) are taken in as copies once, of no
/// session: offered, never anyone's own.
#[test]
fn old_single_copies_become_copies() {
    let tmp = tempfile::tempdir().unwrap();
    let (dir, p) = saved(tmp.path(), "p");
    for (name, d) in OLD_DIRS.iter().zip(["auto", "deferred"]) {
        described(&p, d).save(&dir.join(name)).unwrap();
        std::thread::sleep(Duration::from_millis(30));
    }
    assert!(has_copies(&dir));
    let me = Session::start();
    let o = find(&[Some(&dir)], &me).expect("offered");
    assert_eq!(o.found.project.meta.description, "deferred");
    assert_eq!(o.older.len(), 1);
    for name in OLD_DIRS {
        assert!(!dir.join(name).exists(), "{name} is not kept");
    }
    remove_own(Some(&dir), &me).unwrap();
    assert_eq!(copies(Some(&dir)).len(), 2, "not this session's to remove");
}

#[test]
fn recover_then_save_keeps_files_that_could_not_be_read() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("broken.tir");
    let mut p = Project::new("Broken");
    p.materials = Some(tir_core::Materials::starter());
    p.save(&dir).unwrap();
    std::fs::write(dir.join("materials.toml"), "layers = [oops").unwrap();
    std::fs::write(dir.join("promoted.toml"), "sliders = [oops").unwrap();
    let own = Project::load(&dir).unwrap();
    assert!(own.materials_error.is_some() && own.promoted_error.is_some());
    write(
        described(&own, "unsaved"),
        Some(&dir),
        &Session::crashed(),
        1,
    )
    .unwrap();
    let mut found = find(&[Some(&dir)], &Session::start())
        .expect("offered")
        .found;
    assert!(found.project.materials_error.is_some(), "carried over");
    assert!(found.project.promoted_error.is_some(), "carried over");
    found.project.save(&dir).unwrap();
    assert_eq!(
        std::fs::read_to_string(dir.join("materials.toml")).unwrap(),
        "layers = [oops"
    );
    assert_eq!(
        std::fs::read_to_string(dir.join("promoted.toml")).unwrap(),
        "sliders = [oops"
    );
}

#[test]
fn the_untitled_copy_is_offered_as_untitled() {
    let copy = Copy {
        path: PathBuf::new(),
        belongs: None,
        session: "s".into(),
        seq: 1,
        stamp: String::new(),
        written: SystemTime::now(),
        host: None,
        host_name: None,
        seq_known: true,
        staging: None,
        superseded: false,
    };
    let found = Found {
        project: Project::new("River Gorge"),
        copy: copy.clone(),
    };
    assert_eq!(found.name(), "an untitled project");
    let saved = Found {
        copy: Copy {
            belongs: Some(PathBuf::from("/x/River Gorge.tir")),
            ..copy
        },
        ..found
    };
    assert_eq!(saved.name(), "River Gorge");
}

/// An autosave still being written when a save starts lands before the save's tidying,
/// never after it.
#[test]
fn a_save_waits_for_a_running_autosave() {
    let tmp = tempfile::tempdir().unwrap();
    let (dir, p) = saved(tmp.path(), "p");
    let me = Session::start();
    let (copy, d, m) = (p.clone(), dir.clone(), me.clone());
    let slow = Job::spawn("t-autosave", move |_| {
        std::thread::sleep(Duration::from_millis(300));
        write(copy, Some(&d), &m, 1)
    });
    crate::project_io::save_job(p, dir.clone(), None, Some(slow), &me, None, None).unwrap();
    assert!(
        copies(Some(&dir)).is_empty(),
        "the copy before the save is removed"
    );
}

/// Reviewer's probe: an untitled save removed every untitled copy written while it was open,
/// another window's and a crash's too. Only the session's own go.
#[test]
fn an_untitled_save_never_removes_another_sessions_copies() {
    let tmp = tempfile::tempdir().unwrap();
    let p = Project::new("Untitled");
    let (crashed, live, me) = (Session::crashed(), Session::start(), Session::start());
    write(described(&p, "crash"), None, &crashed, 1).unwrap();
    write(described(&p, "mine"), None, &me, 1).unwrap();
    write(described(&p, "other window"), None, &live, 1).unwrap();
    write(described(&p, "mine, later"), None, &me, 2).unwrap();
    let dir = tmp.path().join("named.tir");
    crate::project_io::save_job(p, dir.clone(), None, None, &me, None, None).unwrap();
    assert!(
        of(None, &me).is_empty(),
        "the session's own untitled copies go"
    );
    assert_eq!(of(None, &crashed), ["crash"]);
    assert_eq!(of(None, &live), ["other window"]);
    for s in [&crashed, &live] {
        let c = copies(None)
            .into_iter()
            .find(|c| c.session == s.id())
            .unwrap();
        remove_with_older(&c).unwrap();
    }
}

#[test]
fn the_clock_writes_once_per_change_and_only_when_unsaved() {
    let tmp = tempfile::tempdir().unwrap();
    let (dir, _) = saved(tmp.path(), "p");
    let mut a = Autosave::new(Session::start());
    let copy = || (Project::new("P"), Some(dir.clone()));
    a.tick(AUTOSAVE_SECONDS, false, 1, copy);
    assert!(a.job.is_none(), "nothing unsaved");
    a.tick(AUTOSAVE_SECONDS, true, 1, copy);
    assert_eq!(a.wait(), None);
    assert_eq!(copies(Some(&dir)).len(), 1);
    a.tick(3.0 * AUTOSAVE_SECONDS, true, 1, copy);
    assert!(a.job.is_none(), "unchanged since the last copy");
    a.tick(AUTOSAVE_SECONDS + 1.0, true, 2, copy);
    assert!(a.job.is_none(), "too soon");
    a.tick(2.0 * AUTOSAVE_SECONDS, true, 2, copy);
    assert!(a.job.is_some());
    assert_eq!(a.wait(), None);
}

/// Reviewer's probe: the revision counted as written before the write, so a failed autosave
/// was never tried again. It is retried (sooner), and repeated failures are said.
#[test]
fn a_failed_autosave_is_retried_and_repeated_failures_are_said() {
    let tmp = tempfile::tempdir().unwrap();
    let (dir, _) = saved(tmp.path(), "p");
    // A file where the copies folder goes: nothing can be written.
    let root = copies_root(Some(&dir));
    std::fs::write(&root, "in the way").unwrap();
    let mut a = Autosave::new(Session::start());
    let copy = || (Project::new("P"), Some(dir.clone()));
    let mut t = AUTOSAVE_SECONDS;
    a.tick(t, true, 1, copy);
    for tries in 1..=FAILURES_BEFORE_NOTICE {
        assert!(a.job.is_some(), "try {tries} of the same revision");
        let (said, err) = a.wait_said();
        assert!(err.is_some(), "the write failed");
        match said {
            Some(Said::Failing { tries: n, .. }) => assert_eq!(n, FAILURES_BEFORE_NOTICE),
            None => assert!(tries < FAILURES_BEFORE_NOTICE, "repeated failures are said"),
            other => panic!("{other:?}"),
        }
        assert!(a.wait_for() < AUTOSAVE_SECONDS, "tried again sooner");
        if tries == FAILURES_BEFORE_NOTICE {
            std::fs::remove_file(&root).unwrap();
        }
        t += a.wait_for();
        a.tick(t, true, 1, copy);
    }
    assert!(a.job.is_some(), "tried again once more");
    assert_eq!(
        a.wait_said(),
        (Some(Said::Working), None),
        "working again is said"
    );
    assert_eq!(copies(Some(&dir)).len(), 1);
    a.tick(t + AUTOSAVE_SECONDS, true, 1, copy);
    assert!(a.job.is_none(), "written now: not written again");
}
#[test]
fn ages_read_as_words() {
    let ago = |s: u64| age(SystemTime::now() - Duration::from_secs(s));
    assert_eq!(ago(5), "less than a minute ago");
    assert_eq!(ago(61), "a minute ago");
    assert_eq!(ago(600), "10 minutes ago");
    assert_eq!(ago(3 * 3600), "3 hours ago");
    assert_eq!(ago(3 * 86400), "3 days ago");
}

/// Another window with a project open is seen even when it has written no copy: its record of
/// the open project names the folder, for as long as it runs and has that project open.
#[test]
fn a_project_open_in_another_window_is_seen_without_copies() {
    let tmp = tempfile::tempdir().unwrap();
    let (dir, _) = saved(tmp.path(), "p");
    let (other, me) = (Session::start(), Session::start());
    assert!(!in_use_elsewhere(&dir, Some(&me)));
    other.note_open(Some(&dir));
    assert!(copies(Some(&dir)).is_empty());
    assert!(
        in_use_elsewhere(&dir, Some(&me)),
        "open in the other window"
    );
    assert!(in_use_elsewhere(&dir, None));
    assert!(
        !in_use_elsewhere(&dir, Some(&other)),
        "its own window is not another"
    );
    other.note_open(None);
    assert!(
        !in_use_elsewhere(&dir, Some(&me)),
        "it opened something else"
    );
    other.note_open(Some(&dir));
    other.crash();
    assert!(
        !in_use_elsewhere(&dir, Some(&me)),
        "a crashed window has nothing open"
    );
    let again = Session::start();
    again.note_open(Some(&dir));
    again.end();
    assert!(
        !in_use_elsewhere(&dir, Some(&me)),
        "a closed window has nothing open"
    );
}

/// Review: an idle window draws no frames, so the autosave says when it next needs one: a copy
/// due (the interval, or the shorter back-off after a failure), a copy being written, or
/// nothing once this revision is written.
#[test]
fn the_autosave_says_when_it_next_needs_a_frame() {
    let tmp = tempfile::tempdir().unwrap();
    let (dir, _) = saved(tmp.path(), "p");
    let mut a = Autosave::new(Session::start());
    let copy = || (Project::new("P"), Some(dir.clone()));
    assert_eq!(a.due_in(10.0, false, 1), None, "nothing unsaved");
    assert_eq!(a.due_in(10.0, true, 1), Some(AUTOSAVE_SECONDS - 10.0));
    a.tick(AUTOSAVE_SECONDS, true, 1, copy);
    assert_eq!(
        a.due_in(AUTOSAVE_SECONDS, true, 1),
        Some(0.25),
        "being written"
    );
    assert_eq!(a.wait(), None);
    assert_eq!(a.due_in(AUTOSAVE_SECONDS + 1.0, true, 1), None, "written");
    assert_eq!(
        a.due_in(AUTOSAVE_SECONDS + 1.0, true, 2),
        Some(AUTOSAVE_SECONDS - 1.0),
        "a new edit: the next copy is due"
    );
    a.failures = 1;
    assert_eq!(
        a.due_in(AUTOSAVE_SECONDS, true, 2),
        Some(5.0),
        "the back-off"
    );
    assert_eq!(
        crate::TirApp::idle_wake(None),
        BEAT_SECONDS as f64,
        "the heartbeat"
    );
    assert_eq!(crate::TirApp::idle_wake(Some(2.0)), 2.0);
}

/// Review: a copy whose copy.json cannot be read was taken as an older Tír's (no session): a
/// running window's copy was offered, and a crashed session's copies came apart. Its session
/// is read from its folder name.
#[test]
fn a_copy_with_an_unreadable_copy_json_keeps_its_session() {
    let tmp = tempfile::tempdir().unwrap();
    let (dir, p) = saved(tmp.path(), "p");
    let (live, crashed, me) = (Session::start(), Session::crashed(), Session::start());
    let l = write(described(&p, "live"), Some(&dir), &live, 1).unwrap();
    let c1 = write(described(&p, "crash 1"), Some(&dir), &crashed, 1).unwrap();
    let c2 = write(described(&p, "crash 2"), Some(&dir), &crashed, 2).unwrap();
    for c in [&l, &c1] {
        std::fs::write(c.join(META), "{ broken").unwrap();
    }
    let all = copies(Some(&dir));
    let of_session = |c: &Path| all.iter().find(|x| x.path == c).unwrap().session.clone();
    assert_eq!(of_session(&l), live.id());
    assert_eq!(of_session(&c1), crashed.id());
    let o = find(&[Some(&dir)], &me).expect("the crash is offered");
    let offered: Vec<&PathBuf> = std::iter::once(&o.found.copy.path)
        .chain(o.older.iter().map(|c| &c.path))
        .collect();
    assert!(
        !offered.contains(&&l),
        "a running window's copy is not offered"
    );
    assert_eq!(o.found.copy.path, c2, "the crash's newest first");
    // Discard of the newest takes the older one with it, broken copy.json and all.
    remove_with_older(&o.found.copy).unwrap();
    assert!(!c1.exists() && !c2.exists());
    assert!(l.exists(), "never another session's");
    remove_own(Some(&dir), &live).unwrap();
    assert!(!l.exists(), "and its own session can still remove it");
}

/// Review: a save's clean-up cut short left its copies offered as unsaved. The save marks what
/// it supersedes before deleting, and a deletion is a rename to a hidden name first: such
/// copies are offered only as older copies, and half-deleted ones never.
#[test]
fn copies_a_save_superseded_are_never_offered_as_unsaved() {
    let tmp = tempfile::tempdir().unwrap();
    let (dir, p) = saved(tmp.path(), "p");
    let crashed = Session::crashed();
    write(described(&p, "before the save"), Some(&dir), &crashed, 1).unwrap();
    write(described(&p, "also before"), Some(&dir), &crashed, 2).unwrap();
    // The save's marker was written, then the clean-up stopped (the app was killed).
    write_atomic(
        &marker(Some(&dir), crashed.id()),
        &serde_json::json!({ "seq": 2, "utc": "~" }).to_string(),
    )
    .unwrap();
    write(described(&p, "after the save"), Some(&dir), &crashed, 3).unwrap();
    // And a copy half deleted.
    let half = copies_root(Some(&dir)).join(".deleting-2026-01-01T00-00-00.000Z_x");
    std::fs::create_dir_all(half.join("sub")).unwrap();
    let me = Session::start();
    let o = find(&[Some(&dir)], &me).expect("offered");
    assert_eq!(o.found.project.meta.description, "after the save");
    assert!(
        o.older.is_empty(),
        "nothing from before the save as unsaved work"
    );
    assert!(!half.exists(), "the deletion cut short is finished");
    let all = find_all(&[Some(&dir)], &me).expect("the menu lists them all");
    assert_eq!(all.older.len(), 2);
    assert!(
        all.older.iter().all(|c| c.superseded),
        "as older copies, after the unsaved one"
    );
    // A finished clean-up leaves no marker behind.
    remove_with_older(&all.found.copy).unwrap();
    assert!(copies(Some(&dir)).is_empty());
    assert!(!marker(Some(&dir), crashed.id()).exists());
    assert!(!copies_root(Some(&dir)).exists());
}

/// Review: start-up removes what ended sessions left (heartbeats, open-project records,
/// half-written copies) once old, and never a running session's.
#[test]
fn startup_tidies_what_ended_sessions_left() {
    // Its own Tír folder: start-up tidying in other tests running alongside never reaches
    // into this one's (nor this one's into theirs).
    crate::settings::set_test_home();
    let tmp = tempfile::tempdir().unwrap();
    let (dir, _) = saved(tmp.path(), "p");
    let (dead, live) = (Session::crashed(), Session::start());
    let long_ago = SystemTime::now() - Duration::from_secs(LEFTOVER_SECONDS + 60);
    let home = recovery_home();
    let root = copies_root(Some(&dir));
    let writing = |s: &Session| root.join(format!(".writing-{}-1", s.id()));
    for s in [&dead, &live] {
        std::fs::create_dir_all(writing(s)).unwrap();
        set_dir_time(&writing(s), long_ago);
        set_time(&heartbeat(&home, s.id()), long_ago);
        set_time(&open_record(&home, s.id()), long_ago);
    }
    let fresh_dead = Session::crashed();
    std::fs::create_dir_all(writing(&fresh_dead)).unwrap();
    tidy_leftovers(&[Some(&dir)]);
    assert!(!heartbeat(&home, dead.id()).exists() && !open_record(&home, dead.id()).exists());
    assert!(
        !writing(&dead).exists(),
        "an old half-written copy of an ended session"
    );
    assert!(heartbeat(&home, live.id()).exists() && open_record(&home, live.id()).exists());
    assert!(writing(&live).exists(), "a running session's is kept");
    assert!(writing(&fresh_dead).exists(), "too new to be sure");
    assert!(heartbeat(&home, fresh_dead.id()).exists());
}

fn set_dir_time(p: &Path, t: SystemTime) {
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        // FILE_FLAG_BACKUP_SEMANTICS opens a folder.
        std::fs::OpenOptions::new()
            .write(true)
            .custom_flags(0x0200_0000)
            .open(p)
            .unwrap()
            .set_modified(t)
            .unwrap();
    }
    #[cfg(not(windows))]
    std::fs::File::open(p).unwrap().set_modified(t).unwrap();
}

/// Review: with the Tír folder synced between two computers, a session on the other one cannot
/// be seen holding its lock. It counts as running while its open-project record is fresh, and
/// its copies are never deleted here, only offered, saying where they come from.
#[test]
fn a_session_on_another_computer_is_judged_by_its_record_and_never_deleted_here() {
    let tmp = tempfile::tempdir().unwrap();
    let (dir, p) = saved(tmp.path(), "p");
    let other = Session::start_on_host("OTHER-PC-FOR-TESTS");
    let copy = write(described(&p, "on the other PC"), Some(&dir), &other, 1).unwrap();
    // Its lock is not visible from here; its record is fresh.
    other.crash();
    let me = Session::start();
    assert!(is_live(other.id()), "fresh on another computer: running");
    assert!(
        find(&[Some(&dir)], &me).is_none(),
        "not offered while it runs"
    );
    let old = SystemTime::now() - Duration::from_secs(OTHER_HOST_SECONDS + 60);
    set_time(&open_record(&recovery_home(), other.id()), old);
    assert!(!is_live(other.id()), "stale: stopped");
    let o = find(&[Some(&dir)], &me).expect("offered");
    assert_eq!(o.found.copy.other_host(), Some("OTHER-PC-FOR-TESTS"));
    remove_with_older(&o.found.copy).unwrap();
    assert!(copy.exists(), "never deleted on this computer");
}

/// The Recover dialog's heading says what is offered: unsaved changes, or (File > Recover
/// Unsaved Work, when only copies from before a save are left) an older copy.
#[test]
fn the_recover_heading_matches_what_is_offered() {
    let tmp = tempfile::tempdir().unwrap();
    let (dir, p) = saved(tmp.path(), "Kept");
    let crashed = Session::crashed();
    write(described(&p, "unsaved"), Some(&dir), &crashed, 1).unwrap();
    let me = Session::start();
    let heading = |o: &Offer| crate::project_io::offer_heading(o);
    assert_eq!(
        heading(&find(&[Some(&dir)], &me).unwrap()),
        "Recover unsaved changes to Kept?"
    );
    write_atomic(
        &marker(Some(&dir), crashed.id()),
        &serde_json::json!({ "seq": 1, "utc": "~" }).to_string(),
    )
    .unwrap();
    assert!(find(&[Some(&dir)], &me).is_none());
    assert_eq!(
        heading(&find_all(&[Some(&dir)], &me).unwrap()),
        "Recover an older copy of Kept, from before a save?"
    );
}

/// A write cut short leaves its hidden temporary file ("..<name>.writing"): start-up removes
/// it once old, beside the heartbeats and in a copies folder.
#[test]
fn startup_removes_old_temporary_files_of_cut_short_writes() {
    // Its own Tír folder: start-up tidying in other tests running alongside never reaches
    // into this one's (nor this one's into theirs).
    crate::settings::set_test_home();
    let tmp = tempfile::tempdir().unwrap();
    let (dir, _) = saved(tmp.path(), "p");
    let long_ago = SystemTime::now() - Duration::from_secs(LEFTOVER_SECONDS + 60);
    let home = recovery_home();
    let root = copies_root(Some(&dir));
    std::fs::create_dir_all(&home).unwrap();
    std::fs::create_dir_all(&root).unwrap();
    let in_home = home.join("..session-0123456789abcdef.open.writing");
    let in_root = root.join("..saved-0123456789abcdef.json.writing");
    let fresh = root.join("..saved-fedcba9876543210.json.writing");
    for p in [&in_home, &in_root, &fresh] {
        std::fs::write(p, "{").unwrap();
    }
    set_time(&in_home, long_ago);
    set_time(&in_root, long_ago);
    tidy_leftovers(&[Some(&dir)]);
    assert!(!in_home.exists() && !in_root.exists(), "old ones go");
    assert!(fresh.exists(), "a write may still be under way");
}

/// Final review: discarding a copy made on another computer kept it but left no mark, so it
/// was offered again for ever. It is kept, marked as superseded: offered only as an older copy.
#[test]
fn a_discarded_copy_from_another_computer_is_kept_but_not_offered_again() {
    let tmp = tempfile::tempdir().unwrap();
    let (dir, p) = saved(tmp.path(), "p");
    let other = Session::start_on_host("OTHER-PC-DISCARD");
    let copy = write(described(&p, "there"), Some(&dir), &other, 1).unwrap();
    other.crash();
    let old = SystemTime::now() - Duration::from_secs(OTHER_HOST_SECONDS + 60);
    set_time(&open_record(&recovery_home(), other.id()), old);
    let me = Session::start();
    let o = find(&[Some(&dir)], &me).expect("offered");
    remove_with_older(&o.found.copy).unwrap();
    assert!(copy.exists(), "kept: only its own computer deletes it");
    assert!(
        find(&[Some(&dir)], &me).is_none(),
        "not offered again as unsaved"
    );
    let all = find_all(&[Some(&dir)], &me).expect("still listed in the menu");
    assert!(all.found.copy.superseded, "as an older copy");
}

/// Final review: a save's mark compared sequence numbers worked out from the listing, so for
/// an older Tír's copies (numbered by name) a mark left behind came to cover a newer copy once
/// the older ones were gone. Such copies are compared by their UTC time.
#[test]
fn a_mark_left_behind_never_hides_a_newer_copy_of_an_older_tir() {
    let tmp = tempfile::tempdir().unwrap();
    let (dir, p) = saved(tmp.path(), "p");
    let root = copies_root(Some(&dir));
    let (a, b) = ("2026-01-01T00-00-00.000Z", "2026-01-02T00-00-00.000Z");
    described(&p, "a").save(&root.join(a)).unwrap();
    described(&p, "b").save(&root.join(b)).unwrap();
    // A save took copy a; its clean-up deleted a, then stopped before removing the mark.
    let c_a = copies(Some(&dir))
        .into_iter()
        .find(|c| c.stamp == a)
        .unwrap();
    assert!(!c_a.seq_known);
    write_atomic(
        &marker(Some(&dir), LEGACY),
        &serde_json::json!({ "seq": c_a.seq, "newest": a }).to_string(),
    )
    .unwrap();
    std::fs::remove_dir_all(root.join(a)).unwrap();
    let o = find(&[Some(&dir)], &Session::start()).expect("b is unsaved work");
    assert_eq!(o.found.project.meta.description, "b");
}

/// Final review: a save's mark is removed at start-up once old and its copies are gone; one
/// whose copies are still there stays.
#[test]
fn startup_removes_old_marks_whose_copies_are_gone() {
    // Its own Tír folder: start-up tidying in other tests running alongside never reaches
    // into this one's (nor this one's into theirs).
    crate::settings::set_test_home();
    let tmp = tempfile::tempdir().unwrap();
    let (dir, p) = saved(tmp.path(), "p");
    let (gone, kept) = (Session::crashed(), Session::crashed());
    write(described(&p, "kept"), Some(&dir), &kept, 1).unwrap();
    let long_ago = SystemTime::now() - Duration::from_secs(LEFTOVER_SECONDS + 60);
    let mark = |s: &Session| {
        let m = marker(Some(&dir), s.id());
        write_atomic(
            &m,
            &serde_json::json!({ "seq": 0, "newest": "" }).to_string(),
        )
        .unwrap();
        m
    };
    let (m_gone, m_kept) = (mark(&gone), mark(&kept));
    set_time(&m_gone, long_ago);
    set_time(&m_kept, long_ago);
    let fresh = Session::crashed();
    let m_fresh = mark(&fresh);
    tidy_leftovers(&[Some(&dir)]);
    assert!(!m_gone.exists(), "old, its copies gone");
    assert!(m_kept.exists(), "its copies are still there");
    assert!(m_fresh.exists(), "too new to be sure");
}

/// This computer's id is made once and kept outside the Tír folder, so a rename or a new
/// address never changes it; copies recorded with its name still count as this computer's.
#[test]
fn this_computers_id_is_kept_and_its_name_still_counts() {
    let m = machine();
    let kept = std::fs::read_to_string(machine_id_file().unwrap()).unwrap();
    assert_eq!(kept.trim(), m.id, "the id is kept on disk");
    assert_ne!(m.id, m.name);
    assert!(is_this_machine(&m.id) && is_this_machine(&m.name));
    assert!(!is_this_machine("SOME-OTHER-PC"));
}

/// A "Start from this" copy's untitled copies record its staging folder, and start-up keeps
/// that folder while such a copy needs it; staging folders of ended sessions nothing needs go.
#[test]
fn staging_folders_of_ended_sessions_go_unless_a_copy_needs_them() {
    // Its own Tír folder: start-up tidying in other tests running alongside never reaches
    // into this one's (nor this one's into theirs).
    crate::settings::set_test_home();
    let p = Project::new("Untitled");
    let (needed_by, unneeded, live) = (Session::crashed(), Session::crashed(), Session::start());
    let staging = |s: &Session| {
        let d = crate::presets::new_staging(s).unwrap();
        std::fs::write(d.join("lesson.toml"), "x").unwrap();
        set_dir_time(
            &d,
            SystemTime::now() - Duration::from_secs(LEFTOVER_SECONDS + 60),
        );
        d
    };
    let (s_needed, s_unneeded, s_live) = (staging(&needed_by), staging(&unneeded), staging(&live));
    write_staged(p, None, &needed_by, 1, Some(&s_needed)).unwrap();
    let c = copies(None)
        .into_iter()
        .find(|c| c.session == needed_by.id())
        .unwrap();
    assert_eq!(c.staging.as_deref(), Some(s_needed.as_path()), "recorded");
    tidy_leftovers(&[None]);
    assert!(s_needed.exists(), "an untitled copy needs it");
    assert!(
        !s_unneeded.exists(),
        "an ended session's, needed by nothing"
    );
    assert!(s_live.exists(), "a running session's");
    remove_with_older(&c).unwrap();
    let _ = std::fs::remove_dir_all(&s_needed);
    let _ = std::fs::remove_dir_all(&s_live);
}
