//! End-to-end updater tests against a local HTTP server (no real GitHub calls) and a real DMG.
#![allow(clippy::unwrap_used, clippy::expect_used)] // test-only helpers
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::AtomicBool;
use zen_update::*;

fn fake_app(dir: &Path, version: &str, id: &str) -> PathBuf {
    let app = dir.join(APP_NAME);
    std::fs::create_dir_all(app.join("Contents/MacOS")).unwrap();
    std::fs::write(
        app.join("Contents/Info.plist"),
        format!(r#"<?xml version="1.0" encoding="UTF-8"?><plist version="1.0"><dict>
<key>CFBundleIdentifier</key><string>{id}</string>
<key>CFBundleShortVersionString</key><string>{version}</string></dict></plist>"#),
    )
    .unwrap();
    std::fs::write(app.join("Contents/MacOS/zen"), format!("version {version}")).unwrap();
    app
}

fn make_dmg(t: &Path, version: &str, id: &str) -> PathBuf {
    let src = t.join(format!("src-{version}"));
    std::fs::create_dir_all(&src).unwrap();
    fake_app(&src, version, id);
    let dmg = t.join(format!("ZenFolders-{version}.dmg"));
    let ok = Command::new("/usr/bin/hdiutil")
        .args(["create", "-quiet", "-fs", "HFS+", "-volname", "ZenTest", "-srcfolder"])
        .arg(&src)
        .arg(&dmg)
        .status()
        .unwrap()
        .success();
    assert!(ok, "hdiutil create");
    dmg
}

/// Serves the release JSON (with ETag) and the three assets until the test ends.
fn serve(dmg: PathBuf, sha: String, sig: String) -> String {
    let server = tiny_http::Server::http("127.0.0.1:0").unwrap();
    let base = format!("http://{}", server.server_addr().to_ip().unwrap());
    let b2 = base.clone();
    std::thread::spawn(move || {
        for req in server.incoming_requests() {
            let url = req.url().to_string();
            let etag_hit = req.headers().iter().any(|h| h.field.equiv("If-None-Match") && h.value.as_str() == "\"v2\"");
            let resp = if url.ends_with("/releases/latest") {
                if etag_hit {
                    tiny_http::Response::from_data(Vec::new()).with_status_code(304)
                } else {
                    let json = format!(
                        r#"{{"tag_name":"v2.0.0","html_url":"{b2}/page","draft":false,"prerelease":false,"body":"notes",
"assets":[{{"name":"ZenFolders-2.0.0.dmg","browser_download_url":"{b2}/dl/ZenFolders-2.0.0.dmg"}},
{{"name":"ZenFolders-2.0.0.dmg.sha256","browser_download_url":"{b2}/dl/ZenFolders-2.0.0.dmg.sha256"}},
{{"name":"ZenFolders-2.0.0.dmg.sig","browser_download_url":"{b2}/dl/ZenFolders-2.0.0.dmg.sig"}}]}}"#
                    );
                    tiny_http::Response::from_data(json.into_bytes())
                        .with_header(tiny_http::Header::from_bytes(&b"ETag"[..], &b"\"v2\""[..]).unwrap())
                }
            } else if url.ends_with(".dmg") {
                tiny_http::Response::from_data(std::fs::read(&dmg).unwrap())
            } else if url.ends_with(".sha256") {
                tiny_http::Response::from_data(sha.clone().into_bytes())
            } else if url.ends_with(".sig") {
                tiny_http::Response::from_data(sig.clone().into_bytes())
            } else {
                tiny_http::Response::from_data(Vec::new()).with_status_code(404)
            };
            let _ = req.respond(resp);
        }
    });
    base
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

#[test]
fn check_download_verify_stage_install() {
    let t = tempfile::tempdir().unwrap();
    let t = t.path().canonicalize().unwrap();
    let dmg = make_dmg(&t, "2.0.0", BUNDLE_ID);
    let (sk, pk) = keygen().unwrap();
    let sha = format!("{}  ZenFolders-2.0.0.dmg\n", hex(&digest_file(&dmg).unwrap()));
    let sig = sign_file(&dmg, &sk).unwrap();
    let base = serve(dmg.clone(), sha, sig);
    let cfg = Config { repo: Some("example/zen".into()), public_key: public_key_from_text(&pk), api_base: base };

    // Check: newer release found; ETag makes the next check a cheap 304.
    let res = check(&cfg, "1.0.0", None).unwrap();
    let release = res.release.clone().expect("update offered");
    assert_eq!(release.version.to_string(), "2.0.0");
    assert_eq!(res.etag.as_deref(), Some("\"v2\""));
    let again = check(&cfg, "1.0.0", res.etag.as_deref()).unwrap();
    assert!(again.release.is_none());
    assert!(check(&cfg, "2.0.0", None).unwrap().release.is_none(), "not newer");

    // Download + verify.
    let cache = t.join("cache");
    let mut last = (0, 0);
    let d = download(&release, &cache, &mut |done, total| last = (done, total), &AtomicBool::new(false)).unwrap();
    assert!(last.0 > 0 && last.0 == last.1);
    verify(&d.dmg, &d.sha256, &d.signature, cfg.public_key.as_ref().unwrap()).unwrap();

    // Stage next to an "installed" 1.0.0 app.
    let apps = t.join("Applications");
    std::fs::create_dir_all(&apps).unwrap();
    let installed = fake_app(&apps, "1.0.0", BUNDLE_ID);
    let staged = stage(&d.dmg, &installed, "2.0.0").unwrap();
    assert!(staged.ends_with(".ZenFolders-update-2.0.0.app"));
    assert!(stage(&d.dmg, &installed, "3.0.0").is_err(), "version mismatch rejected");

    // Swap helper: wait for a (short-lived) "Zen" process, then replace the bundle.
    let mut fake_zen = Command::new("/bin/sleep").arg("0.3").spawn().unwrap();
    let script = helper_script(&staged, &installed, fake_zen.id(), false);
    let out = Command::new("/bin/sh").arg("-c").arg(&script).output().unwrap();
    let _ = fake_zen.wait();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    assert_eq!(std::fs::read_to_string(installed.join("Contents/MacOS/zen")).unwrap(), "version 2.0.0");
    assert!(!staged.exists());
    assert!(!installed.with_extension("app.zen-backup").exists());
}

#[test]
fn tampered_download_is_rejected_and_wrong_bundle_not_staged() {
    let t = tempfile::tempdir().unwrap();
    let t = t.path().canonicalize().unwrap();
    let dmg = make_dmg(&t, "2.0.0", "com.evil.app");
    let (sk, pk) = keygen().unwrap();
    let (_, other_pk) = keygen().unwrap();
    let sha = hex(&digest_file(&dmg).unwrap());
    let sig = sign_file(&dmg, &sk).unwrap();
    // Signed by a key the app doesn't trust → verification fails.
    assert!(matches!(verify(&dmg, &sha, &sig, &public_key_from_text(&other_pk).unwrap()), Err(UpdateError::Verification)));
    // Even a correctly signed image with the wrong bundle identity isn't staged.
    verify(&dmg, &sha, &sig, &public_key_from_text(&pk).unwrap()).unwrap();
    let apps = t.join("Applications");
    std::fs::create_dir_all(&apps).unwrap();
    let installed = fake_app(&apps, "1.0.0", BUNDLE_ID);
    assert!(matches!(stage(&dmg, &installed, "2.0.0"), Err(UpdateError::Stage(_))));
    assert!(!apps.join(".ZenFolders-update-2.0.0.app").exists());
}

#[test]
fn failed_swap_keeps_the_installed_app() {
    let t = tempfile::tempdir().unwrap();
    let apps = t.path().join("Applications");
    std::fs::create_dir_all(&apps).unwrap();
    let installed = fake_app(&apps, "1.0.0", BUNDLE_ID);
    let missing = apps.join(".ZenFolders-update-9.app");
    let script = helper_script(&missing, &installed, 999_999, false);
    Command::new("/bin/sh").arg("-c").arg(&script).status().unwrap();
    assert_eq!(std::fs::read_to_string(installed.join("Contents/MacOS/zen")).unwrap(), "version 1.0.0", "rolled back");
}

#[test]
fn unconfigured_builds_never_check() {
    let cfg = Config { repo: None, public_key: None, api_base: "http://127.0.0.1:9".into() };
    assert!(!cfg.can_check());
    assert!(matches!(check(&cfg, "1.0.0", None), Err(UpdateError::NotConfigured)));
}

#[test]
fn notify_only_without_key_or_signed_assets() {
    // A plain release (only a DMG attached) on a repo checked without a public key.
    let server = tiny_http::Server::http("127.0.0.1:0").unwrap();
    let base = format!("http://{}", server.server_addr().to_ip().unwrap());
    let b2 = base.clone();
    std::thread::spawn(move || {
        for req in server.incoming_requests() {
            let json = format!(r#"{{"tag_name":"v9.0.0","html_url":"{b2}/releases/tag/v9.0.0","draft":false,"prerelease":false,"body":"big release",
"assets":[{{"name":"ZenFolders-9.0.0.dmg","browser_download_url":"{b2}/dl/ZenFolders-9.0.0.dmg"}}]}}"#);
            let _ = req.respond(tiny_http::Response::from_data(json.into_bytes()));
        }
    });
    let cfg = Config { repo: Some("example/zen".into()), public_key: None, api_base: base.clone() };
    assert!(cfg.can_check());
    let rel = check(&cfg, "1.2.1", None).unwrap().release.expect("newer version announced");
    assert_eq!(rel.version.to_string(), "9.0.0");
    assert_eq!(rel.page_url, format!("{base}/releases/tag/v9.0.0"));
    assert!(!cfg.can_install(&rel), "no key and no signature: download page only");
    let err = download(&rel, &std::env::temp_dir(), &mut |_, _| {}, &AtomicBool::new(false));
    assert!(matches!(err, Err(UpdateError::NoAsset)), "never downloads unsigned updates");
}

#[test]
fn default_repo_is_the_official_one() {
    assert_eq!(DEFAULT_REPO, "SanketHiremath/zen_folders");
}
