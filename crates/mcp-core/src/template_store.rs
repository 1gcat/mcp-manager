use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::adapters::json_mcp_servers;
use crate::error::{AppError, AppResult};
use crate::paths;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TemplateMeta {
    pub id: String,
    pub display_name: String,
    pub created_at: String,
    pub updated_at: String,
}

pub fn validate_item_id(id: &str) -> AppResult<()> {
    let mut comps = Path::new(id).components();
    let single_normal =
        matches!(comps.next(), Some(std::path::Component::Normal(_))) && comps.next().is_none();
    if !single_normal
        || id.is_empty()
        || id == "."
        || id == ".."
        || id.contains('/')
        || id.contains('\\')
        || id.contains(':')
        || id.chars().any(char::is_control)
    {
        return Err(AppError::Message(format!("invalid item id `{id}`")));
    }
    Ok(())
}

pub fn template_mcp_path(data_root: &Path, id: &str) -> AppResult<PathBuf> {
    Ok(template_dir(data_root, id)?.join("mcp.json"))
}

fn template_dir(data_root: &Path, id: &str) -> AppResult<PathBuf> {
    validate_item_id(id)?;
    Ok(data_root.join("templates").join(id))
}

fn template_meta_path(data_root: &Path, id: &str) -> AppResult<PathBuf> {
    Ok(template_dir(data_root, id)?.join("meta.json"))
}

fn now_rfc3339() -> String {
    chrono::Utc::now().to_rfc3339()
}

fn read_meta(data_root: &Path, id: &str) -> AppResult<TemplateMeta> {
    let path = template_meta_path(data_root, id)?;
    if !path.is_file() {
        return Err(AppError::Message(format!("template `{id}` not found")));
    }
    let raw = std::fs::read_to_string(path)?;
    Ok(serde_json::from_str(&raw)?)
}

fn write_meta(data_root: &Path, meta: &TemplateMeta) -> AppResult<()> {
    let path = template_meta_path(data_root, &meta.id)?;
    let json = serde_json::to_string_pretty(meta)?;
    crate::adapters::atomic_write_bytes(&path, json.as_bytes())
}

pub fn list_templates(data_root: &Path) -> AppResult<Vec<TemplateMeta>> {
    let templates_root = data_root.join("templates");
    if !templates_root.is_dir() {
        return Ok(Vec::new());
    }

    let mut out = Vec::new();
    for entry in std::fs::read_dir(&templates_root)? {
        let entry = entry?;
        if !entry.file_type()?.is_dir() {
            continue;
        }
        let dir_name = entry.file_name().to_string_lossy().into_owned();
        if validate_item_id(&dir_name).is_err() {
            tracing::warn!(dir = %dir_name, "skipping template directory with invalid id");
            continue;
        }
        let meta_path = template_meta_path(data_root, &dir_name)?;
        if !meta_path.is_file() {
            continue;
        }
        let raw = match std::fs::read_to_string(&meta_path) {
            Ok(raw) => raw,
            Err(err) => {
                tracing::warn!(dir = %dir_name, error = %err, "skipping unreadable template meta.json");
                continue;
            }
        };
        let meta = match serde_json::from_str::<TemplateMeta>(&raw) {
            Ok(meta) => meta,
            Err(err) => {
                tracing::warn!(dir = %dir_name, error = %err, "skipping malformed template meta.json");
                continue;
            }
        };
        if validate_item_id(&meta.id).is_err() || meta.id != dir_name {
            tracing::warn!(
                dir = %dir_name,
                meta_id = %meta.id,
                "skipping template directory with mismatched or invalid meta.id"
            );
            continue;
        }
        out.push(meta);
    }
    out.sort_by(|a, b| a.display_name.cmp(&b.display_name));
    Ok(out)
}

pub fn create_template(data_root: &Path, display_name: &str) -> AppResult<TemplateMeta> {
    if display_name.trim().is_empty() {
        return Err(AppError::Message("display name must not be empty".into()));
    }
    paths::ensure_data_layout_at(data_root)?;

    let id = uuid::Uuid::new_v4().to_string();
    let now = now_rfc3339();
    let meta = TemplateMeta {
        id: id.clone(),
        display_name: display_name.to_string(),
        created_at: now.clone(),
        updated_at: now,
    };

    let dir = template_dir(data_root, &id)?;
    std::fs::create_dir_all(&dir)?;

    write_meta(data_root, &meta)?;

    let mcp_path = template_mcp_path(data_root, &id)?;
    let empty = json_mcp_servers::to_pretty_json(&serde_json::json!({ "mcpServers": {} }))?;
    crate::adapters::atomic_write_bytes(&mcp_path, empty.as_bytes())?;

    Ok(meta)
}

pub fn rename_template(data_root: &Path, id: &str, display_name: &str) -> AppResult<()> {
    if display_name.trim().is_empty() {
        return Err(AppError::Message("display name must not be empty".into()));
    }
    validate_item_id(id)?;
    let mut meta = read_meta(data_root, id)?;
    if validate_item_id(&meta.id).is_err() || meta.id != id {
        return Err(AppError::Message(format!(
            "template metadata id `{}` does not match `{id}`",
            meta.id
        )));
    }
    meta.display_name = display_name.to_string();
    meta.updated_at = now_rfc3339();
    write_meta(data_root, &meta)
}

pub fn delete_template(data_root: &Path, id: &str) -> AppResult<()> {
    let dir = template_dir(data_root, id)?;
    if !dir.is_dir() {
        return Err(AppError::Message(format!("template `{id}` not found")));
    }
    std::fs::remove_dir_all(dir)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn create_template_writes_meta_and_empty_mcp_json() {
        let root = tempfile::tempdir().unwrap();
        let meta = create_template(root.path(), "My Template").unwrap();
        assert!(!meta.id.is_empty());
        assert_eq!(meta.display_name, "My Template");
        assert_eq!(meta.created_at, meta.updated_at);

        let meta_path = template_meta_path(root.path(), &meta.id).unwrap();
        assert!(meta_path.is_file());
        let on_disk: TemplateMeta =
            serde_json::from_str(&fs::read_to_string(meta_path).unwrap()).unwrap();
        assert_eq!(on_disk, meta);

        let mcp_path = template_mcp_path(root.path(), &meta.id).unwrap();
        assert_eq!(
            fs::read_to_string(mcp_path).unwrap(),
            r#"{
  "mcpServers": {}
}"#
        );
    }

    #[test]
    fn list_templates_returns_created_templates() {
        let root = tempfile::tempdir().unwrap();
        assert_eq!(list_templates(root.path()).unwrap(), vec![]);

        let a = create_template(root.path(), "Alpha").unwrap();
        let b = create_template(root.path(), "Beta").unwrap();
        let mut list = list_templates(root.path()).unwrap();
        list.sort_by(|x, y| x.display_name.cmp(&y.display_name));
        assert_eq!(list, vec![a, b]);
    }

    #[test]
    fn rename_template_updates_display_name_and_updated_at() {
        let root = tempfile::tempdir().unwrap();
        let meta = create_template(root.path(), "Old").unwrap();
        let created_at = meta.created_at.clone();

        rename_template(root.path(), &meta.id, "New Name").unwrap();
        let list = list_templates(root.path()).unwrap();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].display_name, "New Name");
        assert_eq!(list[0].created_at, created_at);
        assert_ne!(list[0].updated_at, created_at);
    }

    #[test]
    fn delete_template_removes_directory() {
        let root = tempfile::tempdir().unwrap();
        let meta = create_template(root.path(), "Gone").unwrap();
        let dir = template_dir(root.path(), &meta.id).unwrap();
        assert!(dir.is_dir());

        delete_template(root.path(), &meta.id).unwrap();
        assert!(!dir.exists());
        assert_eq!(list_templates(root.path()).unwrap(), vec![]);
    }

    #[test]
    fn rename_missing_template_errors() {
        let root = tempfile::tempdir().unwrap();
        paths::ensure_data_layout_at(root.path()).unwrap();
        let err = rename_template(root.path(), "missing-id", "X").unwrap_err();
        assert!(err.to_string().contains("not found"));
    }

    #[test]
    fn rejects_path_traversal_and_invalid_ids_in_paths_rename_and_delete() {
        let root = tempfile::tempdir().unwrap();
        paths::ensure_data_layout_at(root.path()).unwrap();
        let backup = root.path().join("backup");
        fs::create_dir_all(&backup).unwrap();

        for bad in [
            "../backup",
            "..\\backup",
            "a/b",
            "a\\b",
            ".",
            "..",
            "",
            "c:evil",
            "bad\0id",
        ] {
            assert!(template_mcp_path(root.path(), bad).is_err(), "{bad:?}");
            assert!(rename_template(root.path(), bad, "X").is_err(), "{bad:?}");
            assert!(delete_template(root.path(), bad).is_err(), "{bad:?}");
        }
        assert!(backup.is_dir(), "backup directory must never be deleted");
    }

    #[test]
    fn list_templates_skips_mismatched_or_invalid_meta_id() {
        let root = tempfile::tempdir().unwrap();
        paths::ensure_data_layout_at(root.path()).unwrap();
        let good = create_template(root.path(), "Good").unwrap();

        let tampered_dir = root.path().join("templates").join("tampered");
        fs::create_dir_all(&tampered_dir).unwrap();
        fs::write(
            tampered_dir.join("meta.json"),
            r#"{"id":"../backup","display_name":"Evil","created_at":"2026-01-01T00:00:00Z","updated_at":"2026-01-01T00:00:00Z"}"#,
        )
        .unwrap();

        let mismatch_dir = root.path().join("templates").join("dir-a");
        fs::create_dir_all(&mismatch_dir).unwrap();
        fs::write(
            mismatch_dir.join("meta.json"),
            r#"{"id":"dir-b","display_name":"Mismatch","created_at":"2026-01-01T00:00:00Z","updated_at":"2026-01-01T00:00:00Z"}"#,
        )
        .unwrap();

        let list = list_templates(root.path()).unwrap();
        assert_eq!(list, vec![good]);
    }
}
