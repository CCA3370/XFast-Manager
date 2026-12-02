use crate::error::ApiError;
use sea_orm::sea_query::OnConflict;
use sea_orm::{
    ActiveValue, ColumnTrait, ConnectionTrait, DatabaseBackend, DatabaseConnection, EntityTrait,
    QueryFilter, QueryOrder, Set, Statement, TransactionTrait,
};
use sea_orm_migration::SchemaManager;
use std::collections::{HashMap, HashSet};
use std::io::{ErrorKind, Write};
use std::path::Path;

use super::entities::{
    addon_presets as presets, airport_flatten_overrides as flatten, gateway_installs as gateway,
};
use super::{connection, root_identity};

/// Shared presets have no root field. Bind them to one installation without modifying scenery.db.
pub(super) fn preset_owner(directory: &Path, candidate: &str) -> Result<Option<String>, ApiError> {
    if !directory.join("scenery.db").try_exists()? {
        return Ok(None);
    }
    let owner_file = directory.join("legacy-preset-installation");
    match std::fs::read_to_string(&owner_file) {
        Ok(owner) => return Ok(Some(owner)),
        Err(error) if error.kind() == ErrorKind::NotFound => {}
        Err(error) => return Err(error.into()),
    }

    // A disconnected installation can be resolved when it is available again.
    let owner = root_identity(candidate).unwrap_or_else(|_| candidate.to_owned());
    let mut pending = tempfile::NamedTempFile::new_in(directory)?;
    pending.write_all(owner.as_bytes())?;
    pending.as_file().sync_all()?;
    match pending.persist_noclobber(&owner_file) {
        Ok(_) => Ok(Some(owner)),
        Err(error) if error.error.kind() == ErrorKind::AlreadyExists => {
            Ok(Some(std::fs::read_to_string(owner_file)?))
        }
        Err(error) => Err(error.error.into()),
    }
}

pub(super) async fn mark_imported(conn: &impl ConnectionTrait) -> Result<(), ApiError> {
    conn.execute_unprepared(
        "INSERT OR IGNORE INTO installation_imports (name) VALUES ('root_records')",
    )
    .await?;
    Ok(())
}

pub(super) async fn import_presets(
    conn: &DatabaseConnection,
    source: &Path,
) -> Result<(), ApiError> {
    let txn = conn.begin().await?;
    // Claim the import in the same transaction as the copies, including on concurrent retries.
    let claim = txn
        .execute_unprepared(
            "INSERT OR IGNORE INTO installation_imports (name) VALUES ('legacy_presets')",
        )
        .await?;
    if claim.rows_affected() == 0 {
        txn.commit().await?;
        return Ok(());
    }

    let legacy = connection::open_read_only_at(source).await?;
    if SchemaManager::new(&legacy)
        .has_table("addon_presets")
        .await?
    {
        let previous = presets::Entity::find()
            .order_by_asc(presets::Column::Id)
            .all(&legacy)
            .await?;
        let existing: HashMap<_, _> = presets::Entity::find()
            .all(&txn)
            .await?
            .into_iter()
            .map(|row| (row.name.clone(), row))
            .collect();
        let mut names: HashSet<_> = previous
            .iter()
            .map(|row| row.name.clone())
            .chain(existing.keys().cloned())
            .collect();
        for mut row in previous {
            if let Some(current) = existing.get(&row.name) {
                if current.description == row.description
                    && same_snapshot(&row.snapshot, &current.snapshot)
                {
                    continue;
                }
                let base = row.name;
                let mut suffix = 2;
                loop {
                    row.name = format!("{base} ({suffix})");
                    if names.insert(row.name.clone()) {
                        break;
                    }
                    suffix += 1;
                }
            }
            let mut entry: presets::ActiveModel = row.into();
            entry.id = ActiveValue::NotSet;
            presets::Entity::insert(entry)
                .exec_without_returning(&txn)
                .await?;
        }
    }
    txn.commit().await?;
    Ok(())
}

fn same_snapshot(left: &str, right: &str) -> bool {
    use serde_json::{from_str, Value};
    left == right
        || matches!((from_str::<Value>(left), from_str::<Value>(right)), (Ok(a), Ok(b)) if a == b)
}

fn owned_by_root(path: &str, identity: &str) -> bool {
    // Gateway stored a canonical Windows path with forward slashes and folded case.
    #[cfg(windows)]
    let windows_path = path.replace('/', "\\");
    #[cfg(windows)]
    let path = windows_path.as_str();
    Path::new(path).is_absolute() && root_identity(path).is_ok_and(|root| root == identity)
}

pub(super) async fn import_root_records(
    conn: &DatabaseConnection,
    directory: &Path,
    identity: &str,
) -> Result<(), ApiError> {
    let imported = conn
        .query_one(Statement::from_string(
            DatabaseBackend::Sqlite,
            "SELECT name FROM installation_imports WHERE name = 'root_records'",
        ))
        .await?
        .is_some();
    if imported {
        return Ok(());
    }

    let mut previous_gateway = Vec::new();
    let mut previous_flatten = Vec::new();
    let legacy_path = directory.join("scenery.db");
    if legacy_path.is_file() {
        let legacy = connection::open_read_only_at(&legacy_path).await?;
        let schema = SchemaManager::new(&legacy);
        if schema.has_table("gateway_installs").await? {
            let key = crate::gateway::normalize_xplane_key(Path::new(identity));
            if owned_by_root(&key, identity) {
                previous_gateway = gateway::Entity::find()
                    .filter(gateway::Column::XplanePath.eq(key))
                    .all(&legacy)
                    .await?;
            }
        }
        if schema.has_table("airport_flatten_overrides").await? {
            previous_flatten = flatten::Entity::find()
                .order_by_desc(flatten::Column::UpdatedAt)
                .order_by_desc(flatten::Column::Id)
                .all(&legacy)
                .await?;
            let mut ownership = HashMap::new();
            previous_flatten.retain(|row| {
                *ownership
                    .entry(row.xplane_path.clone())
                    .or_insert_with(|| owned_by_root(&row.xplane_path, identity))
            });
        }
    }

    let txn = conn.begin().await?;
    let scoped_flatten = flatten::Entity::find()
        .order_by_desc(flatten::Column::UpdatedAt)
        .order_by_desc(flatten::Column::Id)
        .all(&txn)
        .await?;
    flatten::Entity::delete_many().exec(&txn).await?;
    for row in scoped_flatten.into_iter().chain(previous_flatten) {
        let source_path =
            crate::airport_flatten::canonical_source_path(Path::new(&row.source_path));
        let mut entry: flatten::ActiveModel = row.into();
        entry.id = ActiveValue::NotSet;
        entry.xplane_path = Set(identity.to_owned());
        entry.source_path = Set(source_path);
        flatten::Entity::insert(entry)
            .on_conflict(OnConflict::new().do_nothing().to_owned())
            .exec_without_returning(&txn)
            .await?;
    }

    for row in previous_gateway {
        let mut entry: gateway::ActiveModel = row.into();
        entry.id = ActiveValue::NotSet;
        gateway::Entity::insert(entry)
            .on_conflict(OnConflict::new().do_nothing().to_owned())
            .exec_without_returning(&txn)
            .await?;
    }
    mark_imported(&txn).await?;
    txn.commit().await?;
    Ok(())
}
