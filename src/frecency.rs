use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs::{self, OpenOptions};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};
use url::Url;

const MAX_URL_ENTRIES: usize = 4000;
const MAX_HOST_ENTRIES: usize = 1000;

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct FrecencyEntry {
    pub rank: f64,
    pub last_accessed: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct FrecencyStore {
    #[serde(default)]
    pub urls: HashMap<String, FrecencyEntry>,
    #[serde(default)]
    pub hosts: HashMap<String, FrecencyEntry>,
}

impl FrecencyStore {
    /// Returns the path to the persistent frecency database file.
    pub fn default_path() -> Option<PathBuf> {
        dirs::data_local_dir().map(|d| d.join("ztab").join("frecency.json"))
    }

    /// Loads the frecency store from disk, returning an empty store if missing or unreadable.
    pub fn load(path: &Path) -> Self {
        let Ok(bytes) = fs::read(path) else {
            return Self::default();
        };
        serde_json::from_slice(&bytes).unwrap_or_default()
    }

    /// Saves the frecency store atomically to disk.
    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let tmp_path = path.with_extension(format!("json.tmp.{}", std::process::id()));
        let data = serde_json::to_vec(self)?;
        fs::write(&tmp_path, data)?;
        fs::rename(&tmp_path, path)?;
        Ok(())
    }

    /// Acquires an exclusive OS file lock, reloads the shared frecency DB from `path`,
    /// records the visit, and saves atomically so multiple Chrome profile hosts never
    /// overwrite each other's updates.
    pub fn record_visit_and_save(
        path: &Path,
        raw_url: &str,
        delta: f64,
        now_secs: u64,
    ) -> std::io::Result<()> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let lock_path = path.with_extension("lock");
        let lock_file = OpenOptions::new()
            .create(true)
            .read(true)
            .write(true)
            .truncate(false)
            .open(&lock_path)?;
        lock_file.lock()?;

        let mut store = Self::load(path);
        store.record_visit(raw_url, delta, now_secs);
        store.save(path)
    }

    /// Records a visit or explicit jump to `raw_url` with weight `delta` at `now_secs`.
    pub fn record_visit(&mut self, raw_url: &str, delta: f64, now_secs: u64) {
        let Some(norm_url) = normalize_url(raw_url) else {
            return;
        };

        let url_entry = self.urls.entry(norm_url).or_default();
        url_entry.rank += delta;
        url_entry.last_accessed = url_entry.last_accessed.max(now_secs);

        if let Some(host) = extract_host(raw_url) {
            let host_entry = self.hosts.entry(host).or_default();
            host_entry.rank += delta;
            host_entry.last_accessed = host_entry.last_accessed.max(now_secs);
        }

        prune_if_needed(&mut self.urls, MAX_URL_ENTRIES);
        prune_if_needed(&mut self.hosts, MAX_HOST_ENTRIES);
    }

    /// Computes a zoxide-style time-decayed frecency score for `raw_url`.
    pub fn score(&self, raw_url: &str, now_secs: u64) -> f64 {
        let url_score = normalize_url(raw_url)
            .and_then(|u| self.urls.get(&u))
            .map(|e| decayed_rank(e, now_secs))
            .unwrap_or(0.0);

        let host_score = extract_host(raw_url)
            .and_then(|h| self.hosts.get(&h))
            .map(|e| decayed_rank(e, now_secs))
            .unwrap_or(0.0);

        url_score + 0.35 * host_score
    }
}

pub fn now_unix_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Normalizes a URL for frecency keying by dropping fragments and trailing slashes.
pub fn normalize_url(raw_url: &str) -> Option<String> {
    if raw_url.is_empty()
        || raw_url.starts_with("chrome://newtab")
        || raw_url.starts_with("about:blank")
    {
        return None;
    }
    if let Ok(mut parsed) = Url::parse(raw_url) {
        parsed.set_fragment(None);
        let mut s = parsed.to_string();
        if s.ends_with('/') && parsed.path() == "/" && parsed.query().is_none() {
            s.pop();
        }
        Some(s)
    } else {
        Some(raw_url.to_string())
    }
}

pub fn extract_host(raw_url: &str) -> Option<String> {
    let parsed = Url::parse(raw_url).ok()?;
    let host = parsed.host_str()?;
    Some(host.strip_prefix("www.").unwrap_or(host).to_ascii_lowercase())
}

fn decayed_rank(entry: &FrecencyEntry, now_secs: u64) -> f64 {
    let age = now_secs.saturating_sub(entry.last_accessed);
    let multiplier = if age < 3_600 {
        4.0
    } else if age < 86_400 {
        2.0
    } else if age < 604_800 {
        0.5
    } else {
        0.25
    };
    entry.rank * multiplier
}

fn prune_if_needed(map: &mut HashMap<String, FrecencyEntry>, max_entries: usize) {
    if map.len() <= max_entries {
        return;
    }
    let mut keys_by_score: Vec<(String, f64)> = map
        .iter()
        .map(|(k, v)| (k.clone(), v.rank))
        .collect();
    keys_by_score.sort_by(|a, b| a.1.partial_cmp(&b.1).unwrap_or(std::cmp::Ordering::Equal));
    let remove_count = map.len() - (max_entries * 3 / 4);
    for (k, _) in keys_by_score.into_iter().take(remove_count) {
        map.remove(&k);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frecency_prefers_recent_and_frequent() {
        let mut store = FrecencyStore::default();
        let now = 1_700_000_000;
        store.record_visit("https://supabase.com/dashboard/project/abc#section", 2.0, now - 60);
        store.record_visit("https://example.com/docs", 2.0, now - 200_000);

        let supa = store.score("https://supabase.com/dashboard/project/abc", now);
        let supa_new_page = store.score("https://supabase.com/docs/guides/auth", now);
        let example = store.score("https://example.com/docs", now);

        assert!(supa > example);
        assert!(supa_new_page > 0.0);
        assert!(supa > supa_new_page);
    }

    #[test]
    fn concurrent_profile_updates_preserve_all_visits() {
        let dir = std::env::temp_dir().join(format!("ztab-frecency-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let db_path = dir.join("frecency.json");

        let p1 = db_path.clone();
        let p2 = db_path.clone();
        let now = 1_700_000_000;

        let t1 = std::thread::spawn(move || {
            for _ in 0..10 {
                FrecencyStore::record_visit_and_save(&p1, "https://supabase.com/dashboard", 1.0, now)
                    .unwrap();
            }
        });
        let t2 = std::thread::spawn(move || {
            for _ in 0..10 {
                FrecencyStore::record_visit_and_save(&p2, "https://github.com/pulls", 1.0, now)
                    .unwrap();
            }
        });

        t1.join().unwrap();
        t2.join().unwrap();

        let merged = FrecencyStore::load(&db_path);
        assert_eq!(merged.urls.get("https://supabase.com/dashboard").unwrap().rank, 10.0);
        assert_eq!(merged.urls.get("https://github.com/pulls").unwrap().rank, 10.0);

        let _ = fs::remove_dir_all(&dir);
    }
}
