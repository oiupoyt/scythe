//! What the user chose to share, so the portal need not ask at every start.
//! The portal hands out a token for the choice; each works once.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// Tokens by what was asked for, see `PortalRequest::key`.
type Tokens = BTreeMap<String, String>;

fn path() -> Option<PathBuf> {
    Some(dirs::state_dir()?.join("scythe").join("screen-share.json"))
}

fn read(path: &Path) -> Tokens {
    std::fs::read_to_string(path).ok().and_then(|text| serde_json::from_str(&text).ok()).unwrap_or_default()
}

fn store(path: &Path, key: &str, token: Option<&str>) -> std::io::Result<()> {
    let before = read(path);
    let mut tokens = before.clone();
    match token {
        Some(token) => tokens.insert(key.to_string(), token.to_string()),
        // The user does not want it remembered.
        None => tokens.remove(key),
    };
    if tokens == before {
        return Ok(());
    }
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    crate::config::write_config_file(path, &serde_json::to_string_pretty(&tokens)?)
}

pub fn load(key: &str) -> Option<String> {
    read(&path()?).remove(key)
}

pub fn save(key: &str, token: Option<&str>) {
    if let Some(path) = path()
        && let Err(e) = store(&path, key, token)
    {
        eprintln!("Cannot remember what is shared, in {}: {}", path.display(), e);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_tokens_are_kept_apart_and_can_be_forgotten() {
        let dir = std::env::temp_dir().join(format!("scythe-token-{}", std::process::id()));
        let path = dir.join("state").join("screen-share.json");
        store(&path, "screen:", Some("one")).unwrap();
        store(&path, "window", Some("two")).unwrap();
        store(&path, "screen:", Some("three")).unwrap();
        let kept = read(&path);
        store(&path, "window", None).unwrap();
        let left = read(&path);
        std::fs::write(&path, "not json").unwrap();
        let broken = read(&path);
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(kept, Tokens::from([("screen:".into(), "three".into()), ("window".into(), "two".into())]));
        assert_eq!(left, Tokens::from([("screen:".into(), "three".into())]));
        assert!(broken.is_empty());
    }
}
