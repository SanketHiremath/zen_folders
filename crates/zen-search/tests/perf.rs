//! `cargo test --release -p zen-search --test perf -- --ignored --nocapture`
use std::sync::atomic::AtomicBool;
use std::time::{Duration, Instant};
use zen_search::{search_folder, Query, SearchEvent, SearchOpts};

fn run(root: &std::path::Path, q: &str) -> (Option<Duration>, Duration, usize) {
    let start = Instant::now();
    let mut first = None;
    let mut n = 0;
    search_folder(root, &Query::parse(q), SearchOpts::default(), &AtomicBool::new(false), |ev| {
        if let SearchEvent::Hits(h) = ev {
            first.get_or_insert(start.elapsed());
            n += h.len();
        }
    });
    (first, start.elapsed(), n)
}

#[test]
#[ignore]
fn targets() {
    let t = tempfile::tempdir().unwrap();
    let r = t.path();
    // ~100k files: 1,000 dirs × 90 source files, plus 10k ignored build files.
    for d in 0..1000 {
        let dir = r.join(format!("components/comp{d}/src"));
        std::fs::create_dir_all(&dir).unwrap();
        for f in 0..90 {
            let body = if f < 10 { format!("void comp{d}_fn{f}(void) {{ gpio_set_level({f}, 1); }}\n").repeat(20) } else { String::new() };
            std::fs::write(dir.join(format!("file{f}.c")), body).unwrap();
        }
    }
    let build = r.join("build");
    std::fs::create_dir_all(&build).unwrap();
    for f in 0..10_000 {
        std::fs::write(build.join(format!("obj{f}.o")), b"").unwrap();
    }
    std::fs::write(r.join(".gitignore"), "build/\n").unwrap();

    let (first, total, n) = run(r, "file4");
    println!("name search: first {first:?}, done {total:?}, {n} hits");
    assert!(first.unwrap() < Duration::from_millis(100));
    assert!(total < Duration::from_millis(1500));
    assert_eq!(n, 1000 * 11, "file4 + file40..49 per dir; build/ ignored");

    // Content search over 10k non-empty source files.
    let (_, total, n) = run(r, "content:gpio_set_level ext:c");
    println!("content search: done {total:?}, {n} hits");
    assert_eq!(n, 10_000);
    assert!(total < Duration::from_secs(2));
}
