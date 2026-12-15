//! Self-update from GitHub Releases. Downloads are accepted only if their SHA-256 matches the
//! published checksum **and** an Ed25519 signature verifies against the public key built into
//! the app (`packaging/update-public-key.txt`). No `unsafe`.
#![forbid(unsafe_code)]

mod install;
mod net;
mod release;
mod verify;

pub use install::{helper_script, install, stage, APP_NAME, BUNDLE_ID};
pub use net::{check, download, CheckResult, Downloaded};
pub use release::{parse_latest, should_offer, InstallAssets, Release};
pub use verify::{digest_file, keygen, public_key_from_text, sign_file, verify};

use std::path::PathBuf;

#[derive(Debug, thiserror::Error)]
pub enum UpdateError {
    #[error("{}", zen_core::i18n::tr("Updates aren't configured for this build"))]
    NotConfigured,
    #[error("{}", zen_core::i18n::trf("Couldn't reach the update server: {0}", &[&.0]))]
    Network(String),
    #[error("{}", zen_core::i18n::tr("GitHub's rate limit was reached; try again later"))]
    RateLimited,
    #[error("{}", zen_core::i18n::tr("The latest release is missing its installer files"))]
    NoAsset,
    #[error("{}", zen_core::i18n::tr("This update couldn't be verified and was not installed"))]
    Verification,
    #[error("{}", zen_core::i18n::trf("The update couldn't be prepared: {0}", &[&.0]))]
    Stage(String),
    #[error("{}", zen_core::i18n::tr("Zen can't replace itself here (no write permission). Download the update manually."))]
    Permission,
    #[error("{}", zen_core::i18n::tr("cancelled"))]
    Cancelled,
    #[error("{0}")]
    Io(#[from] std::io::Error),
}

/// Where updates come from and how they are verified.
#[derive(Clone, Debug)]
pub struct Config {
    /// `owner/repo` on GitHub.
    pub repo: Option<String>,
    pub public_key: Option<ed25519_dalek::VerifyingKey>,
    /// API base URL (overridable for tests).
    pub api_base: String,
}

/// Where official releases are published.
pub const DEFAULT_REPO: &str = "SanketHiremath/zen_folders";

/// The public key compiled into this build (empty file ⇒ none).
const EMBEDDED_KEY: &str = include_str!("../../../packaging/update-public-key.txt");

impl Config {
    /// Build-time defaults (the official repository), overridable with `ZEN_UPDATE_REPO`
    /// at build or run time; an empty value turns update checks off.
    pub fn from_env() -> Self {
        let repo = std::env::var("ZEN_UPDATE_REPO")
            .ok()
            .or_else(|| option_env!("ZEN_UPDATE_REPO").map(str::to_owned))
            .unwrap_or_else(|| DEFAULT_REPO.to_owned());
        let repo = Some(repo).filter(|r| r.contains('/'));
        Config { repo, public_key: public_key_from_text(EMBEDDED_KEY), api_base: "https://api.github.com".into() }
    }

    /// New versions can be looked up and announced (no key needed).
    pub fn can_check(&self) -> bool {
        self.repo.is_some()
    }

    /// Verified in-app installation is possible (needs the embedded public key).
    pub fn can_install(&self, release: &Release) -> bool {
        self.can_check() && self.public_key.is_some() && release.assets.is_some()
    }
}

/// Download cache: `~/Library/Caches/zen/updates`.
pub fn cache_dir() -> PathBuf {
    dirs::cache_dir().unwrap_or_else(std::env::temp_dir).join("zen").join("updates")
}
