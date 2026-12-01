use super::compute_file_crc32;
use anyhow::Result;
use std::collections::BTreeMap;
use std::fs;
use std::io::Write;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::UNIX_EPOCH;

static WORKERS: Mutex<Option<Arc<rayon::ThreadPool>>> = Mutex::new(None);

// Share the user's limit across products being checked at the same time.
pub(super) fn with_workers<T: Send>(
    limit: Option<usize>,
    check: impl FnOnce() -> Result<T> + Send,
) -> Result<T> {
    let Some(limit) = limit.filter(|n| *n > 0).map(|n| n.min(32)) else {
        return check();
    };
    let pool = {
        let mut cached = WORKERS.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(pool) = cached
            .as_ref()
            .filter(|pool| pool.current_num_threads() == limit)
        {
            pool.clone()
        } else {
            let pool = Arc::new(rayon::ThreadPoolBuilder::new().num_threads(limit).build()?);
            *cached = Some(pool.clone());
            pool
        }
    };
    pool.install(check)
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct Entry {
    size: u64,
    modified: u64,
    pub(super) crc: u32,
}

pub(super) struct Cache {
    entries: BTreeMap<String, Entry>,
    saved_at: Option<u64>,
}

impl Cache {
    pub(super) fn load(root: &Path) -> Self {
        let path = root.join("skunkcrafts/crc_cache.txt");
        let text = fs::read_to_string(&path).unwrap_or_default();
        let entries = text
            .lines()
            .filter_map(|line| {
                let mut row = line.split('|');
                let name = row.next()?;
                let entry = Entry {
                    size: row.next()?.parse().ok()?,
                    modified: row.next()?.parse().ok()?,
                    crc: row.next()?.parse().ok()?,
                };
                Some((name.to_owned(), entry))
            })
            .collect();
        let saved_at = fs::metadata(path)
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map(|d| d.as_secs());
        Self { entries, saved_at }
    }

    pub(super) fn check(
        &self,
        rel: &str,
        path: &Path,
        buffer: &mut [u8],
        full: bool,
    ) -> Result<Entry> {
        let metadata = fs::metadata(path)?;
        let modified = metadata
            .modified()?
            .duration_since(UNIX_EPOCH)
            .map_or(0, |v| v.as_secs());
        let size = metadata.len();
        // The interoperable cache uses whole seconds. Re-read files that could
        // have changed in the same second as the cache write.
        if !full
            && self
                .saved_at
                .is_some_and(|saved| modified > 0 && modified < saved)
        {
            if let Some(cached) = self
                .entries
                .get(rel)
                .filter(|v| v.modified == modified && v.size == size)
            {
                return Ok(*cached);
            }
        }
        Ok(Entry {
            size,
            modified,
            crc: compute_file_crc32(path, buffer)?,
        })
    }

    pub(super) fn save(&self, root: &Path, checks: &[(&str, Entry, bool)]) -> Result<()> {
        if checks.len() == self.entries.len()
            && checks
                .iter()
                .all(|(p, e, _)| self.entries.get(*p) == Some(e))
        {
            return Ok(());
        }
        let dir = root.join("skunkcrafts");
        fs::create_dir_all(&dir)?;
        crate::path_utils::validate_child_path(root, &dir)?;
        let mut file = tempfile::NamedTempFile::new_in(&dir)?;
        for (path, e, _) in checks {
            writeln!(file, "{path}|{}|{}|{}", e.size, e.modified, e.crc)?;
        }
        file.persist(dir.join("crc_cache.txt"))?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn configured_concurrency_is_used_for_file_checks() {
        for n in [1, 2, 2] {
            assert_eq!(
                super::with_workers(Some(n), || Ok(rayon::current_num_threads())).unwrap(),
                n
            );
        }
    }
    use super::*;
    use std::time::Duration;
    #[test]
    fn full_check_replaces_a_stale_interoperable_checksum() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        fs::create_dir(root.join("skunkcrafts")).unwrap();
        let path = root.join("model.bin");
        fs::write(&path, b"bad").unwrap();
        fs::OpenOptions::new()
            .write(true)
            .open(&path)
            .unwrap()
            .set_modified(UNIX_EPOCH + Duration::from_secs(1234567890))
            .unwrap();
        let old = crc32fast::hash(b"new");
        fs::write(
            root.join("skunkcrafts/crc_cache.txt"),
            format!("model.bin|3|1234567890|{old}\n"),
        )
        .unwrap();
        let cache = Cache::load(root);
        let mut buffer = [0; 16];
        assert_eq!(
            cache
                .check("model.bin", &path, &mut buffer, false)
                .unwrap()
                .crc,
            old
        );
        let checked = cache.check("model.bin", &path, &mut buffer, true).unwrap();
        assert_eq!(checked.crc, crc32fast::hash(b"bad"));
        cache.save(root, &[("model.bin", checked, true)]).unwrap();
        assert_eq!(
            Cache::load(root)
                .check("model.bin", &path, &mut buffer, false)
                .unwrap()
                .crc,
            checked.crc
        );
    }
}
