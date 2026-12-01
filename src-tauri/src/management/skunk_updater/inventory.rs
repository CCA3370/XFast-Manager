use super::{channels, local_config_path, packs, parse_cfg_lines, read_local_config};
use anyhow::{bail, Context, Result};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Product {
    pub item_type: &'static str,
    pub folder_name: String,
    pub display_name: String,
    pub version: Option<String>,
    pub disabled: bool,
    pub channel: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub selected_channel: Option<String>,
    pub pack: Option<String>,
    pub member: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub config_error: Option<String>,
}

#[derive(Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Inventory {
    pub addons: Vec<Product>,
    pub packs: Vec<packs::Pack>,
    pub custom_folders: BTreeSet<PathBuf>,
    pub warnings: Vec<String>,
}

fn user_root_folder(name: &str) -> bool {
    !name.starts_with('.')
        && !name.to_ascii_lowercase().ends_with(".app")
        && ![
            "Aircraft",
            "Airfoils",
            "Custom Data",
            "Custom Scenery",
            "Extra Aircraft",
            "Global Scenery",
            "Instructions",
            "Output",
            "Resources",
            "Weapons",
        ]
        .iter()
        .any(|reserved| name.eq_ignore_ascii_case(reserved))
}

fn shared_plugin(folder: &str) -> bool {
    ["PythonPlugins", "FlyWithLua/Scripts", "(disabled)"]
        .iter()
        .any(|shared| folder.eq_ignore_ascii_case(shared))
}

fn valid_component(name: &str) -> bool {
    !name.is_empty()
        && name != "."
        && name != ".."
        && !name.contains([':', '\0', '\r', '\n'])
        && !crate::patch_activity::is_internal_component(name)
}

/// Classify only destinations that the automatic scanner can rediscover.
pub(super) fn product_location(relative: &str) -> Option<(&'static str, &str)> {
    if relative.contains('\\') || !relative.split('/').all(valid_component) {
        return None;
    }
    let parts: Vec<_> = relative.split('/').collect();
    match parts.as_slice() {
        ["Aircraft", _, ..] if parts.len() <= 11 => {
            Some(("aircraft", relative.strip_prefix("Aircraft/")?))
        }
        ["Custom Scenery", _] => Some(("scenery", relative.strip_prefix("Custom Scenery/")?)),
        ["Resources", "plugins", name] if !shared_plugin(name) => {
            Some(("plugin", relative.strip_prefix("Resources/plugins/")?))
        }
        ["Resources", "plugins", "PythonPlugins", _]
        | ["Resources", "plugins", "FlyWithLua", "Scripts", _] => {
            Some(("plugin", relative.strip_prefix("Resources/plugins/")?))
        }
        [name] if user_root_folder(name) => Some(("other", relative)),
        _ => None,
    }
}

// Manual registrations belong to the user profile and the selected installation.
// An external path supplied to the update commands must match that registration.
static CUSTOM_WRITE: Mutex<()> = Mutex::new(());

fn registry_path(root: &Path) -> Result<PathBuf> {
    let key = root.canonicalize()?;
    let digest = Sha256::digest(key.as_os_str().as_encoded_bytes());
    Ok(crate::app_dirs::get_app_data_dir()
        .join("skunkcrafts")
        .join(format!("folders-{digest:x}.json")))
}

fn read_folders(registry: &Path) -> Result<BTreeSet<PathBuf>> {
    match fs::read(registry) {
        Ok(data) => Ok(serde_json::from_slice(&data)?),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(BTreeSet::new()),
        Err(e) => Err(e.into()),
    }
}

fn validate_custom(root: &Path, folder: &Path) -> Result<()> {
    if folder
        .iter()
        .any(|part| crate::patch_activity::is_internal_component(&part.to_string_lossy()))
    {
        bail!("Patch backups cannot be registered as update targets");
    }
    if folder.canonicalize()? != folder {
        bail!("Custom add-on folder has moved");
    }
    if folder.parent().is_none() || !folder.is_dir() || local_config_path(folder).is_none() {
        bail!("Select an add-on folder containing skunkcrafts_updater.cfg");
    }
    if [
        "Resources/plugins/PythonPlugins",
        "Resources/plugins/FlyWithLua/Scripts",
    ]
    .iter()
    .any(|shared| folder.ends_with(shared))
    {
        bail!("A shared script folder cannot be an update target");
    }
    if let Ok(rel) = folder.strip_prefix(root.canonicalize()?) {
        let normalized = rel.to_string_lossy().replace('\\', "/");
        let lower = normalized.to_ascii_lowercase();
        let first = normalized.split('/').next().unwrap_or_default();
        let in_product_tree = lower.starts_with("aircraft/")
            || lower.starts_with("custom scenery/")
            || lower
                .strip_prefix("resources/plugins/")
                .is_some_and(|p| !shared_plugin(p) && !p.starts_with("(disabled)/"));
        if normalized.is_empty() || (!in_product_tree && !user_root_folder(first)) {
            bail!("A simulator or shared folder cannot be an update target");
        }
    }
    Ok(())
}

pub(crate) fn set_custom_folder(root: &Path, folder: &Path, add: bool) -> Result<()> {
    let registry = registry_path(root)?;
    let _guard = CUSTOM_WRITE.lock().unwrap_or_else(|e| e.into_inner());
    let mut folders = read_folders(&registry)?;
    if add {
        let folder = folder.canonicalize()?;
        validate_custom(root, &folder)?;
        folders.insert(folder);
    } else {
        folders.remove(folder);
    }
    let parent = registry.parent().context("Missing settings folder")?;
    fs::create_dir_all(parent)?;
    let mut temp = tempfile::NamedTempFile::new_in(parent)?;
    serde_json::to_writer(&mut temp, &folders)?;
    temp.persist(registry)?;
    Ok(())
}

pub(crate) fn resolve_target_path(root: &Path, kind: &str, folder: &str) -> Result<PathBuf> {
    if kind == "custom" {
        let registered = Path::new(folder);
        if !read_folders(&registry_path(root)?)?.contains(registered) {
            bail!("Custom add-on folder is not registered for this installation");
        }
        validate_custom(root, registered)?;
        return Ok(registered.into());
    }
    let folder = folder.replace('\\', "/");
    if !folder.split('/').all(valid_component) {
        bail!("Invalid add-on folder name");
    }
    let base = match kind {
        "aircraft" | "livery" => root.join("Aircraft"),
        "scenery" => root.join("Custom Scenery"),
        "plugin" if !shared_plugin(&folder) => root.join("Resources/plugins"),
        "other" if product_location(&folder) == Some(("other", folder.as_str())) => root.into(),
        _ => bail!("Unsupported or shared add-on target: {kind}/{folder}"),
    };
    let target = crate::path_utils::validate_child_path(&base, &base.join(&folder))
        .with_context(|| format!("Invalid add-on folder: {folder}"))?;
    if !target.is_dir() {
        bail!("Add-on target is not a folder: {folder}");
    }
    Ok(target)
}

fn directories(folder: &Path) -> Vec<PathBuf> {
    fs::read_dir(folder)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|entry| {
            let name = entry.file_name();
            let name = name.to_string_lossy();
            entry.file_type().is_ok_and(|t| t.is_dir())
                && !name.starts_with('.')
                && !crate::patch_activity::is_internal_component(&name)
        })
        .map(|entry| entry.path())
        .collect()
}

pub(super) fn has_aircraft(folder: &Path) -> bool {
    fs::read_dir(folder)
        .into_iter()
        .flatten()
        .flatten()
        .any(|entry| {
            entry.path().extension().is_some_and(|ext| {
                ext.eq_ignore_ascii_case("acf") || ext.eq_ignore_ascii_case("xfma")
            })
        })
}

fn aircraft_folders(parent: &Path, depth: usize, found: &mut Vec<PathBuf>) {
    for folder in directories(parent) {
        if local_config_path(&folder).is_some() {
            found.push(folder);
        } else if depth < 10 && !has_aircraft(&folder) {
            aircraft_folders(&folder, depth + 1, found);
        }
    }
}

pub(crate) fn scan(root: &Path) -> Result<Inventory> {
    scan_with_folders(root, read_folders(&registry_path(root)?)?)
}

pub(super) fn scan_with_folders(
    root: &Path,
    custom_folders: BTreeSet<PathBuf>,
) -> Result<Inventory> {
    let mut result = Inventory {
        custom_folders,
        ..Default::default()
    };
    let mut found = Vec::new();
    aircraft_folders(&root.join("Aircraft"), 1, &mut found);
    for parent in [
        "Custom Scenery",
        "Resources/plugins",
        "Resources/plugins/PythonPlugins",
        "Resources/plugins/FlyWithLua/Scripts",
        "",
    ] {
        found.extend(directories(&root.join(parent)));
    }
    let mut candidates = Vec::new();
    let mut seen = BTreeSet::new();
    found.sort();
    for folder in found {
        let relative = folder
            .strip_prefix(root)?
            .to_string_lossy()
            .replace('\\', "/");
        if let Some((kind, name)) = product_location(&relative) {
            if local_config_path(&folder).is_some() {
                match resolve_target_path(root, kind, name) {
                    Ok(path) if seen.insert(path.clone()) => {
                        candidates.push((kind, name.to_owned(), path))
                    }
                    Ok(_) => {}
                    Err(e) => result.warnings.push(format!("{relative}: {e}")),
                }
            }
        } else if relative == "Resources/plugins/PythonPlugins"
            && local_config_path(&folder).is_some()
        {
            result.warnings.push(format!(
                "Ignoring the updater configuration in shared folder {relative}"
            ));
        }
    }
    let shared_scripts = root.join("Resources/plugins/FlyWithLua/Scripts");
    if local_config_path(&shared_scripts).is_some() {
        result.warnings.push("Ignoring the updater configuration in shared folder Resources/plugins/FlyWithLua/Scripts".into());
    }
    for folder in &result.custom_folders {
        if let Err(e) = validate_custom(root, folder) {
            result.warnings.push(format!("{}: {e}", folder.display()));
        } else if seen.insert(folder.clone()) {
            candidates.push((
                "custom",
                folder.to_string_lossy().into_owned(),
                folder.clone(),
            ));
        }
    }
    let mut groups = packs::Groups::default();
    for (item_type, folder_name, path) in candidates {
        let item = (|| -> Result<Product> {
            let local = read_local_config(&path, None)?;
            let fields = parse_cfg_lines(&fs::read_to_string(&local.cfg_path)?);
            let (pack, member) = groups.register(&fields, &mut result.warnings);
            Ok(Product {
                item_type,
                folder_name: folder_name.clone(),
                display_name: local.name.unwrap_or_else(|| {
                    path.file_name()
                        .unwrap_or_default()
                        .to_string_lossy()
                        .into()
                }),
                version: local.version,
                disabled: local.disabled,
                selected_channel: local.selected.as_ref().map(|c| c.name.clone()),
                channel: local
                    .selected
                    .map(|c| c.name)
                    .or(local.main_name)
                    .unwrap_or_else(|| "Main".into()),
                pack,
                member,
                config_error: None,
            })
        })();
        match item {
            Ok(addon) => result.addons.push(addon),
            Err(e) => {
                let fields = local_config_path(&path)
                    .and_then(|cfg| fs::read_to_string(cfg).ok())
                    .map(|text| parse_cfg_lines(&text))
                    .unwrap_or_default();
                result.addons.push(Product {
                    item_type,
                    display_name: fields
                        .get("name")
                        .filter(|s| !s.is_empty())
                        .cloned()
                        .unwrap_or_else(|| {
                            path.file_name()
                                .unwrap_or_default()
                                .to_string_lossy()
                                .into()
                        }),
                    folder_name,
                    version: fields.get("version").cloned(),
                    disabled: fields
                        .get("disabled")
                        .and_then(|v| super::parse_bool(v))
                        .unwrap_or(false),
                    channel: "Main".into(),
                    selected_channel: None,
                    pack: None,
                    member: None,
                    config_error: Some(format!("{e:#}")),
                });
            }
        }
    }
    result.packs = groups.finish();
    Ok(result)
}

pub(crate) fn set_online(root: &Path, kind: &str, folder: &str, enabled: bool) -> Result<()> {
    let target = resolve_target_path(root, kind, folder)?;
    channels::set_local_flag(&target, "disabled", !enabled)
}

#[cfg(test)]
mod tests {
    use super::super::LOCAL_CFG_FILE;
    use super::*;

    fn seed(root: &Path, folder: &str, fields: &str) {
        let path = root.join(folder);
        fs::create_dir_all(&path).unwrap();
        fs::write(
            path.join(LOCAL_CFG_FILE),
            format!("name|Demo\nversion|1\nmodule|https://example.test/depot\n{fields}"),
        )
        .unwrap();
    }

    #[test]
    fn finds_each_script_and_root_product_without_adopting_shared_or_parked_folders() {
        let xp = tempfile::tempdir().unwrap();
        for folder in [
            "Aircraft/Fleet/A",
            "Aircraft/Fleet/A/Liveries/Nested",
            "Aircraft/Unmanaged/Child",
            "Aircraft/NoModel/_xfast_patch_backups/old/files",
            "Custom Scenery/One",
            "Custom Scenery/Group/TooDeep",
            "Resources/plugins/PythonPlugins",
            "Resources/plugins/PythonPlugins/Book",
            "Resources/plugins/PythonPlugins/Book/Nested",
            "Resources/plugins/FlyWithLua",
            "Resources/plugins/FlyWithLua/Scripts",
            "Resources/plugins/FlyWithLua/Scripts/Set",
            "Resources/plugins/(disabled)/Parked",
            "Tool",
            "Output",
            "Global Scenery",
        ] {
            seed(xp.path(), folder, "version|001002");
        }
        fs::write(xp.path().join("Aircraft/Unmanaged/model.acf"), "").unwrap();
        let outside = tempfile::tempdir().unwrap();
        seed(outside.path(), "Vendor", "version|custom");
        let custom = outside.path().join("Vendor").canonicalize().unwrap();
        let duplicate = xp.path().join("Custom Scenery/One").canonicalize().unwrap();
        let items = scan_with_folders(xp.path(), [custom.clone(), duplicate].into()).unwrap();
        let automatic: BTreeSet<_> = items
            .addons
            .iter()
            .filter(|a| a.item_type != "custom")
            .map(|a| (a.item_type, a.folder_name.as_str()))
            .collect();
        assert_eq!(
            automatic,
            [
                ("aircraft", "Fleet/A"),
                ("scenery", "One"),
                ("plugin", "PythonPlugins/Book"),
                ("plugin", "FlyWithLua"),
                ("plugin", "FlyWithLua/Scripts/Set"),
                ("other", "Tool")
            ]
            .into()
        );
        assert_eq!(items.addons.len(), 7);
        assert_eq!(items.warnings.len(), 2);
        assert!(resolve_target_path(xp.path(), "custom", custom.to_str().unwrap()).is_err());
        assert!(resolve_target_path(xp.path(), "other", "Output").is_err());
        assert!(resolve_target_path(xp.path(), "plugin", "PythonPlugins").is_err());
        assert!(resolve_target_path(xp.path(), "plugin", "FlyWithLua/Scripts").is_err());
        set_online(xp.path(), "other", "Tool", false).unwrap();
        let disabled = read_local_config(&xp.path().join("Tool"), None).unwrap();
        assert!(disabled.disabled);
        assert_eq!(disabled.version.as_deref(), Some("001002"));
    }

    #[test]
    fn aircraft_at_depth_ten_is_visible_but_eleven_is_outside_the_scan() {
        let xp = tempfile::tempdir().unwrap();
        let deepest = format!("Aircraft/{}Tenth", "Group/".repeat(9));
        let too_deep = format!("Aircraft/{}Eleventh", "Other/".repeat(10));
        seed(xp.path(), &deepest, "");
        seed(xp.path(), &too_deep, "");
        let data = scan(xp.path()).unwrap();
        assert_eq!(data.addons.len(), 1);
        assert_eq!(
            data.addons[0].folder_name,
            deepest.trim_start_matches("Aircraft/")
        );
    }

    #[test]
    fn invalid_config_stays_visible_without_registering_a_pack() {
        let xp = tempfile::tempdir().unwrap();
        let path = xp.path().join("Tool");
        fs::create_dir(&path).unwrap();
        fs::write(
            path.join(LOCAL_CFG_FILE),
            "name|Tool\nmodule|https://example.test/tool\npack|demo\nmember|one\n",
        )
        .unwrap();
        let data = scan(xp.path()).unwrap();
        assert!(data.packs.is_empty());
        assert_eq!(data.addons.len(), 1);
        assert_eq!(data.addons[0].display_name, "Tool");
        assert!(data.addons[0]
            .config_error
            .as_deref()
            .unwrap()
            .contains("version|"));
        seed(xp.path(), "Tool", "version|\n");
        let data = scan(xp.path()).unwrap();
        assert!(data.addons[0].config_error.is_none());
        assert_eq!(data.addons[0].version.as_deref(), Some(""));
    }

    #[test]
    fn pack_creation_uses_member_identity_confirmation_and_current_declarations() {
        let xp = tempfile::tempdir().unwrap();
        let root = xp.path();
        let cfg = "pack|world\nmember|lib\npack_name|World Pack\npack_members|lib=Custom Scenery/DefaultLib=https://example.test/lib;region=Custom Scenery/New Region=https://example.test/region;old=Output/logs=https://example.test/no;bad=../bad=https://example.test/no";
        seed(root, "Custom Scenery/00 Renamed", cfg);
        seed(
            root,
            "Resources/plugins/Sidecar",
            "pack|world\nmember|extra\npack_members|extra=Sidecar=https://example.test/ext",
        );
        let mut groups = scan(root).unwrap().packs;
        assert_eq!(groups.len(), 1);
        let group = groups.pop().unwrap();
        assert_eq!(group.name, "World Pack");
        assert_eq!(group.missing.len(), 1);
        let member = &group.missing[0];
        assert_eq!(member.id, "region");
        let dest = root.join(&member.folder);
        assert!(!dest.exists());
        let mut stale = member.clone();
        stale.depot = "https://example.test/different".into();
        assert!(packs::create_member(root, "world", &stale).is_err());
        assert!(!dest.exists());
        fs::create_dir(&dest).unwrap();
        fs::write(dest.join("personal"), "keep").unwrap();
        assert!(packs::create_member(root, "world", member).is_err());
        assert!(!dest.join(LOCAL_CFG_FILE).exists());
        fs::remove_file(dest.join("personal")).unwrap();
        packs::create_member(root, "world", member).unwrap();
        let seeded = read_local_config(&dest, None).unwrap();
        assert_eq!(seeded.main_url, member.depot);
        assert_eq!(seeded.version.as_deref(), Some("none"));
        assert!(scan(root).unwrap().packs[0].missing.is_empty());
        assert!(packs::create_member(root, "world", member).is_err());
        assert!(!root.join("Custom Scenery/DefaultLib").exists());
        assert!(!root.join("Output").exists());
    }
}
