use super::{
    join_url, local_config_path, parse_cfg_lines, resolve_entry_path, resolve_target_path,
    RemoteConfig, RemoteManifest,
};
use anyhow::{Context, Result};
use reqwest::header::{HeaderValue, ETAG, IF_MODIFIED_SINCE, IF_NONE_MATCH, LAST_MODIFIED};
use reqwest::{Client, StatusCode};
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::{fs, path::Path};

#[derive(Clone)]
struct CachedText {
    etag: Option<HeaderValue>,
    modified: Option<HeaderValue>,
    text: Arc<str>,
}
static RESPONSES: Mutex<VecDeque<(String, CachedText)>> = Mutex::new(VecDeque::new());
const CACHE_BYTES: usize = 8 * 1024 * 1024;

fn remember(key: String, entry: CachedText) {
    let mut cache = RESPONSES.lock().unwrap_or_else(|err| err.into_inner());
    cache.retain(|(old, _)| old != &key);
    if entry.text.len() > CACHE_BYTES || (entry.etag.is_none() && entry.modified.is_none()) {
        return;
    }
    cache.push_back((key, entry));
    let mut bytes: usize = cache.iter().map(|(_, v)| v.text.len()).sum();
    while cache.len() > 128 || bytes > CACHE_BYTES {
        if let Some((_, v)) = cache.pop_front() {
            bytes -= v.text.len();
        }
    }
}

pub(super) async fn fetch_text_optional(
    client: &Client,
    url: &str,
    parameter: (&str, &str),
) -> Result<Option<String>> {
    for with_query in [true, false] {
        let mut request = client.get(url);
        if with_query {
            request = request.query(&[parameter]);
        }
        let key = (parameter.0 == "v").then(|| format!("{url}\n{}\n{with_query}", parameter.1));
        let cached = key.as_ref().and_then(|key| {
            RESPONSES
                .lock()
                .unwrap_or_else(|err| err.into_inner())
                .iter()
                .find(|(old, _)| old == key)
                .map(|(_, v)| v.clone())
        });
        if let Some(old) = &cached {
            if let Some(etag) = &old.etag {
                request = request.header(IF_NONE_MATCH, etag);
            }
            if let Some(modified) = &old.modified {
                request = request.header(IF_MODIFIED_SINCE, modified);
            }
        }
        let response = request
            .send()
            .await
            .with_context(|| format!("Failed to request '{url}'"))?;
        match response.status() {
            StatusCode::NOT_MODIFIED => {
                return Ok(Some(
                    cached
                        .context("Unexpected HTTP 304 without a cached representation")?
                        .text
                        .to_string(),
                ))
            }
            StatusCode::NOT_FOUND | StatusCode::FORBIDDEN if with_query => continue,
            StatusCode::NOT_FOUND => return Ok(None),
            status if !status.is_success() => {
                anyhow::bail!("Request to '{url}' failed with HTTP {status}")
            }
            _ => {}
        }
        let etag = response.headers().get(ETAG).cloned();
        let modified = response.headers().get(LAST_MODIFIED).cloned();
        let bytes = response
            .bytes()
            .await
            .with_context(|| format!("Failed to read response from '{url}'"))?;
        let text = String::from_utf8_lossy(&bytes).into_owned();
        let prefix: String = text
            .trim_start_matches('\u{feff}')
            .trim_start()
            .chars()
            .take(16)
            .flat_map(char::to_lowercase)
            .collect();
        if prefix.starts_with("<!doctype html") || prefix.starts_with("<html") {
            anyhow::bail!("SkunkCrafts depot returned a web page for '{url}'");
        }
        if let Some(key) = key {
            remember(
                key,
                CachedText {
                    etag,
                    modified,
                    text: Arc::from(text.as_str()),
                },
            );
        }
        return Ok(Some(text));
    }
    unreachable!("the plain URL always returns a result")
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct DepotNotes {
    pub changelog: Option<String>,
    pub readme: Option<String>,
}

pub(crate) fn installed_notes(root: &Path, kind: &str, folder: &str) -> Result<DepotNotes> {
    let target = resolve_target_path(root, kind, folder)?;
    let cfg = local_config_path(&target).context("Missing SkunkCrafts configuration")?;
    let fields = parse_cfg_lines(&fs::read_to_string(cfg)?);
    let note = |key: &str, default: &str| -> Result<Option<String>> {
        let name = fields
            .get(key)
            .filter(|v| !v.is_empty())
            .cloned()
            .or_else(|| {
                fs::read_dir(&target)
                    .ok()?
                    .flatten()
                    .map(|e| e.file_name())
                    .find(|name| name.eq_ignore_ascii_case(default))
                    .map(|name| name.to_string_lossy().into())
            });
        let Some(name) = name else { return Ok(None) };
        let path = resolve_entry_path(&target, &name)?;
        if !path.is_file() {
            return Ok(None);
        }
        let text = String::from_utf8_lossy(&fs::read(path)?).into_owned();
        Ok((!text.trim().is_empty()).then_some(text))
    };
    Ok(DepotNotes {
        changelog: note("changelog", "changelog.txt")?,
        readme: note("readme", "readme.txt")?,
    })
}

pub(super) async fn notes(
    client: &Client,
    base: &str,
    config: &RemoteConfig,
    manifest: &mut RemoteManifest,
) -> Option<DepotNotes> {
    async fn read(
        client: &Client,
        base: &str,
        version: &str,
        path: Option<&str>,
    ) -> Result<Option<String>> {
        let Some(path) = path else { return Ok(None) };
        let url = join_url(base, path)?;
        fetch_text_optional(client, &url, ("v", version)).await
    }
    let find = |name: &str| {
        manifest
            .whitelist
            .iter()
            .find(|entry| entry.path.eq_ignore_ascii_case(name))
            .map(|entry| entry.path.as_str())
    };
    let (changelog, readme) = tokio::join!(
        read(
            client,
            base,
            &config.version,
            config
                .changelog
                .as_deref()
                .or_else(|| find("changelog.txt"))
        ),
        read(
            client,
            base,
            &config.version,
            config.readme.as_deref().or_else(|| find("readme.txt"))
        )
    );
    let mut optional = |result: Result<Option<String>>| match result {
        Ok(value) => value.filter(|value| !value.trim().is_empty()),
        Err(error) => {
            manifest.warnings.push(error.to_string());
            None
        }
    };
    let notes = DepotNotes {
        changelog: optional(changelog),
        readme: optional(readme),
    };
    (notes.changelog.is_some() || notes.readme.is_some()).then_some(notes)
}
