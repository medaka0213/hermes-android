//! Checking for newer releases of Hermes Lite.
//!
//! On APT-managed Linux systems the client reads the repository's `Packages` index directly from
//! GitHub Pages (no API rate limit, and only announces versions that are already installable via
//! `apt`). Elsewhere it checks the GitHub Releases API.

use std::cmp::Ordering;
use std::time::Duration;

use serde_json::Value;

use crate::net::{self, Endpoint};

pub const APT_ORIGIN: &str = "https://medaka0213.github.io";
pub const APT_PACKAGES_PATH: &str = "/hermes-android/apt/dists/stable/main/binary-amd64/Packages";
pub const GITHUB_API_ORIGIN: &str = "https://api.github.com";
pub const GITHUB_RELEASES_PATH: &str = "/repos/medaka0213/hermes-android/releases?per_page=10";
pub const RELEASES_PAGE_PREFIX: &str = "https://github.com/medaka0213/hermes-android/releases/";

const UPDATE_TIMEOUT: Duration = Duration::from_secs(10);
const APT_BODY_LIMIT: u64 = 512 << 10;
const GITHUB_BODY_LIMIT: u64 = 2 << 20;

/// Parsed Hermes Lite version matching Debian ordering (`~trial` / `-trial` sorts before release).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Version {
    pub major: u64,
    pub minor: u64,
    pub patch: u64,
    /// `None` is a final release; `Some(None)` is `-trial` / `~trial`; `Some(Some(n))` is `-trial.n`.
    pub trial: Option<Option<u64>>,
}

impl Version {
    /// Parses `0.10.2-trial`, `v0.10.2-trial.1`, `0.10.2~trial`, or `0.10.2`.
    pub fn parse(raw: &str) -> Option<Self> {
        let s = raw.trim().strip_prefix('v').unwrap_or(raw.trim());
        let (nums, trial) = if let Some((base, suffix)) = s.split_once("-trial").or_else(|| s.split_once("~trial")) {
            let rev = if suffix.is_empty() {
                None
            } else {
                let digits = suffix.strip_prefix('.')?;
                if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
                    return None;
                }
                Some(digits.parse::<u64>().ok()?)
            };
            (base, Some(rev))
        } else {
            (s, None)
        };
        let mut parts = nums.split('.');
        let major = parts.next()?.parse::<u64>().ok()?;
        let minor = parts.next()?.parse::<u64>().ok()?;
        let patch = parts.next()?.parse::<u64>().ok()?;
        if parts.next().is_some() {
            return None;
        }
        Some(Self { major, minor, patch, trial })
    }

    /// Canonical tag name without leading `v` (`0.10.2-trial`, `0.10.2-trial.1`, or `0.10.2`).
    pub fn tag_version(&self) -> String {
        match self.trial {
            None => format!("{}.{}.{}", self.major, self.minor, self.patch),
            Some(None) => format!("{}.{}.{}-trial", self.major, self.minor, self.patch),
            Some(Some(n)) => format!("{}.{}.{}-trial.{n}", self.major, self.minor, self.patch),
        }
    }
}

impl Ord for Version {
    fn cmp(&self, other: &Self) -> Ordering {
        (self.major, self.minor, self.patch)
            .cmp(&(other.major, other.minor, other.patch))
            .then_with(|| match (self.trial, other.trial) {
                (None, None) => Ordering::Equal,
                (None, Some(_)) => Ordering::Greater,
                (Some(_), None) => Ordering::Less,
                (Some(a), Some(b)) => a.cmp(&b),
            })
    }
}

impl PartialOrd for Version {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Release {
    pub version: String,
    pub parsed: Version,
    pub url: String,
}

/// Finds the highest `hermes-desktop` version listed in a Debian `Packages` index.
pub fn parse_apt_packages(text: &str) -> Option<Release> {
    let mut best: Option<Release> = None;
    for stanza in text.split("\n\n") {
        let mut package = None;
        let mut version = None;
        for line in stanza.lines() {
            if let Some(val) = line.strip_prefix("Package:") {
                package = Some(val.trim());
            } else if let Some(val) = line.strip_prefix("Version:") {
                version = Some(val.trim());
            }
        }
        if package != Some("hermes-desktop") {
            continue;
        }
        let Some(ver_str) = version else { continue };
        let Some(parsed) = Version::parse(ver_str) else { continue };
        if best.as_ref().is_none_or(|b| parsed > b.parsed) {
            let tag = parsed.tag_version();
            best = Some(Release {
                url: format!("{RELEASES_PAGE_PREFIX}tag/v{tag}"),
                version: format!("v{tag}"),
                parsed,
            });
        }
    }
    best
}

/// Finds the highest non-draft release from the GitHub Releases API JSON array.
pub fn parse_github_releases(body: &[u8]) -> Option<Release> {
    let items: Value = serde_json::from_slice(body).ok()?;
    let list = items.as_array()?;
    let mut best: Option<Release> = None;
    for item in list {
        if item.get("draft").and_then(Value::as_bool).unwrap_or(false) {
            continue;
        }
        let Some(tag) = item.get("tag_name").and_then(Value::as_str) else { continue };
        let Some(parsed) = Version::parse(tag) else { continue };
        let url = item
            .get("html_url")
            .and_then(Value::as_str)
            .filter(|u| u.starts_with(RELEASES_PAGE_PREFIX))
            .map(ToString::to_string)
            .unwrap_or_else(|| format!("{RELEASES_PAGE_PREFIX}tag/v{}", parsed.tag_version()));
        if best.as_ref().is_none_or(|b| parsed > b.parsed) {
            best = Some(Release {
                version: format!("v{}", parsed.tag_version()),
                parsed,
                url,
            });
        }
    }
    best
}

/// Checks the published APT repository index for a version newer than `current`.
pub async fn fetch_apt_latest(current: &str) -> Result<Option<Release>, String> {
    let current = Version::parse(current).ok_or("現在のバージョンを読み取れません")?;
    let ep = Endpoint::parse(APT_ORIGIN)?;
    let ua = format!("hermes-desktop/{}", current.tag_version());
    let resp = net::exchange_within(UPDATE_TIMEOUT, &ep, "GET", APT_PACKAGES_PATH, &[("User-Agent", &ua)], &[], APT_BODY_LIMIT)
        .await
        .map_err(net::io_reason)?;
    if resp.status != 200 {
        return Err(format!("更新情報の取得に失敗しました（HTTP {}）", resp.status));
    }
    let text = String::from_utf8_lossy(&resp.body);
    let latest = parse_apt_packages(&text);
    Ok(latest.filter(|r| r.parsed > current))
}

/// Checks GitHub Releases for a version newer than `current`.
pub async fn fetch_github_latest(current: &str) -> Result<Option<Release>, String> {
    let current = Version::parse(current).ok_or("現在のバージョンを読み取れません")?;
    let ep = Endpoint::parse(GITHUB_API_ORIGIN)?;
    let ua = format!("hermes-desktop/{}", current.tag_version());
    let headers = [("User-Agent", ua.as_str()), ("X-GitHub-Api-Version", "2022-11-28")];
    let resp = net::exchange_within(UPDATE_TIMEOUT, &ep, "GET", GITHUB_RELEASES_PATH, &headers, &[], GITHUB_BODY_LIMIT)
        .await
        .map_err(net::io_reason)?;
    if resp.status == 429 || resp.status == 403 {
        return Err("更新確認の回数上限に達しました。しばらく待ってから試してください".into());
    }
    if resp.status != 200 {
        return Err(format!("更新情報の取得に失敗しました（HTTP {}）", resp.status));
    }
    let latest = parse_github_releases(&resp.body);
    Ok(latest.filter(|r| r.parsed > current))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_follow_debian_trial_order() {
        let v = |s| Version::parse(s).unwrap();
        assert_eq!(v("0.10.2~trial"), v("v0.10.2-trial"));
        assert!(v("0.10.1~trial") < v("0.10.1~trial.1"));
        assert!(v("0.10.1~trial.1") < v("0.10.1~trial.2"));
        assert!(v("0.10.1~trial.2") < v("0.10.1"));
        assert!(v("0.10.1") < v("0.10.2~trial"));
        assert!(v("0.9.9") < v("0.10.0-trial"));
        assert_eq!(v("0.10.2~trial").tag_version(), "0.10.2-trial");
        assert_eq!(v("0.10.2~trial.3").tag_version(), "0.10.2-trial.3");
        assert_eq!(v("1.0.0").tag_version(), "1.0.0");
        assert_eq!(Version::parse("main"), None);
        assert_eq!(Version::parse("0.10"), None);
        assert_eq!(Version::parse("0.10.1-trial.abc"), None);
        assert_eq!(Version::parse("0.10.1-rc1"), None);
    }

    #[test]
    fn apt_packages_picks_highest_version() {
        let idx = "\
Package: hermes-desktop
Version: 0.10.1~trial
Architecture: amd64

Package: other-app
Version: 9.9.9
Architecture: amd64

Package: hermes-desktop
Version: 0.10.2~trial
Architecture: amd64
";
        let got = parse_apt_packages(idx).unwrap();
        assert_eq!(got.version, "v0.10.2-trial");
        assert_eq!(got.url, "https://github.com/medaka0213/hermes-android/releases/tag/v0.10.2-trial");
    }

    #[test]
    fn github_releases_skips_drafts_and_rejects_foreign_urls() {
        let json = br#"[
            {"tag_name": "v0.11.0-trial", "draft": true, "html_url": "https://github.com/medaka0213/hermes-android/releases/tag/v0.11.0-trial"},
            {"tag_name": "v0.10.2-trial", "draft": false, "html_url": "https://evil.example/fake"},
            {"tag_name": "v0.10.1-trial", "draft": false, "html_url": "https://github.com/medaka0213/hermes-android/releases/tag/v0.10.1-trial"}
        ]"#;
        let got = parse_github_releases(json).unwrap();
        assert_eq!(got.version, "v0.10.2-trial");
        assert_eq!(got.url, "https://github.com/medaka0213/hermes-android/releases/tag/v0.10.2-trial");
    }
}
