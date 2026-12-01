use anyhow::{anyhow, bail, Context, Result};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};

use super::{parse_bool, parse_cfg_lines, resolve_module_url, RemoteConfig, LOCAL_CFG_FILE};

const V4_STATE_DIR: &str = "skunkcrafts";
const BETA_CFG_FILE: &str = "skunkcrafts_updater_beta.cfg";
const LEGACY_BETA_CFG_FILE: &str = "skunkcraft_updater_beta.cfg";

#[derive(Debug, PartialEq, Eq)]
pub(super) struct LocalConfig {
    pub(super) cfg_path: PathBuf,
    pub(super) version: Option<String>,
    pub(super) liveries: bool,
    pub(super) disabled: bool,
    pub(super) main_url: String,
    pub(super) main_name: Option<String>,
    pub(super) channels: BTreeMap<String, Channel>,
    inactive: HashSet<String>,
    pub(super) selected: Option<Channel>,
    pub(super) has_legacy_beta: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Channel {
    pub(super) name: String,
    pub(super) url: String,
    pub(super) public: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SkunkChannelChoices {
    pub selected: Option<String>,
    pub main_label: String,
    pub channels: Vec<String>,
}

impl LocalConfig {
    fn remote_offers<'a>(
        &'a self,
        remote: &'a RemoteConfig,
    ) -> impl Iterator<Item = (&'a String, &'a String)> {
        remote.public_channels.iter().filter(|(name, url)| {
            !self.inactive.contains(*name)
                && !self.channels.contains_key(*name)
                && !same_depot(url, &self.main_url)
                && !self
                    .channels
                    .values()
                    .any(|known| same_depot(url, &known.url))
        })
    }

    pub(super) fn choices(&self, remote: Option<&RemoteConfig>) -> Option<SkunkChannelChoices> {
        if self.has_legacy_beta {
            return None;
        }
        let mut channels: Vec<_> = self.channels.keys().cloned().collect();
        if let Some(remote) = remote {
            channels.extend(self.remote_offers(remote).map(|(name, _)| name.clone()));
            channels.sort();
        }
        let main_label = remote
            .and_then(|cfg| cfg.main_name.as_ref())
            .or(self.main_name.as_ref());
        if main_label.is_none() && channels.is_empty() {
            return None;
        }
        let main_label = main_label
            .filter(|name| !is_main(name) && !channels.contains(name))
            .map_or("Main", String::as_str);
        Some(SkunkChannelChoices {
            selected: Some(
                self.selected
                    .as_ref()
                    .map_or("stable", |ch| &ch.name)
                    .to_owned(),
            ),
            main_label: main_label.to_owned(),
            channels,
        })
    }
}

pub(crate) fn local_config_path(target: &Path) -> Option<PathBuf> {
    let main = target.join(LOCAL_CFG_FILE);
    if main.is_file() {
        return Some(main);
    }
    if let Some(path) = fs::read_dir(target).ok().and_then(|entries| {
        entries.flatten().find_map(|entry| {
            let path = entry.path();
            (entry.file_name().eq_ignore_ascii_case(LOCAL_CFG_FILE) && path.is_file())
                .then_some(path)
        })
    }) {
        return Some(path);
    }
    let early_v4 = target.join(V4_STATE_DIR).join("updater.cfg");
    early_v4.is_file().then_some(early_v4)
}

fn read_cfg_if_present(path: &Path) -> Result<Option<HashMap<String, String>>> {
    match fs::read_to_string(path) {
        Ok(content) => Ok(Some(parse_cfg_lines(&content))),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error).with_context(|| format!("Failed to read '{}'", path.display())),
    }
}

fn field<'a>(fields: &'a HashMap<String, String>, key: &str) -> Option<&'a str> {
    fields
        .get(key)
        .map(String::as_str)
        .filter(|v| !v.is_empty())
}

fn is_main(name: &str) -> bool {
    name.eq_ignore_ascii_case("stable") || name.eq_ignore_ascii_case("Main")
}

pub(super) fn public_channels(fields: &HashMap<String, String>) -> BTreeMap<String, String> {
    fields
        .iter()
        .filter_map(|(key, value)| {
            let name = key.strip_prefix("channel.")?.trim();
            let lower = name.to_ascii_lowercase();
            if name.is_empty()
                || is_main(name)
                || lower.ends_with(".module")
                || lower.ends_with(".zone")
                || super::ensure_http_or_https(value).is_err()
            {
                return None;
            }
            Some((name.to_string(), value.clone()))
        })
        .collect()
}

fn stored_channels(
    state_dir: &Path,
) -> Result<(HashMap<String, HashMap<String, String>>, HashSet<String>)> {
    let mut active = HashMap::new();
    let mut inactive = HashSet::new();
    let entries = match fs::read_dir(state_dir.join("channels")) {
        Ok(entries) => entries,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok((active, inactive)),
        Err(error) => return Err(error).context("Failed to read SkunkCrafts channels"),
    };

    for entry in entries {
        let entry = entry?;
        let name = entry.file_name();
        let name = name.to_string_lossy();
        let enabled = name.ends_with(".cfg");
        if !enabled && !name.ends_with(".cfg.removed") && !name.ends_with(".cfg.withdrawn") {
            continue;
        }
        let Some(fields) = read_cfg_if_present(&entry.path())? else {
            continue;
        };
        let Some(channel) = field(&fields, "channel").map(str::to_owned) else {
            continue;
        };
        // The official updater sanitizes filenames independently from the channel name.
        if enabled {
            if active.insert(channel.clone(), fields).is_some() {
                bail!("SkunkCrafts channel '{channel}' has multiple definitions");
            }
        } else {
            inactive.insert(channel);
        }
    }

    inactive.retain(|name| !active.contains_key(name));
    Ok((active, inactive))
}

fn tester_channel(
    fields: &HashMap<String, String>,
    default_name: &str,
    main_zone: Option<&str>,
) -> Result<Channel> {
    let module = field(fields, "module").context("SkunkCrafts beta config is missing 'module|'")?;
    Ok(Channel {
        name: field(fields, "channel").unwrap_or(default_name).to_owned(),
        url: resolve_module_url(field(fields, "zone").or(main_zone), module)?,
        public: false,
    })
}

fn tester_enabled(fields: &HashMap<String, String>) -> bool {
    field(fields, "enabled")
        .and_then(parse_bool)
        .unwrap_or(true)
}

fn named_tester_files(target: &Path) -> Result<Vec<(String, PathBuf)>> {
    let mut files = Vec::new();
    for entry in fs::read_dir(target)? {
        let entry = entry?;
        let filename = entry.file_name();
        let Some(name) = filename
            .to_str()
            .and_then(|filename| filename.strip_prefix("skunkcrafts_updater_beta_"))
            .and_then(|name| name.strip_suffix(".cfg"))
            .filter(|name| !name.is_empty())
        else {
            continue;
        };
        files.push((name.to_owned(), entry.path()));
    }
    files.sort();
    Ok(files)
}

pub(super) fn same_depot(first: &str, second: &str) -> bool {
    let Ok(mut first) = reqwest::Url::parse(first) else {
        return false;
    };
    let Ok(mut second) = reqwest::Url::parse(second) else {
        return false;
    };
    first.set_fragment(None);
    second.set_fragment(None);
    first == second
        || (first.origin() == second.origin()
            && first.username() == second.username()
            && first.password() == second.password()
            && first.query() == second.query()
            && first.path().trim_end_matches('/') == second.path().trim_end_matches('/'))
}

pub(super) fn read_local_config(target: &Path, use_beta: Option<bool>) -> Result<LocalConfig> {
    read_config(target, use_beta, None)
}

pub(crate) fn local_channel_choices(
    root: &Path,
    item_type: &str,
    folder_name: &str,
) -> Result<Option<SkunkChannelChoices>> {
    let target = super::resolve_target_path(root, item_type, folder_name)?;
    if local_config_path(&target).is_none() {
        return Ok(None);
    }
    match read_local_config(&target, None) {
        Ok(local) => Ok(local.choices(None)),
        Err(_) => {
            // A missing or ambiguous selection must still allow choosing a valid depot.
            let mut choices = read_config(&target, None, Some("stable"))?.choices(None);
            if let Some(choices) = &mut choices {
                choices.selected = None;
            }
            Ok(choices)
        }
    }
}

pub(crate) async fn select_channel(
    root: &Path,
    item_type: &str,
    folder_name: &str,
    name: &str,
) -> Result<()> {
    if name.is_empty() || name.trim() != name || name.contains(['|', '\r', '\n']) {
        bail!("Invalid SkunkCrafts channel name");
    }
    let target = super::resolve_target_path(root, item_type, folder_name)?;
    let local = read_config(&target, None, Some("stable"))?;
    if local.has_legacy_beta || local.inactive.contains(name) {
        bail!("SkunkCrafts channel '{name}' is unavailable");
    }

    // Locally known choices, especially Main, remain usable if the current depot is offline.
    let remote_offer = if name != "stable" && !local.channels.contains_key(name) {
        let current = read_local_config(&target, None)?;
        let client = super::update_client(std::time::Duration::from_secs(20))?;
        let depot = super::resolve_remote_depot(&client, &current)
            .await?
            .context("SkunkCrafts depot configuration was not found")?;
        let (_, url) = current
            .remote_offers(&depot.config)
            .find(|(key, _)| key.as_str() == name)
            .with_context(|| format!("SkunkCrafts channel '{name}' is unavailable"))?;
        if read_local_config(&target, None)? != current {
            bail!(super::CHANNEL_CHANGED);
        }
        Some(url.clone())
    } else {
        None
    };

    let dir = channel_state_dir(&target, V4_STATE_DIR)?;
    if let Some(url) = remote_offer {
        // The official updater reads the name inside the cfg, independently of the filename.
        let channels_dir = channel_state_dir(&dir, "channels")?;
        let path = channels_dir.join(format!("public-{:x}.cfg", Sha256::digest(name.as_bytes())));
        write_channel_cfg(
            &path,
            &format!("channel|{name}\nzone|custom\nmodule|{url}\npublic|true\n"),
        )?;
    }
    let path = dir.join("channel.cfg");
    let content = match fs::read_to_string(&path) {
        Ok(content) => content,
        Err(error) if error.kind() == ErrorKind::NotFound => String::new(),
        Err(error) => return Err(error.into()),
    };
    let mut lines: Vec<_> = content
        .lines()
        .filter(|line| {
            !line
                .split_once('|')
                .is_some_and(|(key, _)| key.trim().eq_ignore_ascii_case("channel"))
        })
        .collect();
    let selection = format!("channel|{name}");
    lines.push(&selection);
    write_channel_cfg(&path, &(lines.join("\n") + "\n"))
}

fn channel_state_dir(parent: &Path, name: &str) -> Result<PathBuf> {
    let path = parent.join(name);
    fs::create_dir_all(&path)?;
    Ok(crate::path_utils::validate_child_path(parent, &path)?)
}

fn write_channel_cfg(path: &Path, content: &str) -> Result<()> {
    let mut temp =
        tempfile::NamedTempFile::new_in(path.parent().context("Missing cfg directory")?)?;
    temp.write_all(content.as_bytes())?;
    temp.persist(path)
        .with_context(|| format!("Failed to save '{}'", path.display()))?;
    Ok(())
}

fn configured_channels(
    fields: &HashMap<String, String>,
    stored: &HashMap<String, HashMap<String, String>>,
    inactive: &HashSet<String>,
    main_url: &str,
) -> BTreeMap<String, Channel> {
    let mut channels = BTreeMap::new();
    let mut add = |name: &str, url: String, public: bool| {
        if !is_main(name)
            && !name.is_empty()
            && !name.contains('|')
            && !inactive.contains(name)
            && !same_depot(&url, main_url)
        {
            channels.insert(
                name.to_owned(),
                Channel {
                    name: name.to_owned(),
                    url,
                    public,
                },
            );
        }
    };
    for (name, url) in public_channels(fields) {
        if !stored.contains_key(&name) {
            add(&name, url, true);
        }
    }
    for (key, module) in fields {
        if let Some(name) = key
            .strip_prefix("channel.")
            .and_then(|k| k.strip_suffix(".module"))
        {
            if stored.contains_key(name) {
                continue;
            }
            if let Ok(url) =
                resolve_module_url(field(fields, &format!("channel.{name}.zone")), module)
            {
                add(name, url, false);
            }
        }
    }
    for (name, fields) in stored {
        if let Some(url) = field(fields, "module")
            .and_then(|module| resolve_module_url(field(fields, "zone"), module).ok())
        {
            add(
                name,
                url,
                field(fields, "public").and_then(parse_bool) == Some(true),
            );
        }
    }
    channels
}

fn read_config(
    target: &Path,
    use_beta: Option<bool>,
    requested: Option<&str>,
) -> Result<LocalConfig> {
    let cfg_path = local_config_path(target)
        .ok_or_else(|| anyhow!("Missing '{}' in '{}'", LOCAL_CFG_FILE, target.display()))?;
    let fields = read_cfg_if_present(&cfg_path)?
        .with_context(|| format!("Missing '{}'", cfg_path.display()))?;
    let main_zone = field(&fields, "zone");
    let main_url = resolve_module_url(
        main_zone,
        field(&fields, "module").context("SkunkCrafts config is missing 'module|'")?,
    )?;
    let state_dir = target.join(V4_STATE_DIR);
    // v4.1+ persists selection separately. See Part 3 of the publishing guide:
    // https://updater.skunkcrafts.com/PUBLISHING.html
    let selection = read_cfg_if_present(&state_dir.join("channel.cfg"))?;
    let inline = field(&fields, "channel");
    let (stored, inactive) = stored_channels(&state_dir)?;
    let mut channels = configured_channels(&fields, &stored, &inactive, &main_url);

    let named_testers = named_tester_files(target)?;
    let legacy_beta = match read_cfg_if_present(&target.join(BETA_CFG_FILE))? {
        Some(fields) => Some(fields),
        None => read_cfg_if_present(&target.join(LEGACY_BETA_CFG_FILE))?,
    };
    let v4 = selection.is_some()
        || inline.is_some()
        || state_dir.is_dir()
        || !named_testers.is_empty()
        || (!channels.is_empty() && legacy_beta.is_none())
        || fields
            .keys()
            .any(|key| key.starts_with("channel.") && key.ends_with(".module"));
    let (selected, has_legacy_beta) = if v4 {
        let selected_name = match (requested, &selection) {
            (Some(name), _) => Some(name),
            (None, Some(fields)) => {
                Some(field(fields, "channel").context("Invalid SkunkCrafts channel selection")?)
            }
            (None, None) => inline,
        };
        let mut testers = Vec::new();
        if let Some(fields) = legacy_beta {
            testers.push(("beta".to_owned(), fields));
        }
        for (name, path) in named_testers {
            if let Some(fields) = read_cfg_if_present(&path)? {
                testers.push((name, fields));
            }
        }
        let stored_depots: Vec<_> = stored
            .keys()
            .filter_map(|name| channels.get(name).map(|ch| ch.url.clone()))
            .collect();
        let mut pending: Vec<Channel> = Vec::new();
        for (name, fields) in testers {
            let channel = match tester_channel(&fields, &name, main_zone) {
                Ok(channel) => channel,
                Err(error) if selected_name.is_none() && tester_enabled(&fields) => {
                    return Err(error)
                }
                Err(_) => continue,
            };
            if is_main(&channel.name)
                || channel.name.contains('|')
                || inactive.contains(&channel.name)
                || same_depot(&main_url, &channel.url)
                || stored.contains_key(&channel.name)
                || stored_depots
                    .iter()
                    .any(|url| same_depot(url, &channel.url))
            {
                continue;
            }
            if tester_enabled(&fields)
                && !pending.iter().any(|ch| same_depot(&ch.url, &channel.url))
            {
                pending.push(channel.clone());
            }
            channels.entry(channel.name.clone()).or_insert(channel);
        }
        let channel = match selected_name {
            Some(name) if is_main(name) => None,
            Some(name) if inactive.contains(name) => {
                bail!("Selected SkunkCrafts channel '{name}' is no longer available");
            }
            Some(name) => Some(channels.get(name).cloned().with_context(|| {
                format!("Selected SkunkCrafts channel '{name}' has no depot configuration")
            })?),
            None if pending.len() <= 1 => pending.pop(),
            None => bail!("Select a SkunkCrafts channel before updating"),
        };
        (channel, false)
    } else if let Some(beta) = legacy_beta {
        let selected = if use_beta.unwrap_or_else(|| tester_enabled(&beta)) {
            Some(tester_channel(&beta, "beta", main_zone)?)
        } else {
            None
        };
        (selected, true)
    } else {
        (None, false)
    };

    Ok(LocalConfig {
        cfg_path,
        version: field(&fields, "version").map(str::to_owned),
        disabled: field(&fields, "disabled")
            .and_then(parse_bool)
            .unwrap_or(false),
        liveries: field(&fields, "liveries")
            .and_then(parse_bool)
            .unwrap_or(true),
        main_url,
        main_name: v4.then(|| field(&fields, "main_name").unwrap_or("Main").to_owned()),
        channels,
        inactive,
        selected,
        has_legacy_beta,
    })
}

pub(super) fn is_protected_path(rel_path: &str) -> bool {
    let mut parts = rel_path.split('/');
    let root = parts.next().unwrap_or_default().to_ascii_lowercase();
    root == V4_STATE_DIR
        || (parts.next().is_none()
            && (matches!(
                root.as_str(),
                LOCAL_CFG_FILE
                    | BETA_CFG_FILE
                    | LEGACY_BETA_CFG_FILE
                    | "skunkcrafts_updater_ignore.txt"
            ) || (root.starts_with("skunkcrafts_updater_beta_") && root.ends_with(".cfg"))))
}
