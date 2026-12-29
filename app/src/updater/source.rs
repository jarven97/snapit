//! Release source discovery (GitHub API, Atom feed fallback, and env overrides).

use std::io::Read as _;

use anyhow::Result;
use serde::Deserialize;

use super::http;
use super::manifest::{is_newer, parse_version};
use super::{Localize as _, MANIFEST_TIMEOUT, MAX_MANIFEST_BYTES, UpdateError};

// -- update source -------------------------------------------------------------

/// Where releases are looked up.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Source {
    pub(super) manifest_url: String,
    pub(super) page_url: String,
}

/// `owner/repo` from a GitHub URL, `None` for anything else or for the
/// `OWNER` placeholder that ships in Cargo.toml.
pub(super) fn parse_repo(value: &str) -> Option<String> {
    let value = value.trim().trim_end_matches('/');
    let value = value.strip_suffix(".git").unwrap_or(value);
    let path = ["https://github.com/", "http://github.com/", "github.com/"]
        .iter()
        .find_map(|prefix| value.strip_prefix(prefix))
        .unwrap_or(value);
    let mut parts = path.split('/');
    let (owner, name) = (parts.next()?, parts.next()?);
    let valid = |s: &str| {
        !s.is_empty()
            && s.chars()
                .all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c))
    };
    (parts.next().is_none() && valid(owner) && valid(name) && !owner.eq_ignore_ascii_case("OWNER"))
        .then(|| format!("{owner}/{name}"))
}

/// The repository named at build time by `SNAPIT_UPDATE_REPO` or, failing
/// that, by `repository` in Cargo.toml.
pub(crate) fn repo() -> Option<String> {
    let configured = option_env!("SNAPIT_UPDATE_REPO").filter(|s| !s.trim().is_empty());
    parse_repo(configured.unwrap_or(env!("CARGO_PKG_REPOSITORY")))
}

/// Public web page of the source repository, when one is configured.
pub fn repo_url() -> Option<String> {
    repo().map(|repo| format!("https://github.com/{repo}"))
}

/// Lets a debug build test updates against a local server.
pub(super) fn override_source() -> Option<Source> {
    #[cfg(debug_assertions)]
    if let Ok(manifest_url) = std::env::var("SNAPIT_UPDATE_MANIFEST_URL") {
        let page_url = repo().map_or_else(|| manifest_url.clone(), |repo| release_page(&repo));
        return Some(Source {
            manifest_url,
            page_url,
        });
    }
    None
}

/// Whether this build knows where to look for updates.
pub fn is_configured() -> bool {
    override_source().is_some() || repo().is_some()
}

/// Resolve the newest release's manifest, pre-releases included:
/// `releases/latest` skips them, so beta builds would never see an update.
/// The API is rate-limited for anonymous callers, so a failure falls back to
/// github.com's own release pages.
pub(super) fn resolve_source() -> Result<Source> {
    if let Some(source) = override_source() {
        return Ok(source);
    }
    let Some(repo) = repo() else {
        return Err(UpdateError::new("update.not_configured").into());
    };
    api_source(&repo).or_else(|_| web_source(&repo))
}

pub(super) fn api_source(repo: &str) -> Result<Source> {
    let url = format!("https://api.github.com/repos/{repo}/releases?per_page=20");
    let text = get_text(&url)?;
    let entries: Vec<ReleaseEntry> =
        serde_json::from_str(&text).localize("update.error.releases")?;
    newest_release(&entries).ok_or_else(|| UpdateError::new("update.error.releases").into())
}

/// The Atom feed and a release's asset fragment are ordinary web pages, so
/// they do not share the API's anonymous rate limit.
pub(super) fn web_source(repo: &str) -> Result<Source> {
    let feed = get_text(&format!("https://github.com/{repo}/releases.atom"))?;
    let tags = atom_tags(&feed, repo);
    let tag = newest_tag(&tags).ok_or_else(|| UpdateError::new("update.error.releases"))?;
    let html = get_text(&format!(
        "https://github.com/{repo}/releases/expanded_assets/{tag}"
    ))?;
    let manifest_url = expanded_manifest_url(&html, tag)
        .ok_or_else(|| UpdateError::new("update.error.releases"))?;
    Ok(Source {
        manifest_url,
        page_url: format!("https://github.com/{repo}/releases/tag/{tag}"),
    })
}

pub(super) fn get_text(url: &str) -> Result<String> {
    let cancel = http::CancelToken::default();
    let mut body = http::get(url, MANIFEST_TIMEOUT, MAX_MANIFEST_BYTES, &cancel)
        .localize("update.error.network")?;
    let mut text = String::new();
    body.read_to_string(&mut text)
        .localize("update.error.network")?;
    body.finish().localize("update.error.network")?;
    Ok(text)
}

/// One entry of the GitHub release list.
#[derive(Debug, Deserialize)]
pub(super) struct ReleaseEntry {
    pub(super) tag_name: String,
    pub(super) html_url: String,
    #[serde(default)]
    pub(super) draft: bool,
    #[serde(default)]
    pub(super) assets: Vec<EntryAsset>,
}

#[derive(Debug, Deserialize)]
pub(super) struct EntryAsset {
    pub(super) name: String,
    pub(super) browser_download_url: String,
}

/// The highest-versioned published release carrying a `latest.json`; drafts,
/// unparsable tags and releases without the manifest are skipped.
pub(super) fn newest_release(entries: &[ReleaseEntry]) -> Option<Source> {
    let mut best: Option<(&ReleaseEntry, &str)> = None;
    for entry in entries {
        if entry.draft || parse_version(&entry.tag_name).is_none() {
            continue;
        }
        let Some(asset) = entry
            .assets
            .iter()
            .find(|asset| asset.name == "latest.json")
        else {
            continue;
        };
        if best.is_none_or(|(best, _)| is_newer(&entry.tag_name, &best.tag_name)) {
            best = Some((entry, &asset.browser_download_url));
        }
    }
    best.map(|(entry, url)| Source {
        manifest_url: url.to_string(),
        page_url: entry.html_url.clone(),
    })
}

/// Release tags linked by the Atom feed for `repo`, in feed order.
pub(super) fn atom_tags(feed: &str, repo: &str) -> Vec<String> {
    let needle = format!("/{repo}/releases/tag/");
    let mut tags = Vec::new();
    let mut rest = feed;
    while let Some(at) = rest.find(&needle) {
        rest = &rest[at + needle.len()..];
        let end = rest.find('"').unwrap_or(rest.len());
        let tag = &rest[..end];
        if parse_version(tag).is_some() && !tags.iter().any(|t| t == tag) {
            tags.push(tag.to_string());
        }
        rest = &rest[end..];
    }
    tags
}

pub(super) fn newest_tag(tags: &[String]) -> Option<&String> {
    tags.iter()
        .reduce(|best, tag| if is_newer(tag, best) { tag } else { best })
}

/// The `latest.json` link inside a release's expanded-assets fragment, whose
/// hrefs are root-relative.
pub(super) fn expanded_manifest_url(html: &str, tag: &str) -> Option<String> {
    let needle = format!("/releases/download/{tag}/latest.json");
    let at = html.find(&needle)?;
    let start = html[..at].rfind('"')? + 1;
    let url = &html[start..at + needle.len()];
    if url.starts_with('/') {
        Some(format!("https://github.com{url}"))
    } else if url.starts_with("https://github.com/") {
        Some(url.to_string())
    } else {
        None
    }
}

#[cfg(debug_assertions)]
pub(super) fn release_page(repo: &str) -> String {
    format!("https://github.com/{repo}/releases/latest")
}
