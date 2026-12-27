use super::{Key, Layers};
use sha2::{Digest, Sha256};
use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

const VERSION: u8 = 1;
const TTL: u64 = 24 * 60 * 60;
const MAX_BYTES: u64 = 192 * 1024;
const MAX_FILES: usize = 128;
type Unit = (usize, Layers);

fn now() -> Option<u64> {
    Some(SystemTime::now().duration_since(UNIX_EPOCH).ok()?.as_secs())
}

fn root() -> Option<PathBuf> {
    Some(
        crate::storage::jcode_dir()
            .ok()?
            .join("cache/compaction-previews"),
    )
}

fn identity(scope: &str, key: &Key) -> Option<Key> {
    if scope.trim().is_empty() {
        return None;
    }
    Some(
        Sha256::new()
            .chain_update(key)
            .chain_update(scope.as_bytes())
            .finalize()
            .into(),
    )
}

fn valid(units: &[Unit]) -> bool {
    let mut previous = 0;
    (1..=4).contains(&units.len())
        && units.iter().all(|(end, digest)| {
            let ordered = *end > previous;
            previous = *end;
            ordered
                && digest.meta.importance <= 100
                && digest
                    .layers
                    .iter()
                    .zip([3600, 2000, 1000, 500])
                    .all(|(s, limit)| !s.trim().is_empty() && s.chars().count() <= limit)
        })
}

pub(super) fn load(scope: &str, key: &Key) -> Option<Vec<Unit>> {
    read_entry(&root()?, &identity(scope, key)?, now()?)
}

fn read_entry(dir: &Path, id: &Key, time: u64) -> Option<Vec<Unit>> {
    let path = dir.join(hex::encode(id));
    let meta = fs::symlink_metadata(&path).ok()?;
    if !meta.is_file() || meta.len() > MAX_BYTES {
        return None;
    }
    let mut bytes = Vec::new();
    fs::File::open(path)
        .ok()?
        .take(MAX_BYTES + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    if !(32..=MAX_BYTES).contains(&(bytes.len() as u64)) {
        return None;
    }
    let (checksum, body) = bytes.split_at(32);
    if checksum != &Sha256::digest(body)[..] {
        return None;
    }
    let (version, stored_id, created, units): (u8, Key, u64, Vec<Unit>) =
        serde_json::from_slice(body).ok()?;
    if version != VERSION || stored_id != *id || time.checked_sub(created)? >= TTL || !valid(&units)
    {
        return None;
    }
    // Require the writer's exact encoding, including nested fields serde might ignore.
    (serde_json::to_vec(&(version, id, created, &units)).ok()? == body).then_some(units)
}

pub(super) fn save(scope: &str, key: &Key, units: &[Unit]) {
    if let (Some(dir), Some(id), Some(time)) = (root(), identity(scope, key), now()) {
        let _ = write_entry(&dir, &id, time, units);
    }
}

fn write_entry(dir: &Path, id: &Key, time: u64, units: &[Unit]) -> Option<()> {
    if !valid(units) {
        return None;
    }
    let body = serde_json::to_vec(&(VERSION, id, time, units)).ok()?;
    if body.len() as u64 + 32 > MAX_BYTES {
        return None;
    }
    fs::create_dir_all(dir).ok()?;
    if !fs::symlink_metadata(dir).ok()?.is_dir() {
        return None;
    }
    let mut file = tempfile::NamedTempFile::new_in(dir).ok()?;
    file.write_all(&Sha256::digest(&body)).ok()?;
    file.write_all(&body).ok()?;
    let path = dir.join(hex::encode(id));
    file.persist(&path).ok()?;
    prune(dir, &path);
    Some(())
}

// Limit all sessions together. Modification time is only for eviction.
fn prune(dir: &Path, keep: &Path) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    let mut files = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        let name = entry.file_name();
        if path == keep
            || name.len() != 64
            || !name.as_encoded_bytes().iter().all(u8::is_ascii_hexdigit)
        {
            continue;
        }
        let Ok(meta) = fs::symlink_metadata(&path) else {
            continue;
        };
        if !meta.is_file() {
            continue;
        }
        let Ok(modified) = meta.modified() else {
            continue;
        };
        if modified.elapsed().is_ok_and(|age| age.as_secs() >= TTL) || meta.len() > MAX_BYTES {
            let _ = fs::remove_file(path);
        } else {
            files.push((modified, path));
        }
    }
    files.sort_unstable();
    for (_, path) in files.into_iter().rev().skip(MAX_FILES - 1) {
        let _ = fs::remove_file(path);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn unit(end: usize) -> Unit {
        (
            end,
            Layers {
                layers: std::array::from_fn(|i| format!("level {i}")),
                meta: Default::default(),
            },
        )
    }

    #[test]
    fn isolated_atomic_replacement_and_expiry() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let id = identity("../session", &[1; 32]).unwrap();
        let other = identity("session", &[1; 32]).unwrap();
        assert_ne!(id, identity("../session", &[2; 32]).unwrap());
        assert!(identity(" ", &[1; 32]).is_none());
        write_entry(dir, &id, 10, &[unit(1)]).unwrap();
        write_entry(dir, &id, 11, &[unit(2), unit(3)]).unwrap();
        assert_eq!(fs::read_dir(dir).unwrap().count(), 1);
        assert_eq!(
            read_entry(dir, &id, 10 + TTL).unwrap()[1].1.layers[3],
            "level 3"
        );
        assert!(read_entry(dir, &id, 11 + TTL).is_none());
        assert!(read_entry(dir, &id, 10).is_none());
        fs::copy(dir.join(hex::encode(id)), dir.join(hex::encode(other))).unwrap();
        assert!(read_entry(dir, &other, 11).is_none());
    }

    #[test]
    fn rejects_corruption_wrong_version_and_invalid_ranges() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let id: Key = [4; 32];
        let path = dir.join(hex::encode(id));
        write_entry(dir, &id, 10, &[unit(1)]).unwrap();
        let mut bytes = fs::read(&path).unwrap();
        bytes[0] ^= 1;
        fs::write(&path, bytes).unwrap();
        assert!(read_entry(dir, &id, 10).is_none());
        for (version, units) in [
            (VERSION + 1, vec![unit(1)]),
            (VERSION, vec![unit(2), unit(2)]),
            (VERSION, vec![unit(0)]),
        ] {
            let body = serde_json::to_vec(&(version, id, 10, units)).unwrap();
            let mut file = Sha256::digest(&body).to_vec();
            file.extend(body);
            fs::write(&path, file).unwrap();
            assert!(read_entry(dir, &id, 10).is_none());
        }
        fs::write(&path, vec![0; MAX_BYTES as usize + 1]).unwrap();
        assert!(read_entry(dir, &id, 10).is_none());
        assert!(write_entry(&path, &id, 10, &[unit(1)]).is_none());
    }

    #[test]
    fn bounds_entries_and_preserves_unrelated_files() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        for i in 0..MAX_FILES {
            fs::write(dir.join(format!("{i:064x}")), b"old").unwrap();
        }
        fs::write(dir.join("other"), b"keep").unwrap();
        write_entry(dir, &[9; 32], 10, &[unit(1)]).unwrap();
        assert_eq!(fs::read_dir(dir).unwrap().count(), MAX_FILES + 1);
        assert!(dir.join("other").exists());
        assert!(read_entry(dir, &[9; 32], 10).is_some());
    }
}
