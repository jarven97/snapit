//! Semantic version comparison, release manifest parsing, and asset selection.

use std::collections::HashMap;

use anyhow::Result;
use serde::Deserialize;

use super::{Localize as _, UpdateError};

pub(super) const CHECK_INTERVAL_SECS: i64 = 24 * 60 * 60;
const MAX_NOTES_CHARS: usize = 4000;

/// Key of this platform's archive in the manifest, such as `macos-aarch64`.
pub(super) fn platform_key() -> String {
    format!("{}-{}", std::env::consts::OS, std::env::consts::ARCH)
}

/// `major.minor.patch` and the pre-release part of a version such as
/// `v1.2.3-beta.1+build`.
pub(super) fn parse_version(version: &str) -> Option<([u64; 3], Option<&str>)> {
    let version = version.trim();
    let version = version.strip_prefix('v').unwrap_or(version);
    let version = version.split('+').next()?;
    let (core, pre) = match version.split_once('-') {
        // Semver identifiers only: the pre-release part ends up in a temp
        // directory name, so it must not carry path separators.
        Some((core, pre))
            if !pre.is_empty()
                && pre.split('.').all(|id| {
                    !id.is_empty() && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
                }) =>
        {
            (core, Some(pre))
        }
        Some(_) => return None,
        None => (version, None),
    };
    let mut numbers = core.split('.').map(|n| n.parse::<u64>().ok());
    let parsed = [numbers.next()??, numbers.next()??, numbers.next()??];
    numbers.next().is_none().then_some((parsed, pre))
}

/// Semver precedence of two pre-release parts.
fn compare_pre(a: &str, b: &str) -> std::cmp::Ordering {
    use std::cmp::Ordering;
    let mut a = a.split('.');
    let mut b = b.split('.');
    loop {
        let ordering = match (a.next(), b.next()) {
            (None, None) => return Ordering::Equal,
            (None, Some(_)) => Ordering::Less,
            (Some(_), None) => Ordering::Greater,
            (Some(x), Some(y)) => match (x.parse::<u64>(), y.parse::<u64>()) {
                (Ok(x), Ok(y)) => x.cmp(&y),
                (Ok(_), Err(_)) => Ordering::Less,
                (Err(_), Ok(_)) => Ordering::Greater,
                (Err(_), Err(_)) => x.cmp(y),
            },
        };
        if ordering != Ordering::Equal {
            return ordering;
        }
    }
}

/// Whether `candidate` is a later version than `current`; unparsable
/// versions never are.
pub(super) fn is_newer(candidate: &str, current: &str) -> bool {
    use std::cmp::Ordering;
    let (Some((a, a_pre)), Some((b, b_pre))) = (parse_version(candidate), parse_version(current))
    else {
        return false;
    };
    match a.cmp(&b) {
        Ordering::Equal => match (a_pre, b_pre) {
            (None, Some(_)) => true,
            (Some(x), Some(y)) => compare_pre(x, y) == Ordering::Greater,
            _ => false,
        },
        ordering => ordering == Ordering::Greater,
    }
}

#[derive(Debug, Deserialize)]
pub(super) struct Manifest {
    pub(super) version: String,
    #[serde(default)]
    pub(super) notes: String,
    #[serde(default)]
    pub(super) assets: HashMap<String, Asset>,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub(crate) struct Asset {
    pub(crate) url: String,
    pub(crate) sha256: String,
    pub(crate) size: u64,
}

/// A release newer than the running app.
#[derive(Clone, Debug)]
pub(crate) struct Release {
    pub(crate) version: String,
    pub(crate) notes: String,
    /// The archive for this platform, `None` when the release has none.
    pub(crate) asset: Option<Asset>,
}

pub(super) fn parse_manifest(text: &str) -> Result<Manifest> {
    let manifest: Manifest = serde_json::from_str(text).localize("update.error.manifest")?;
    if parse_version(&manifest.version).is_none() {
        return Err(UpdateError::new("update.error.manifest")
            .detail(&manifest.version)
            .into());
    }
    Ok(manifest)
}

pub(super) fn is_allowed_update_url(url: &str, allow_http: bool) -> bool {
    if url.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return false;
    }
    if allow_http {
        url.starts_with("https://") || url.starts_with("http://")
    } else {
        url.starts_with("https://github.com/")
            || url.starts_with("https://objects.githubusercontent.com/")
            || url.starts_with("https://release-assets.githubusercontent.com/")
    }
}

/// The usable archive for `key`: an HTTPS URL (HTTP permitted only in debug
/// builds for local test servers) and a well-formed checksum.
pub(super) fn select_asset(manifest: &Manifest, key: &str) -> Option<Asset> {
    let asset = manifest.assets.get(key)?;
    let checksum_ok =
        asset.sha256.len() == 64 && asset.sha256.chars().all(|c| c.is_ascii_hexdigit());
    let url_ok = is_allowed_update_url(&asset.url, cfg!(debug_assertions));
    if !checksum_ok || !url_ok || asset.size == 0 {
        log::warn!(
            "updater: rejected asset '{key}' (url_ok={url_ok}, checksum_ok={checksum_ok}, size={})",
            asset.size
        );
        return None;
    }
    Some(asset.clone())
}

/// macOS installs by hand from a disk image; older manifests only carry the
/// zip, which a user can still unpack themselves.
pub(super) fn update_asset(manifest: &Manifest, key: &str) -> Option<Asset> {
    #[cfg(target_os = "macos")]
    if let Some(dmg) = select_asset(manifest, &format!("{key}-dmg")) {
        return Some(dmg);
    }
    select_asset(manifest, key)
}

/// Whether the version carries a pre-release part such as `-beta.1`.
pub(super) fn is_pre(version: &str) -> bool {
    parse_version(version).is_some_and(|(_, pre)| pre.is_some())
}

/// A stable build moving to a pre-release confirms once before downloading;
/// every other combination downloads directly.
pub(crate) fn needs_confirm(current: &str, target: &str) -> bool {
    parse_version(current).is_some_and(|(_, pre)| pre.is_none()) && is_pre(target)
}

/// The release in `manifest` when it is newer than `current`.
pub(super) fn evaluate(manifest: Manifest, current: &str, key: &str) -> Option<Release> {
    if !is_newer(&manifest.version, current) {
        return None;
    }
    Some(Release {
        asset: update_asset(&manifest, key),
        version: manifest.version.trim().trim_start_matches('v').to_string(),
        notes: truncate_notes(manifest.notes.trim(), MAX_NOTES_CHARS),
    })
}

pub(super) fn truncate_notes(notes: &str, max_chars: usize) -> String {
    match notes.char_indices().nth(max_chars) {
        Some((end, _)) => format!("{}…", notes[..end].trim_end()),
        None => notes.to_string(),
    }
}

pub(super) fn due(last_check: Option<i64>, now: i64) -> bool {
    last_check.is_none_or(|last| now - last >= CHECK_INTERVAL_SECS || last > now)
}

/// File name of a download URL, ignoring any query.
pub(super) fn url_file_name(url: &str) -> String {
    let path = url.split(['?', '#']).next().unwrap_or_default();
    let name = path.rsplit('/').next().unwrap_or_default();
    let safe = !name.is_empty()
        && name != "."
        && name != ".."
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c));
    if safe {
        name.to_string()
    } else {
        "update-package".to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn enforces_https_policy_for_update_urls() {
        let trusted_https = "https://github.com/owner/repo/releases/download/v1.0.0/pkg.dmg";
        let trusted_cdn = "https://objects.githubusercontent.com/pkg.dmg";
        let untrusted_https = format!("{}://updates.invalid/pkg.dmg", "https");
        let http_url = format!("{}://updates.invalid/pkg.dmg", "http");
        assert!(is_allowed_update_url(trusted_https, false));
        assert!(is_allowed_update_url(trusted_cdn, false));
        assert!(!is_allowed_update_url(&untrusted_https, false));
        assert!(is_allowed_update_url(&untrusted_https, true));
        assert!(!is_allowed_update_url(&http_url, false));
        assert!(is_allowed_update_url(&http_url, true));
        assert!(!is_allowed_update_url("pkg.dmg", true));
        assert!(!is_allowed_update_url("", true));
    }
}
