//! `cargo test --release -p zen-preview --test perf -- --ignored --nocapture`
use std::time::Instant;

#[test]
#[ignore]
fn text_preview_256k_c_file() {
    let t = tempfile::tempdir().unwrap();
    let p = t.path().join("big.c");
    let mut src = String::new();
    let mut i = 0;
    while src.len() < 256 * 1024 {
        src.push_str(&format!("static int handler_{i}(struct device *dev, uint32_t flags) {{ /* irq {i} */ return gpio_pin_set(dev, {i} % 32, flags & 0x{i:x}); }}\n"));
        i += 1;
    }
    std::fs::write(&p, &src).unwrap();
    let _ = zen_preview::highlight(&zen_preview::load_text(&p).unwrap(), false); // warm syntect assets
    for dark in [false, true] {
        let start = Instant::now();
        let tp = zen_preview::load_text(&p).unwrap();
        let loaded = start.elapsed();
        let lines = zen_preview::highlight(&tp, dark);
        let el = start.elapsed();
        println!("dark={dark}: load {loaded:?}, load + highlight {} lines in {el:?}", lines.len());
        assert!(el.as_millis() < 30, "target < 30 ms");
    }
}
