use crate::UpdateError;
use std::path::{Path, PathBuf};
use std::process::Command;

pub const BUNDLE_ID: &str = "dev.zen.folders";
/// The app bundle inside update disk images.
pub const APP_NAME: &str = "Zen Folders.app";

fn info(app: &Path) -> Option<(String, String)> {
    let v = plist::Value::from_file(app.join("Contents/Info.plist")).ok()?;
    let d = v.as_dictionary()?;
    Some((d.get("CFBundleIdentifier")?.as_string()?.to_owned(), d.get("CFBundleShortVersionString")?.as_string()?.to_owned()))
}

/// Mounts the verified DMG, copies its "Zen Folders.app" next to `current_app` as a hidden staging bundle,
/// and checks its identity. Returns the staged path.
pub fn stage(dmg: &Path, current_app: &Path, version: &str) -> Result<PathBuf, UpdateError> {
    let parent = current_app.parent().ok_or_else(|| UpdateError::Stage("no parent folder".into()))?;
    // Can we write next to the installed app? (No privilege escalation.)
    let probe = parent.join(format!(".zen-write-test-{}", std::process::id()));
    if std::fs::write(&probe, b"").is_err() {
        return Err(UpdateError::Permission);
    }
    let _ = std::fs::remove_file(&probe);

    let mount = tempfile_dir("zen-mount")?;
    let ok = Command::new("/usr/bin/hdiutil")
        .args(["attach", "-nobrowse", "-readonly", "-noautoopen", "-mountpoint"])
        .arg(&mount)
        .arg(dmg)
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false);
    if !ok {
        let _ = std::fs::remove_dir(&mount);
        return Err(UpdateError::Stage("the update disk image couldn't be opened".into()));
    }
    let staged = parent.join(format!(".ZenFolders-update-{version}.app"));
    let _ = std::fs::remove_dir_all(&staged);
    let copied = Command::new("/usr/bin/ditto").arg(mount.join(APP_NAME)).arg(&staged).status().map(|s| s.success()).unwrap_or(false);
    let _ = Command::new("/usr/bin/hdiutil").args(["detach", "-quiet"]).arg(&mount).status();
    let _ = std::fs::remove_dir(&mount);
    if !copied {
        let _ = std::fs::remove_dir_all(&staged);
        return Err(UpdateError::Stage("Zen Folders.app wasn't found in the update".into()));
    }
    match info(&staged) {
        Some((id, v)) if id == BUNDLE_ID && v == version => Ok(staged),
        other => {
            let _ = std::fs::remove_dir_all(&staged);
            Err(UpdateError::Stage(format!("unexpected app in the update: {other:?}")))
        }
    }
}

fn tempfile_dir(prefix: &str) -> std::io::Result<PathBuf> {
    let p = std::env::temp_dir().join(format!("{prefix}-{}-{}", std::process::id(), std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0)));
    std::fs::create_dir_all(&p)?;
    Ok(p)
}

fn sh_quote(p: &Path) -> String {
    format!("'{}'", p.to_string_lossy().replace('\'', r"'\''"))
}

/// The swap script: wait for `pid` to exit, replace the bundle (with rollback), relaunch.
pub fn helper_script(staged: &Path, current: &Path, pid: u32, relaunch: bool) -> String {
    let backup = current.with_extension("app.zen-backup");
    let (s, c, b) = (sh_quote(staged), sh_quote(current), sh_quote(&backup));
    let open = if relaunch { format!("/usr/bin/open {c}") } else { String::from(":") };
    format!(
        r#"#!/bin/sh
# Zen updater helper: replaces the app once the running copy has quit.
i=0
while kill -0 {pid} 2>/dev/null && [ $i -lt 150 ]; do sleep 0.2; i=$((i+1)); done
rm -rf {b}
if mv {c} {b} && mv {s} {c}; then
  rm -rf {b}
else
  [ -e {c} ] || mv {b} {c}
  rm -rf {s}
fi
{open}
"#
    )
}

/// Starts the detached helper that swaps `staged` into `current` after process `pid` exits.
pub fn install(staged: &Path, current: &Path, pid: u32, relaunch: bool) -> Result<(), UpdateError> {
    let dir = crate::cache_dir();
    std::fs::create_dir_all(&dir)?;
    let script = dir.join("install-update.sh");
    std::fs::write(&script, helper_script(staged, current, pid, relaunch))?;
    Command::new("/usr/bin/nohup")
        .arg("/bin/sh")
        .arg(&script)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()?;
    Ok(())
}
