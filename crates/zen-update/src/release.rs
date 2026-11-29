use semver::Version;
use serde::Deserialize;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Release {
    pub version: Version,
    pub notes: String,
    pub page_url: String,
    /// Signed installer assets; present only on releases made with `scripts/release.sh`.
    pub assets: Option<InstallAssets>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InstallAssets {
    pub dmg_url: String,
    pub sha256_url: String,
    pub sig_url: String,
}

#[derive(Deserialize)]
struct GhRelease {
    tag_name: String,
    #[serde(default)]
    body: Option<String>,
    html_url: String,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    prerelease: bool,
    #[serde(default)]
    assets: Vec<GhAsset>,
}

#[derive(Deserialize)]
struct GhAsset {
    name: String,
    browser_download_url: String,
}

/// Parses GitHub's `releases/latest` JSON. Drafts, pre-releases and unparseable tags yield `None`.
/// Installer assets are optional: without them the release can still be announced (notify-only).
pub fn parse_latest(json: &str) -> Result<Option<Release>, crate::UpdateError> {
    let r: GhRelease = serde_json::from_str(json).map_err(|e| crate::UpdateError::Network(format!("bad response: {e}")))?;
    if r.draft || r.prerelease {
        return Ok(None);
    }
    let Ok(version) = Version::parse(r.tag_name.trim_start_matches('v')) else { return Ok(None) };
    if !version.pre.is_empty() {
        return Ok(None);
    }
    let base = format!("ZenFolders-{version}.dmg");
    let find = |name: &str| r.assets.iter().find(|a| a.name == name).map(|a| a.browser_download_url.clone());
    let assets = match (find(&base), find(&format!("{base}.sha256")), find(&format!("{base}.sig"))) {
        (Some(dmg_url), Some(sha256_url), Some(sig_url)) => Some(InstallAssets { dmg_url, sha256_url, sig_url }),
        _ => None,
    };
    Ok(Some(Release { version, notes: r.body.unwrap_or_default(), page_url: r.html_url, assets }))
}

/// Offer `release` if it is newer than `current` and not the version the user skipped.
pub fn should_offer(release: &Release, current: &str, skipped: Option<&str>) -> bool {
    let Ok(cur) = Version::parse(current) else { return false };
    if skipped.and_then(|s| Version::parse(s).ok()).is_some_and(|s| s == release.version) {
        return false;
    }
    release.version > cur
}

#[cfg(test)]
mod tests {
    use super::*;

    const FIXTURE: &str = include_str!("../tests/fixtures/latest.json");

    #[test]
    fn parses_github_release() {
        let r = parse_latest(FIXTURE).unwrap().unwrap();
        assert_eq!(r.version, Version::new(1, 1, 0));
        let a = r.assets.as_ref().unwrap();
        assert!(a.dmg_url.ends_with("/ZenFolders-1.1.0.dmg"));
        assert!(a.sha256_url.ends_with("/ZenFolders-1.1.0.dmg.sha256"));
        assert!(a.sig_url.ends_with("/ZenFolders-1.1.0.dmg.sig"));
        assert!(r.notes.contains("Batch rename"));
        assert_eq!(r.page_url, "https://github.com/example/zen/releases/tag/v1.1.0");
    }

    #[test]
    fn skips_drafts_prereleases_and_missing_assets() {
        let draft = FIXTURE.replace("\"draft\": false", "\"draft\": true");
        assert_eq!(parse_latest(&draft).unwrap(), None);
        let pre = FIXTURE.replace("\"prerelease\": false", "\"prerelease\": true");
        assert_eq!(parse_latest(&pre).unwrap(), None);
        let beta = FIXTURE.replace("\"v1.1.0\"", "\"v1.2.0-beta.1\"");
        assert_eq!(parse_latest(&beta).unwrap(), None);
        // A plain release (just a DMG, no signature) is still announced, but not installable.
        let no_sig = FIXTURE.replace("ZenFolders-1.1.0.dmg.sig", "ZenFolders-1.1.0.dmg.asc");
        let r = parse_latest(&no_sig).unwrap().unwrap();
        assert_eq!(r.version, Version::new(1, 1, 0));
        assert!(r.assets.is_none());
    }

    #[test]
    fn offer_rules() {
        let r = parse_latest(FIXTURE).unwrap().unwrap();
        assert!(should_offer(&r, "1.0.0", None));
        assert!(!should_offer(&r, "1.1.0", None));
        assert!(!should_offer(&r, "1.2.0", None));
        assert!(!should_offer(&r, "1.0.0", Some("1.1.0")), "skipped");
        assert!(should_offer(&r, "1.0.0", Some("1.0.5")), "skipping an older version doesn't hide a newer one");
    }
}
