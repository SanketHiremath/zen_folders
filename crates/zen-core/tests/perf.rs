//! Listing performance against the spec targets. Run with:
//! `cargo test --release -p zen-core --test perf -- --ignored --nocapture`
use std::sync::atomic::AtomicBool;
use std::time::Instant;
use zen_core::{list_dir, SortSpec};

#[test]
#[ignore]
fn list_100k() {
    let t = tempfile::tempdir().unwrap();
    for i in 0..100_000 {
        std::fs::File::create(t.path().join(format!("file_{i}.txt"))).unwrap();
    }
    // Warm the dentry cache like a second visit would; first visit numbers are printed too.
    for round in 0..2 {
        let start = Instant::now();
        let mut first = None;
        let mut all = Vec::with_capacity(100_000);
        list_dir(t.path(), 500, &AtomicBool::new(false), |c| {
            if first.is_none() {
                first = Some(start.elapsed());
            }
            all.extend(c);
        })
        .unwrap();
        let listed = start.elapsed();
        SortSpec::default().sort(&mut all);
        let sorted = start.elapsed();
        println!(
            "round {round}: first chunk {:?}, full listing {:?}, + natural sort {:?} ({} entries)",
            first.unwrap(),
            listed,
            sorted,
            all.len()
        );
        assert_eq!(all.len(), 100_000);
        assert!(first.unwrap().as_millis() < 30, "first chunk target < 30 ms");
    }
}
