//! `zen-sign keygen/sign/verify` round trip in a temp dir (never touches ~/.config).
#![allow(clippy::unwrap_used, clippy::expect_used)] // test-only helpers
use std::process::Command;

#[test]
fn keygen_sign_verify() {
    let t = tempfile::tempdir().unwrap();
    let key = t.path().join("signing.key");
    let public = t.path().join("public.txt");
    let bin = env!("CARGO_BIN_EXE_zen-sign");
    let run = |args: &[&str]| {
        Command::new(bin).args(args).env("ZEN_SIGNING_KEY", &key).env("ZEN_PUBLIC_KEY_FILE", &public).output().unwrap()
    };
    assert!(run(&["keygen"]).status.success());
    use std::os::unix::fs::PermissionsExt;
    assert_eq!(std::fs::metadata(&key).unwrap().permissions().mode() & 0o777, 0o600, "private key is owner-only");
    assert!(!run(&["keygen"]).status.success(), "refuses to overwrite an existing key");

    let f = t.path().join("ZenFolders-1.0.1.dmg");
    std::fs::write(&f, b"pretend dmg").unwrap();
    let digest = zen_update::digest_file(&f).unwrap();
    let hex: String = digest.iter().map(|b| format!("{b:02x}")).collect();
    std::fs::write(t.path().join("ZenFolders-1.0.1.dmg.sha256"), format!("{hex}  ZenFolders-1.0.1.dmg\n")).unwrap();
    assert!(run(&["sign", f.to_str().unwrap()]).status.success());
    let v = run(&["verify", f.to_str().unwrap()]);
    assert!(v.status.success(), "{}", String::from_utf8_lossy(&v.stderr));
    std::fs::write(&f, b"tampered").unwrap();
    assert!(!run(&["verify", f.to_str().unwrap()]).status.success());
}
