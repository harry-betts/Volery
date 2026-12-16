//! Commands and files an admin chose to always allow on this device.

use std::path::Path;

use serde::{Deserialize, Serialize};

const FILE: &str = "always-allow.json";
const MAX: usize = 500;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entry {
    /// ACP tool kind, e.g. `execute`.
    pub kind: String,
    /// The exact command or path.
    pub summary: String,
}

pub fn list(dir: &Path) -> Vec<Entry> {
    std::fs::read(dir.join(FILE)).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
}

fn save(dir: &Path, entries: &[Entry]) -> Result<(), String> {
    let tmp = dir.join("always-allow.tmp");
    let b = serde_json::to_vec_pretty(entries).map_err(|e| e.to_string())?;
    std::fs::write(&tmp, b).and_then(|_| std::fs::rename(&tmp, dir.join(FILE))).map_err(|e| format!("The device couldn't save this: {e}"))
}

pub fn contains(dir: &Path, kind: &str, summary: &str) -> bool {
    list(dir).iter().any(|e| e.kind == kind && e.summary == summary)
}

pub fn add(dir: &Path, kind: &str, summary: &str) -> Result<(), String> {
    let mut all = list(dir);
    let e = Entry { kind: kind.into(), summary: summary.into() };
    if all.contains(&e) {
        return Ok(());
    }
    if all.len() >= MAX {
        return Err("The list of always allowed commands is full. Remove some in Device settings.".into());
    }
    all.push(e);
    save(dir, &all)
}

pub fn remove(dir: &Path, kind: &str, summary: &str) -> Result<Vec<Entry>, String> {
    let mut all = list(dir);
    all.retain(|e| !(e.kind == kind && e.summary == summary));
    save(dir, &all)?;
    Ok(all)
}

#[cfg(test)]
mod tests {
    #[test]
    fn exact_matches_only_and_removable() {
        let dir = std::env::temp_dir().join(format!("volery-allow-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        super::add(&dir, "execute", "rm -rf /tmp/x").unwrap();
        assert!(super::contains(&dir, "execute", "rm -rf /tmp/x"));
        assert!(!super::contains(&dir, "execute", "rm -rf /tmp/x /"));
        assert!(!super::contains(&dir, "delete", "rm -rf /tmp/x"));
        assert!(super::remove(&dir, "execute", "rm -rf /tmp/x").unwrap().is_empty());
        assert!(!super::contains(&dir, "execute", "rm -rf /tmp/x"));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
