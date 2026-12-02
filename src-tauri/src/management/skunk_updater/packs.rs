use super::{inventory, LOCAL_CFG_FILE};
use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs;
use std::io::Write;
use std::path::Path;
use std::sync::Mutex;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct MissingMember {
    pub id: String,
    pub folder: String,
    pub depot: String,
}

#[derive(Debug, Serialize)]
pub(crate) struct Pack {
    pub id: String,
    pub name: String,
    pub missing: Vec<MissingMember>,
}

#[derive(Default)]
struct Members {
    name: Option<String>,
    installed: BTreeSet<String>,
    declared: BTreeMap<String, MissingMember>,
    conflicts: BTreeSet<String>,
}

#[derive(Default)]
pub(super) struct Groups(BTreeMap<String, Members>);

fn identifier(value: &str) -> bool {
    !value.is_empty()
        && value
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'_' | b'-'))
}

fn parse_member(text: &str) -> Option<MissingMember> {
    let mut parts = text.splitn(3, '=').map(str::trim);
    let (id, folder, depot) = (parts.next()?, parts.next()?, parts.next()?);
    if !identifier(id)
        || inventory::product_location(folder).is_none()
        || folder.split('/').any(|v| {
            v.starts_with('.')
                || v.ends_with([' ', '.'])
                || v.contains(['<', '>', '"', '|', '?', '*'])
        })
        || depot.contains(['\r', '\n', '|'])
        || super::ensure_http_or_https(depot).is_err()
        || reqwest::Url::parse(depot).ok()?.host().is_none()
    {
        return None;
    }
    Some(MissingMember {
        id: id.into(),
        folder: folder.into(),
        depot: depot.into(),
    })
}

impl Groups {
    pub(super) fn register(
        &mut self,
        fields: &HashMap<String, String>,
        warnings: &mut Vec<String>,
    ) -> (Option<String>, Option<String>) {
        let (Some(pack), Some(member)) = (fields.get("pack"), fields.get("member")) else {
            return (None, None);
        };
        if !identifier(pack) || !identifier(member) {
            warnings.push(format!(
                "Invalid SkunkCrafts pack or member identifier: {pack}/{member}"
            ));
            return (None, None);
        }
        let group = self.0.entry(pack.clone()).or_default();
        if group.name.is_none() {
            group.name = fields
                .get("pack_name")
                .filter(|name| !name.is_empty())
                .cloned();
        }
        group.installed.insert(member.clone());
        if let Some(list) = fields.get("pack_members") {
            for entry in list.split(';').map(str::trim).filter(|s| !s.is_empty()) {
                let Some(declaration) = parse_member(entry) else {
                    warnings.push(format!("{pack}: invalid member declaration: {entry}"));
                    continue;
                };
                if let Some(previous) = group
                    .declared
                    .insert(declaration.id.clone(), declaration.clone())
                {
                    if previous != declaration && group.conflicts.insert(declaration.id.clone()) {
                        warnings.push(format!(
                            "{pack}: conflicting declarations for {}",
                            declaration.id
                        ));
                    }
                }
            }
        }
        (Some(pack.clone()), Some(member.clone()))
    }

    pub(super) fn finish(self) -> Vec<Pack> {
        self.0
            .into_iter()
            .map(|(id, group)| Pack {
                name: group.name.unwrap_or_else(|| id.clone()),
                id,
                missing: group
                    .declared
                    .into_values()
                    .filter(|m| {
                        !group.installed.contains(&m.id) && !group.conflicts.contains(&m.id)
                    })
                    .collect(),
            })
            .collect()
    }
}

static CREATE_MEMBER: Mutex<()> = Mutex::new(());

pub(crate) fn create_member(root: &Path, pack_id: &str, expected: &MissingMember) -> Result<()> {
    let _guard = CREATE_MEMBER.lock().unwrap_or_else(|e| e.into_inner());
    // Re-read every member. Renames, new installs or changed declarations since
    // the confirmation dialog must never redirect the confirmed operation.
    let inventory = inventory::scan(root)?;
    let pack = inventory
        .packs
        .iter()
        .find(|p| p.id == pack_id)
        .context("Pack is no longer installed")?;
    if !pack.missing.contains(expected) {
        bail!("Pack members changed. Reload the pack before creating this folder.");
    }
    let root = root.canonicalize()?;
    let mut parent = root.clone();
    for component in expected.folder.split('/') {
        if (super::local_config_path(&parent).is_some()
            || (parent.starts_with(root.join("Aircraft")) && inventory::has_aircraft(&parent)))
            && parent != root
            && !is_shared_parent(&root, &parent)
        {
            bail!("Pack member destination is inside another add-on");
        }
        parent.push(component);
        if parent.try_exists()? {
            // Do not follow a junction into a different add-on or a simulator directory.
            if parent.canonicalize()? != parent || !parent.is_dir() {
                bail!(
                    "Pack member destination is not an ordinary folder: {}",
                    parent.display()
                );
            }
        } else {
            fs::create_dir(&parent)?;
        }
    }
    if fs::read_dir(&parent)?.next().is_some() {
        bail!(
            "Pack member destination is already in use: {}",
            expected.folder
        );
    }
    let mut seed = tempfile::NamedTempFile::new_in(&parent)?;
    writeln!(
        seed,
        "name|{}\nzone|custom\nmodule|{}\nversion|none\ndisabled|false\npack|{}\nmember|{}\npack_name|{}",
        expected.id, expected.depot, pack_id, expected.id, pack.name
    )?;
    seed.persist_noclobber(parent.join(LOCAL_CFG_FILE))?;
    Ok(())
}

fn is_shared_parent(root: &Path, parent: &Path) -> bool {
    // FlyWithLua can manage its own plugin and still host independent script products.
    [
        "Resources/plugins/FlyWithLua",
        "Resources/plugins/FlyWithLua/Scripts",
        "Resources/plugins/PythonPlugins",
    ]
    .iter()
    .any(|folder| parent == root.join(folder))
}
