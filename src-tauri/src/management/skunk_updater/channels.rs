use anyhow::{anyhow, bail, Context, Result};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use super::{
    parse_bool, parse_cfg_lines, resolve_module_url, RemoteConfig, CHANNEL_CHANGED, LOCAL_CFG_FILE,
};

const STATE_DIR: &str = "skunkcrafts";
const BETA_CFG: &str = "skunkcrafts_updater_beta.cfg";
const LEGACY_BETA_CFG: &str = "skunkcraft_updater_beta.cfg";
const MAIN: &str = "stable";
// Network requests run outside this lock. An update rechecks the selection before writing files.
static STATE_LOCK: Mutex<()> = Mutex::new(());
type Fields = HashMap<String, String>;

#[derive(Debug, PartialEq, Eq)]
pub(super) struct LocalConfig {
    pub(super) name: Option<String>,
    pub(super) cfg_path: PathBuf,
    pub(super) version: Option<String>,
    pub(super) liveries: Option<bool>,
    pub(super) disabled: bool,
    pub(super) main_url: String,
    pub(super) main_zone: Option<String>,
    pub(super) main_name: Option<String>,
    pub(super) channels: BTreeMap<String, Channel>,
    pub(super) selected: Option<Channel>,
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
    pub(super) fn choices(&self) -> Option<SkunkChannelChoices> {
        if self.main_name.is_none() && self.channels.is_empty() {
            return None;
        }
        let label = self
            .main_name
            .as_deref()
            .filter(|name| !is_main(name) && !self.channels.contains_key(*name))
            .unwrap_or("Main");
        Some(SkunkChannelChoices {
            selected: Some(
                self.selected
                    .as_ref()
                    .map_or(MAIN, |channel| &channel.name)
                    .to_owned(),
            ),
            main_label: label.to_string(),
            channels: self.channels.keys().cloned().collect(),
        })
    }
}

pub(crate) fn local_config_path(target: &Path) -> Option<PathBuf> {
    let root = target.join(LOCAL_CFG_FILE);
    if root.is_file() {
        return Some(root);
    }
    if let Some(path) = fs::read_dir(target).ok()?.flatten().find_map(|entry| {
        (entry.file_name().eq_ignore_ascii_case(LOCAL_CFG_FILE) && entry.path().is_file())
            .then(|| entry.path())
    }) {
        return Some(path);
    }
    let early = target.join(STATE_DIR).join("updater.cfg");
    early.is_file().then_some(early)
}

fn fields_at(path: &Path) -> Result<Fields> {
    Ok(parse_cfg_lines(&fs::read_to_string(path).with_context(
        || format!("Cannot read '{}'", path.display()),
    )?))
}

fn field<'a>(fields: &'a Fields, key: &str) -> Option<&'a str> {
    fields
        .get(key)
        .map(String::as_str)
        .filter(|value| !value.is_empty())
}

fn is_main(name: &str) -> bool {
    name.eq_ignore_ascii_case(MAIN) || name.eq_ignore_ascii_case("Main")
}

fn channel_name(name: &str) -> bool {
    !name.is_empty() && !is_main(name) && name == name.trim() && !name.contains(['|', '\r', '\n'])
}

pub(super) fn tester_filename(name: &str) -> Option<&str> {
    if name.contains(['/', '\\']) {
        return None;
    }
    if name.eq_ignore_ascii_case(BETA_CFG) || name.eq_ignore_ascii_case(LEGACY_BETA_CFG) {
        return Some("beta");
    }
    name.strip_prefix("skunkcrafts_updater_beta_")?
        .strip_suffix(".cfg")
        .filter(|v| !v.is_empty())
}

pub(super) fn public_channels(fields: &Fields) -> BTreeMap<String, String> {
    fields
        .iter()
        .filter_map(|(key, value)| {
            let name = key.strip_prefix("channel.")?.trim();
            let lower = name.to_ascii_lowercase();
            (channel_name(name)
                && !lower.ends_with(".module")
                && !lower.ends_with(".zone")
                && super::ensure_http_or_https(value).is_ok())
            .then(|| (name.to_owned(), value.clone()))
        })
        .collect()
}

pub(super) fn same_depot(first: &str, second: &str) -> bool {
    let (Ok(mut first), Ok(mut second)) = (reqwest::Url::parse(first), reqwest::Url::parse(second))
    else {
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

// Rewrite only the owned keys, including in files created by newer clients.
pub(super) fn edit_fields(path: &Path, updates: &[(&str, Option<&str>)]) -> Result<()> {
    let old = match fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) if error.kind() == ErrorKind::NotFound => String::new(),
        Err(error) => return Err(error.into()),
    };
    let current = parse_cfg_lines(&old);
    if updates
        .iter()
        .all(|(k, v)| current.get(*k).map(String::as_str) == *v)
    {
        return Ok(());
    }
    let primary = path
        .file_name()
        .is_some_and(|name| name.eq_ignore_ascii_case(LOCAL_CFG_FILE));
    let mut lines: Vec<_> = old
        .lines()
        .filter(|line| {
            !(primary && line.trim_start().starts_with('#'))
                && !line.split_once('|').is_some_and(|(key, _)| {
                    updates
                        .iter()
                        .any(|(k, _)| key.trim().eq_ignore_ascii_case(k))
                })
        })
        .map(str::to_owned)
        .collect();
    lines.extend(
        updates
            .iter()
            .filter_map(|(key, v)| v.map(|value| format!("{key}|{value}"))),
    );
    let mut tmp = tempfile::NamedTempFile::new_in(path.parent().context("Missing cfg parent")?)?;
    writeln!(tmp, "{}", lines.join("\n"))?;
    tmp.persist(path)
        .with_context(|| format!("Cannot save '{}'", path.display()))?;
    Ok(())
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Status {
    Active,
    Removed,
    Withdrawn,
}

impl Status {
    fn suffix(self) -> &'static str {
        match self {
            Self::Active => "",
            Self::Removed => ".removed",
            Self::Withdrawn => ".withdrawn",
        }
    }
}

struct Record {
    path: PathBuf,
    name: String,
    url: Option<String>,
    public: bool,
    status: Status,
}

struct ChannelFiles {
    dir: PathBuf,
    records: Vec<Record>,
    selected: String,
}

impl ChannelFiles {
    fn open(target: &Path, inline: Option<&str>) -> Result<Self> {
        let dir = target.join(STATE_DIR);
        if dir.exists() {
            crate::path_utils::validate_child_path(target, &dir)?;
        }
        let selection = dir.join("channel.cfg");
        let selected = if selection.is_file() {
            field(&fields_at(&selection)?, "channel")
                .context("Invalid SkunkCrafts channel selection")?
                .to_owned()
        } else {
            inline.unwrap_or(MAIN).to_owned()
        };
        let mut records = Vec::new();
        let channels = dir.join("channels");
        if channels.is_dir() {
            crate::path_utils::validate_child_path(target, &channels)?;
            for entry in fs::read_dir(&channels)? {
                let path = entry?.path();
                let status = match path.file_name().and_then(|v| v.to_str()) {
                    Some(file) if file.ends_with(".cfg") => Status::Active,
                    Some(file) if file.ends_with(".cfg.removed") => Status::Removed,
                    Some(file) if file.ends_with(".cfg.withdrawn") => Status::Withdrawn,
                    _ => continue,
                };
                crate::path_utils::validate_child_path(&channels, &path)?;
                let data = fields_at(&path)?;
                let Some(name) = field(&data, "channel").filter(|v| channel_name(v)) else {
                    continue;
                };
                let url = field(&data, "module")
                    .map(|v| resolve_module_url(field(&data, "zone"), v))
                    .transpose()?;
                records.push(Record {
                    path,
                    name: name.into(),
                    url,
                    public: field(&data, "public").and_then(parse_bool) == Some(true),
                    status,
                });
            }
        }
        Ok(Self {
            dir,
            records,
            selected,
        })
    }

    fn save_selection(&mut self, name: &str) -> Result<()> {
        fs::create_dir_all(&self.dir)?;
        edit_fields(&self.dir.join("channel.cfg"), &[("channel", Some(name))])?;
        self.selected = name.to_owned();
        Ok(())
    }

    fn find(&self, name: &str, url: &str) -> Option<usize> {
        self.records
            .iter()
            .position(|r| r.url.as_deref().is_some_and(|v| same_depot(v, url)))
            .or_else(|| self.records.iter().position(|r| r.name == name))
    }

    fn set_status(&mut self, index: usize, status: Status) -> Result<()> {
        let r = &mut self.records[index];
        if r.status == status {
            return Ok(());
        }
        let base = r
            .path
            .file_name()
            .and_then(|n| n.to_str())
            .context("Invalid channel file")?
            .strip_suffix(r.status.suffix())
            .context("Invalid channel suffix")?;
        let new_path = r.path.with_file_name(format!("{base}{}", status.suffix()));
        if new_path.exists() {
            bail!("Conflicting SkunkCrafts channel files for '{}'", r.name);
        }
        fs::rename(&r.path, &new_path)?;
        r.path = new_path;
        r.status = status;
        Ok(())
    }

    fn put(&mut self, index: Option<usize>, name: &str, url: &str, public: bool) -> Result<()> {
        let channels = self.dir.join("channels");
        fs::create_dir_all(&channels)?;
        let path = if let Some(i) = index {
            self.set_status(i, Status::Active)?;
            self.records[i].path.clone()
        } else {
            let stem = format!("xfm-{:x}", Sha256::digest(name.as_bytes()));
            let mut path = channels.join(format!("{stem}.cfg"));
            // A previously renamed channel can still own its original filename.
            let mut n = 0;
            while self.records.iter().any(|r| {
                r.path
                    .file_name()
                    .and_then(|v| v.to_str())
                    .and_then(|v| v.strip_suffix(r.status.suffix()))
                    == path.file_name().and_then(|v| v.to_str())
            }) {
                n += 1;
                path = channels.join(format!("{stem}-{n}.cfg"));
            }
            path
        };
        edit_fields(
            &path,
            &[
                ("channel", Some(name)),
                ("zone", Some("custom")),
                ("module", Some(url)),
                ("public", public.then_some("true")),
            ],
        )?;
        let record = Record {
            path,
            name: name.into(),
            url: Some(url.into()),
            public,
            status: Status::Active,
        };
        if let Some(i) = index {
            let following = self.selected == self.records[i].name;
            self.records[i] = record;
            if following && self.selected != name {
                self.save_selection(name)?;
            }
        } else {
            self.records.push(record);
        }
        Ok(())
    }

    fn tester(
        &mut self,
        data: &Fields,
        alias: &str,
        main: &str,
        zone: Option<&str>,
        local: bool,
        preference: Option<bool>,
    ) -> Result<()> {
        let module =
            field(data, "module").context("SkunkCrafts beta config is missing 'module|'")?;
        let url = resolve_module_url(field(data, "zone").or(zone), module)?;
        let supplied = field(data, "channel");
        let name = supplied.unwrap_or(alias);
        if !channel_name(name) || same_depot(main, &url) {
            return Ok(());
        }
        let index = self
            .find(name, &url)
            .or_else(|| self.records.iter().position(|r| r.name == alias));
        let mut active = false;
        let mut label = name.to_owned();
        if let Some(i) = index {
            let known = &self.records[i];
            if !local && known.status == Status::Removed {
                return Ok(());
            }
            active = known.status == Status::Active;
            if supplied.is_none() && known.url.as_deref().is_some_and(|u| same_depot(u, &url)) {
                label = known.name.clone();
            }
        }
        self.put(index, &label, &url, false)?;
        if local
            && !active
            && preference
                .unwrap_or_else(|| field(data, "enabled").and_then(parse_bool).unwrap_or(true))
        {
            self.save_selection(&label)?;
        } else if !self.dir.join("channel.cfg").exists() {
            self.save_selection(MAIN)?;
        }
        Ok(())
    }
}

fn import_local(target: &Path, use_beta: Option<bool>) -> Result<(PathBuf, Fields, ChannelFiles)> {
    let mut cfg = local_config_path(target).context("Missing skunkcrafts_updater.cfg")?;
    if cfg.parent() != Some(target) {
        let root = target.join(LOCAL_CFG_FILE);
        fs::rename(&cfg, &root)?;
        cfg = root;
    }
    let fields = fields_at(&cfg)?;
    super::validate_config_fields(&fields, "Local")?;
    let main_zone = field(&fields, "zone");
    let main = resolve_module_url(
        main_zone,
        field(&fields, "module").context("SkunkCrafts config is missing 'module|'")?,
    )?;
    let mut files = ChannelFiles::open(target, field(&fields, "channel"))?;
    let mut migrated = Vec::new();
    for (key, module) in &fields {
        let Some(name) = key
            .strip_prefix("channel.")
            .and_then(|k| k.strip_suffix(".module"))
        else {
            continue;
        };
        let zone = format!("channel.{name}.zone");
        let url = resolve_module_url(field(&fields, &zone).or(main_zone), module)?;
        if channel_name(name) && !same_depot(&main, &url) && files.find(name, &url).is_none() {
            files.put(None, name, &url, false)?;
        }
        migrated.extend([key.clone(), zone]);
    }
    for (name, url) in public_channels(&fields) {
        if !same_depot(&main, &url) && files.find(&name, &url).is_none() {
            files.put(None, &name, &url, true)?;
        }
    }
    if field(&fields, "channel").is_some() {
        migrated.push("channel".into());
    }
    if !migrated.is_empty()
        || (!files.records.is_empty() && !files.dir.join("channel.cfg").exists())
    {
        files.save_selection(&files.selected.clone())?;
        edit_fields(
            &cfg,
            &migrated
                .iter()
                .map(|key| (key.as_str(), None))
                .collect::<Vec<_>>(),
        )?;
    }
    let mut testers = Vec::new();
    for entry in fs::read_dir(target)? {
        let entry = entry?;
        let name = entry.file_name();
        if let Some(alias) = name.to_str().and_then(tester_filename) {
            testers.push((entry.path(), alias.to_owned()));
        }
    }
    testers.sort();
    for (path, alias) in testers {
        let data = fields_at(&path)?;
        files.tester(&data, &alias, &main, main_zone, true, use_beta)?;
        fs::remove_file(&path)?;
    }
    Ok((cfg, fields, files))
}

fn snapshot(
    cfg_path: PathBuf,
    fields: &Fields,
    files: &ChannelFiles,
    selection: Option<&str>,
) -> Result<LocalConfig> {
    let main_url = resolve_module_url(
        field(fields, "zone"),
        field(fields, "module").context("Missing SkunkCrafts module")?,
    )?;
    let mut channels = BTreeMap::new();
    for r in files.records.iter().filter(|r| r.status == Status::Active) {
        if let Some(url) = &r.url {
            if same_depot(url, &main_url) && r.name != files.selected {
                continue;
            }
            if channels
                .insert(
                    r.name.clone(),
                    Channel {
                        name: r.name.clone(),
                        url: url.clone(),
                        public: r.public,
                    },
                )
                .is_some()
            {
                bail!("SkunkCrafts channel '{}' has multiple definitions", r.name);
            }
        }
    }
    let name = selection.unwrap_or(&files.selected);
    let selected = if is_main(name) {
        None
    } else {
        Some(channels.get(name).cloned().with_context(|| {
            format!("Selected SkunkCrafts channel '{name}' is no longer available")
        })?)
    };
    Ok(LocalConfig {
        name: field(fields, "name").map(str::to_owned),
        cfg_path,
        version: fields.get("version").cloned(),
        liveries: field(fields, "liveries").and_then(parse_bool),
        disabled: field(fields, "disabled")
            .and_then(parse_bool)
            .unwrap_or(false),
        main_name: field(fields, "main_name").map(str::to_owned),
        main_url,
        main_zone: field(fields, "zone").map(str::to_owned),
        channels,
        selected,
    })
}

pub(super) fn read_local_config(target: &Path, use_beta: Option<bool>) -> Result<LocalConfig> {
    // The inventory can be opened before any update options have loaded. Do
    // not migrate or rewrite patch-owned channel files while just listing it.
    read_config(target, use_beta, preserve_local_channels(target))
}

fn preserve_local_channels(target: &Path) -> bool {
    super::patches::Protection::at_target(target, true)
        .map_or(true, |protection| protection.protects_channel_state())
}

fn load_channel_files(
    target: &Path,
    use_beta: Option<bool>,
    read_only: bool,
) -> Result<(PathBuf, Fields, ChannelFiles)> {
    if !read_only {
        return import_local(target, use_beta);
    }
    let cfg = local_config_path(target).context("Missing skunkcrafts_updater.cfg")?;
    let fields = fields_at(&cfg)?;
    super::validate_config_fields(&fields, "Local")?;
    let files = ChannelFiles::open(target, field(&fields, "channel"))?;
    Ok((cfg, fields, files))
}

pub(super) fn read_config(
    target: &Path,
    use_beta: Option<bool>,
    read_only: bool,
) -> Result<LocalConfig> {
    let _guard = STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let (cfg, fields, files) = load_channel_files(target, use_beta, read_only)?;
    snapshot(cfg, &fields, &files, None)
}

pub(super) fn with_current<T>(
    target: &Path,
    expected: &LocalConfig,
    read_only: bool,
    action: impl FnOnce() -> Result<T>,
) -> Result<T> {
    let _guard = STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let (cfg, fields, files) = load_channel_files(target, None, read_only)?;
    if snapshot(cfg, &fields, &files, None)? != *expected {
        anyhow::bail!(CHANNEL_CHANGED);
    }
    action()
}

pub(crate) fn local_channel_choices(
    root: &Path,
    item_type: &str,
    folder: &str,
) -> Result<Option<SkunkChannelChoices>> {
    let target = super::resolve_target_path(root, item_type, folder)?;
    if local_config_path(&target).is_none() {
        return Ok(None);
    }
    let read_only = preserve_local_channels(&target);
    let _guard = STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let (cfg, fields, files) = load_channel_files(&target, None, read_only)?;
    match snapshot(cfg.clone(), &fields, &files, None) {
        Ok(local) => Ok(local.choices()),
        Err(_) => {
            let mut choices = snapshot(cfg, &fields, &files, Some(MAIN))?
                .choices()
                .unwrap_or(SkunkChannelChoices {
                    selected: None,
                    main_label: "Main".into(),
                    channels: vec![],
                });
            choices.selected = None;
            Ok(Some(choices))
        }
    }
}

pub(crate) async fn select_channel(
    root: &Path,
    item_type: &str,
    folder: &str,
    name: &str,
) -> Result<()> {
    let target = super::resolve_target_path(root, item_type, folder)?;
    let _guard = STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let (cfg, fields, mut files) = import_local(&target, None)?;
    snapshot(cfg, &fields, &files, Some(name))?;
    files.save_selection(if is_main(name) { MAIN } else { name })
}

pub(crate) fn set_liveries(root: &Path, folder: &str, enabled: bool) -> Result<()> {
    let target = super::resolve_target_path(root, "aircraft", folder)?;
    set_local_flag(&target, "liveries", enabled)
}

pub(super) fn set_local_flag(target: &Path, key: &str, enabled: bool) -> Result<()> {
    let _guard = STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let (cfg, _, _) = import_local(target, None)?;
    edit_fields(&cfg, &[(key, Some(if enabled { "true" } else { "false" }))])
}

pub(crate) fn remove_channel(root: &Path, item_type: &str, folder: &str, name: &str) -> Result<()> {
    let target = super::resolve_target_path(root, item_type, folder)?;
    let _guard = STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let (_, _, mut files) = import_local(&target, None)?;
    let index = files
        .records
        .iter()
        .position(|r| r.name == name && r.status == Status::Active)
        .context("Channel no longer available")?;
    if files.selected == name {
        files.save_selection(MAIN)?;
    }
    files.set_status(index, Status::Removed)
}

pub(super) fn reconcile(
    target: &Path,
    before: &LocalConfig,
    depot: &str,
    remote: &RemoteConfig,
) -> Result<LocalConfig> {
    let _guard = STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let (cfg, fields, mut files) = import_local(target, None)?;
    if snapshot(cfg.clone(), &fields, &files, None)? != *before {
        return Err(anyhow!(CHANNEL_CHANGED));
    }
    if remote.locked {
        return snapshot(cfg, &fields, &files, None);
    }
    let production = before.selected.is_none() && same_depot(&before.main_url, depot);
    if let Some(selected) = &before.selected {
        if let Some(i) = files.find(&selected.name, &selected.url) {
            let name = remote
                .channel_name
                .as_deref()
                .filter(|n| channel_name(n))
                .unwrap_or(&selected.name);
            if name != selected.name || (selected.public && !same_depot(&selected.url, depot)) {
                files.put(Some(i), name, depot, selected.public)?;
            }
        }
    }
    let valid_offers: Vec<_> = remote
        .public_channels
        .iter()
        .filter(|(_, url)| !same_depot(&before.main_url, url))
        .collect();
    if production {
        for i in 0..files.records.len() {
            let r = &files.records[i];
            if r.public
                && r.status == Status::Active
                && files.selected != r.name
                && !valid_offers.iter().any(|(name, url)| {
                    **name == r.name || r.url.as_deref().is_some_and(|u| same_depot(u, url))
                })
            {
                files.set_status(i, Status::Withdrawn)?;
            }
        }
    }
    for (name, url) in valid_offers {
        let index = files.find(name, url);
        if let Some(i) = index {
            let r = &files.records[i];
            if r.status == Status::Removed || (!r.public && r.status == Status::Active) {
                continue;
            }
        }
        files.put(index, name, url, true)?;
    }
    if !files.records.is_empty() && !files.dir.join("channel.cfg").exists() {
        files.save_selection(MAIN)?;
    }
    let mut updates = Vec::new();
    for (key, value) in [
        ("name", &remote.name),
        ("module", &remote.module),
        ("zone", &remote.zone),
    ] {
        if let Some(v) = value {
            updates.push((key, Some(v.as_str())));
        }
    }
    if production || remote.main_name.is_some() {
        updates.push(("main_name", remote.main_name.as_deref()));
    }
    updates.extend(
        remote
            .member_fields
            .iter()
            .map(|(k, v)| (k.as_str(), Some(v.as_str()))),
    );
    edit_fields(&cfg, &updates)?;
    snapshot(cfg.clone(), &fields_at(&cfg)?, &files, None)
}

pub(super) fn accept_offers(
    target: &Path,
    before: &LocalConfig,
    offers: &[(String, Fields)],
) -> Result<LocalConfig> {
    let _guard = STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let (cfg, fields, mut files) = import_local(target, None)?;
    if snapshot(cfg.clone(), &fields, &files, None)? != *before {
        return Err(anyhow!(CHANNEL_CHANGED));
    }
    for (alias, data) in offers {
        files.tester(
            data,
            alias,
            &before.main_url,
            field(&fields, "zone"),
            false,
            None,
        )?;
    }
    snapshot(cfg, &fields, &files, None)
}

pub(super) fn is_protected_path(path: &str) -> bool {
    if path
        .split('/')
        .any(crate::patch_activity::is_internal_component)
    {
        return true;
    }
    let mut parts = path.split('/');
    let root = parts.next().unwrap_or_default().to_ascii_lowercase();
    root == STATE_DIR
        || (parts.next().is_none()
            && (root == LOCAL_CFG_FILE
                || root == "skunkcrafts_updater_ignore.txt"
                || tester_filename(&root).is_some()))
}
