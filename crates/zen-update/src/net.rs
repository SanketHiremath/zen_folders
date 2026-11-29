use crate::{parse_latest, Config, Release, UpdateError};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CheckResult {
    /// The latest release if it's newer than `current` (skip logic is the caller's).
    pub release: Option<Release>,
    pub etag: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Downloaded {
    pub dmg: PathBuf,
    pub sha256: String,
    pub signature: String,
}

fn agent() -> ureq::Agent {
    ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(60)))
        .http_status_as_error(false)
        .user_agent("ZenFolders-Updater")
        .build()
        .new_agent()
}

fn net(e: ureq::Error) -> UpdateError {
    UpdateError::Network(e.to_string())
}

/// Asks GitHub for the latest release. `etag` from a previous check enables a cheap 304 reply
/// (then `release` is None and the old ETag is returned).
pub fn check(cfg: &Config, current: &str, etag: Option<&str>) -> Result<CheckResult, UpdateError> {
    let repo = cfg.repo.as_deref().ok_or(UpdateError::NotConfigured)?;
    let url = format!("{}/repos/{repo}/releases/latest", cfg.api_base.trim_end_matches('/'));
    let mut req = agent().get(&url).header("Accept", "application/vnd.github+json");
    if let Some(e) = etag {
        req = req.header("If-None-Match", e);
    }
    let mut resp = req.call().map_err(net)?;
    let status = resp.status().as_u16();
    let new_etag = resp.headers().get("etag").and_then(|v| v.to_str().ok()).map(str::to_owned);
    match status {
        304 => Ok(CheckResult { release: None, etag: etag.map(str::to_owned) }),
        200 => {
            let body = resp.body_mut().read_to_string().map_err(net)?;
            let release = parse_latest(&body)?.filter(|r| semver::Version::parse(current).is_ok_and(|c| r.version > c));
            Ok(CheckResult { release, etag: new_etag })
        }
        404 => Ok(CheckResult { release: None, etag: None }), // no releases yet
        403 | 429 => Err(UpdateError::RateLimited),
        s => Err(UpdateError::Network(format!("HTTP {s}"))),
    }
}

fn get_text(url: &str) -> Result<String, UpdateError> {
    let mut resp = agent().get(url).call().map_err(net)?;
    if resp.status().as_u16() != 200 {
        return Err(UpdateError::Network(format!("HTTP {} for {url}", resp.status().as_u16())));
    }
    resp.body_mut().read_to_string().map_err(net)
}

/// Downloads the DMG plus its checksum and signature into `dir`.
/// `progress(done, total)`; partial files are removed on error or cancel.
pub fn download(release: &Release, dir: &Path, progress: &mut dyn FnMut(u64, u64), cancel: &AtomicBool) -> Result<Downloaded, UpdateError> {
    let assets = release.assets.as_ref().ok_or(UpdateError::NoAsset)?;
    std::fs::create_dir_all(dir)?;
    let sha256 = get_text(&assets.sha256_url)?;
    let signature = get_text(&assets.sig_url)?;
    let name = format!("ZenFolders-{}.dmg", release.version);
    let dmg = dir.join(&name);
    let partial = dir.join(format!("{name}.partial"));
    let result = (|| {
        let resp = agent().get(&assets.dmg_url).call().map_err(net)?;
        if resp.status().as_u16() != 200 {
            return Err(UpdateError::Network(format!("HTTP {}", resp.status().as_u16())));
        }
        let total = resp.headers().get("content-length").and_then(|v| v.to_str().ok()).and_then(|s| s.parse().ok()).unwrap_or(0);
        let mut reader = resp.into_body().into_reader();
        let mut out = std::fs::File::create(&partial)?;
        let mut buf = vec![0u8; 256 * 1024];
        let mut done = 0u64;
        loop {
            if cancel.load(Ordering::Relaxed) {
                return Err(UpdateError::Cancelled);
            }
            let n = reader.read(&mut buf)?;
            if n == 0 {
                break;
            }
            out.write_all(&buf[..n])?;
            done += n as u64;
            progress(done, total);
        }
        out.flush()?;
        std::fs::rename(&partial, &dmg)?;
        Ok(())
    })();
    if let Err(e) = result {
        let _ = std::fs::remove_file(&partial);
        return Err(e);
    }
    Ok(Downloaded { dmg, sha256, signature })
}
