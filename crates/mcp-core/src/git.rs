use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsStr;
use std::path::Path;
use std::process::{Command, Output, Stdio};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::adapters;
use crate::domain::{DocKind, DocRef, McpEntry};
use crate::error::{AppError, AppResult};
use crate::paths;
use crate::platform;
use crate::sync;
use crate::template_store::{self, TemplateMeta, validate_item_id};

const DEFAULT_AUTHOR_NAME: &str = "MCP Manager";
const DEFAULT_AUTHOR_EMAIL: &str = "local@mcp-manager";
const MANIFEST_VERSION: u32 = 1;
const MANIFEST_PATH: &str = "manifest.json";
const LOG_FIELD_SEP: char = '\x1f';
const LOG_RECORD_SEP: char = '\x1e';
const LOG_FORMAT: &str = "--format=%H%x1f%h%x1f%aI%x1f%s%x1e";

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[serde(rename_all = "lowercase")]
pub enum SnapshotItemKind {
    Agent,
    Template,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum SnapshotChangeKind {
    Added,
    Modified,
    Deleted,
    Unchanged,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SnapshotChange {
    pub kind: SnapshotItemKind,
    pub id: String,
    pub display_name: String,
    pub change: SnapshotChangeKind,
    pub detail: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct GitRepoStatus {
    pub git_available: bool,
    pub initialized: bool,
    pub remote_url: Option<String>,
    pub last_commit: Option<SnapshotCommit>,
    pub pending_changes: Vec<SnapshotChange>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SnapshotCommit {
    pub sha: String,
    pub short_sha: String,
    pub timestamp: String,
    pub message: String,
    pub item_count: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct RestoreSelection {
    pub kind: SnapshotItemKind,
    pub id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct RestoreItemResult {
    pub kind: SnapshotItemKind,
    pub id: String,
    pub display_name: String,
    pub ok: bool,
    pub message: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
struct SnapshotManifest {
    version: u32,
    timestamp: String,
    os: String,
    app_version: String,
    agents: Vec<ManifestAgent>,
    templates: Vec<ManifestTemplate>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
struct ManifestAgent {
    id: String,
    display_name: String,
    format_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
struct ManifestTemplate {
    id: String,
    display_name: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
struct AgentSnapshot {
    agent_id: String,
    format_id: String,
    entries: Vec<McpEntry>,
}

struct AgentState {
    display_name: String,
    format_id: String,
    entry_count: usize,
    snapshot_json: String,
}

struct TemplateState {
    display_name: String,
    meta_json: String,
    mcp_json: Option<String>,
}

#[derive(Default)]
struct SnapshotState {
    agents: BTreeMap<String, AgentState>,
    templates: BTreeMap<String, TemplateState>,
    unreadable: BTreeMap<(SnapshotItemKind, String), (String, String)>,
}

pub fn git_status(data_root: &Path, docs: &[DocRef]) -> AppResult<GitRepoStatus> {
    git_status_with_env(data_root, docs, &[])
}

pub fn create_snapshot(
    data_root: &Path,
    docs: &[DocRef],
    message: &str,
) -> AppResult<SnapshotCommit> {
    create_snapshot_with_env(data_root, docs, message, &[])
}

pub fn list_snapshots(data_root: &Path, limit: usize) -> AppResult<Vec<SnapshotCommit>> {
    list_snapshots_with_env(data_root, limit, &[])
}

pub fn diff_snapshot_against_live(
    data_root: &Path,
    docs: &[DocRef],
    sha: &str,
) -> AppResult<Vec<SnapshotChange>> {
    diff_snapshot_against_live_with_env(data_root, docs, sha, &[])
}

pub fn set_remote(data_root: &Path, url: &str) -> AppResult<()> {
    set_remote_with_env(data_root, url, &[])
}

pub fn push(data_root: &Path) -> AppResult<String> {
    push_with_env(data_root, &[])
}

pub fn pull(data_root: &Path) -> AppResult<String> {
    pull_with_env(data_root, &[])
}

pub fn restore_items(
    data_root: &Path,
    docs: &[DocRef],
    sha: &str,
    selected: &[RestoreSelection],
) -> AppResult<Vec<RestoreItemResult>> {
    restore_items_with_env(data_root, docs, sha, selected, &[])
}

pub fn delete_snapshot(data_root: &Path, sha: &str) -> AppResult<()> {
    delete_snapshot_with_env(data_root, sha, &[])
}

fn git_status_with_env(
    data_root: &Path,
    docs: &[DocRef],
    extra_env: &[(&str, &OsStr)],
) -> AppResult<GitRepoStatus> {
    if !is_git_available(extra_env) {
        return Ok(GitRepoStatus {
            git_available: false,
            initialized: false,
            remote_url: None,
            last_commit: None,
            pending_changes: Vec::new(),
        });
    }

    let backup = paths::backup_dir(data_root);
    let initialized = is_repo_initialized(&backup);
    let live = collect_live_state_lenient(data_root, docs)?;

    if !initialized {
        let pending_changes = diff_states(&SnapshotState::default(), &live)
            .into_iter()
            .filter(|c| c.change != SnapshotChangeKind::Unchanged)
            .collect();
        return Ok(GitRepoStatus {
            git_available: true,
            initialized: false,
            remote_url: None,
            last_commit: None,
            pending_changes,
        });
    }

    let remote_url = get_remote_url(&backup, extra_env)?;
    let last_commit = list_snapshots_in_repo(&backup, 1, extra_env)?
        .into_iter()
        .next();
    let base = match &last_commit {
        Some(commit) => read_snapshot_state(&backup, &commit.sha, extra_env)?,
        None => SnapshotState::default(),
    };
    let pending_changes = diff_states(&base, &live)
        .into_iter()
        .filter(|c| c.change != SnapshotChangeKind::Unchanged)
        .collect();

    Ok(GitRepoStatus {
        git_available: true,
        initialized: true,
        remote_url,
        last_commit,
        pending_changes,
    })
}

fn create_snapshot_with_env(
    data_root: &Path,
    docs: &[DocRef],
    message: &str,
    extra_env: &[(&str, &OsStr)],
) -> AppResult<SnapshotCommit> {
    ensure_git_available(extra_env)?;
    let live = collect_live_state(data_root, docs)?;

    let backup = paths::backup_dir(data_root);
    ensure_repo_initialized(&backup, extra_env)?;
    ensure_local_author(&backup, extra_env)?;

    let timestamp = chrono::Utc::now().to_rfc3339();
    let manifest = SnapshotManifest {
        version: MANIFEST_VERSION,
        timestamp,
        os: std::env::consts::OS.to_string(),
        app_version: env!("CARGO_PKG_VERSION").to_string(),
        agents: live
            .agents
            .iter()
            .map(|(id, state)| ManifestAgent {
                id: id.clone(),
                display_name: state.display_name.clone(),
                format_id: state.format_id.clone(),
            })
            .collect(),
        templates: live
            .templates
            .iter()
            .map(|(id, state)| ManifestTemplate {
                id: id.clone(),
                display_name: state.display_name.clone(),
            })
            .collect(),
    };

    write_snapshot_tree(&backup, &manifest, &live)?;

    run_git(&backup, &["add", "-A"], extra_env)?;
    let commit_message = {
        let trimmed = message.trim();
        if trimmed.is_empty() {
            "Snapshot"
        } else {
            trimmed
        }
    };
    let staged_empty = run_git_raw(&backup, &["diff", "--cached", "--quiet"], extra_env)?
        .status
        .success();
    if staged_empty {
        run_git(
            &backup,
            &["commit", "--allow-empty", "-m", commit_message],
            extra_env,
        )?;
    } else {
        run_git(&backup, &["commit", "-m", commit_message], extra_env)?;
    }

    list_snapshots_in_repo(&backup, 1, extra_env)?
        .into_iter()
        .next()
        .ok_or_else(|| AppError::Git("failed to read newly created snapshot commit".into()))
}

fn list_snapshots_with_env(
    data_root: &Path,
    limit: usize,
    extra_env: &[(&str, &OsStr)],
) -> AppResult<Vec<SnapshotCommit>> {
    if limit == 0 {
        return Ok(Vec::new());
    }
    ensure_git_available(extra_env)?;
    let backup = paths::backup_dir(data_root);
    if !is_repo_initialized(&backup) {
        return Ok(Vec::new());
    }
    list_snapshots_in_repo(&backup, limit, extra_env)
}

fn diff_snapshot_against_live_with_env(
    data_root: &Path,
    docs: &[DocRef],
    sha: &str,
    extra_env: &[(&str, &OsStr)],
) -> AppResult<Vec<SnapshotChange>> {
    ensure_git_available(extra_env)?;
    let backup = paths::backup_dir(data_root);
    if !is_repo_initialized(&backup) {
        return Err(AppError::Git("backup repository is not initialized".into()));
    }
    let resolved_sha = resolve_commit_sha(&backup, sha, extra_env)?;
    let base = read_snapshot_state(&backup, &resolved_sha, extra_env)?;
    let live = collect_live_state_lenient(data_root, docs)?;
    Ok(diff_states(&base, &live))
}

fn set_remote_with_env(data_root: &Path, url: &str, extra_env: &[(&str, &OsStr)]) -> AppResult<()> {
    ensure_git_available(extra_env)?;
    let backup = paths::backup_dir(data_root);
    ensure_repo_initialized(&backup, extra_env)?;

    let trimmed = url.trim();
    let existing = get_remote_url(&backup, extra_env)?;
    if trimmed.is_empty() {
        if existing.is_some() {
            run_git(&backup, &["remote", "remove", "origin"], extra_env)?;
        }
        return Ok(());
    }
    if trimmed.starts_with('-') {
        return Err(AppError::Git("invalid remote URL".into()));
    }

    if existing.is_some() {
        run_git(
            &backup,
            &["remote", "set-url", "origin", "--", trimmed],
            extra_env,
        )?;
    } else {
        run_git(
            &backup,
            &["remote", "add", "origin", "--", trimmed],
            extra_env,
        )?;
    }
    Ok(())
}

fn push_with_env(data_root: &Path, extra_env: &[(&str, &OsStr)]) -> AppResult<String> {
    ensure_git_available(extra_env)?;
    let backup = paths::backup_dir(data_root);
    if !is_repo_initialized(&backup) {
        return Err(AppError::Git("backup repository is not initialized".into()));
    }
    if !has_head_commit(&backup, extra_env) {
        return Err(AppError::Git("no snapshots to push yet".into()));
    }
    if get_remote_url(&backup, extra_env)?.is_none() {
        return Err(AppError::Git("no remote `origin` configured".into()));
    }

    let out = run_git_raw(&backup, &["push", "-u", "origin", "HEAD"], extra_env)?;
    if !out.status.success() {
        return Err(command_failure(&["push", "-u", "origin", "HEAD"], &out));
    }
    Ok(format_git_output(&out, "Pushed to origin"))
}

fn pull_with_env(data_root: &Path, extra_env: &[(&str, &OsStr)]) -> AppResult<String> {
    ensure_git_available(extra_env)?;
    let backup = paths::backup_dir(data_root);
    if !is_repo_initialized(&backup) {
        return Err(AppError::Git("backup repository is not initialized".into()));
    }
    if get_remote_url(&backup, extra_env)?.is_none() {
        return Err(AppError::Git("no remote `origin` configured".into()));
    }

    let branch = current_branch(&backup, extra_env)?;
    if !has_head_commit(&backup, extra_env) {
        let target_branch =
            detect_remote_default_branch(&backup, extra_env)?.unwrap_or_else(|| branch.clone());
        let fetch_args = ["fetch", "origin", target_branch.as_str()];
        let fetch_out = run_git_raw(&backup, &fetch_args, extra_env)?;
        if !fetch_out.status.success() {
            return Err(command_failure(&fetch_args, &fetch_out));
        }
        if target_branch != branch {
            let target_ref = format!("refs/heads/{target_branch}");
            run_git(&backup, &["symbolic-ref", "HEAD", &target_ref], extra_env)?;
        }
        let merge_args = ["merge", "--ff-only", "FETCH_HEAD"];
        let merge_out = run_git_raw(&backup, &merge_args, extra_env)?;
        if !merge_out.status.success() {
            return Err(command_failure(&merge_args, &merge_out));
        }
        return Ok(format_git_output(&merge_out, "Pulled from origin"));
    }

    let args = ["pull", "--ff-only", "origin", branch.as_str()];
    let out = run_git_raw(&backup, &args, extra_env)?;
    if !out.status.success() {
        return Err(command_failure(&args, &out));
    }
    Ok(format_git_output(&out, "Pulled from origin"))
}

fn restore_items_with_env(
    data_root: &Path,
    docs: &[DocRef],
    sha: &str,
    selected: &[RestoreSelection],
    extra_env: &[(&str, &OsStr)],
) -> AppResult<Vec<RestoreItemResult>> {
    ensure_git_available(extra_env)?;
    let backup = paths::backup_dir(data_root);
    if !is_repo_initialized(&backup) {
        return Err(AppError::Git("backup repository is not initialized".into()));
    }
    let resolved_sha = resolve_commit_sha(&backup, sha, extra_env)?;
    let commit_paths = list_commit_paths(&backup, &resolved_sha, extra_env)?;
    let manifest = read_manifest_optional(&backup, &resolved_sha, &commit_paths, extra_env);

    let agent_docs: BTreeMap<&str, &DocRef> = docs
        .iter()
        .filter(|d| d.kind == DocKind::Agent)
        .map(|d| (d.id.as_str(), d))
        .collect();

    let ctx = RestoreContext {
        data_root,
        backup: &backup,
        sha: &resolved_sha,
        commit_paths: &commit_paths,
        manifest: manifest.as_ref(),
        agent_docs: &agent_docs,
        extra_env,
    };

    let mut results = Vec::with_capacity(selected.len());
    for sel in selected {
        let result = match sel.kind {
            SnapshotItemKind::Agent => restore_single_agent(&ctx, &sel.id),
            SnapshotItemKind::Template => restore_single_template(&ctx, &sel.id),
        };
        results.push(result);
    }

    Ok(results)
}

fn delete_snapshot_with_env(
    data_root: &Path,
    sha: &str,
    extra_env: &[(&str, &OsStr)],
) -> AppResult<()> {
    ensure_git_available(extra_env)?;
    let backup = paths::backup_dir(data_root);
    if !is_repo_initialized(&backup) {
        return Err(AppError::Git("backup repository is not initialized".into()));
    }
    if !has_head_commit(&backup, extra_env) {
        return Err(AppError::Git("no snapshots to delete".into()));
    }

    let branch = current_branch(&backup, extra_env)?;
    let target_sha = resolve_commit_sha(&backup, sha, extra_env)?;
    let rev_list = run_git(&backup, &["rev-list", "--first-parent", "HEAD"], extra_env)?;
    let mut chain: Vec<String> = rev_list
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .map(str::to_string)
        .collect();
    // Order oldest -> newest.
    chain.reverse();

    let Some(idx) = chain.iter().position(|c| c == &target_sha) else {
        return Err(AppError::Git(format!(
            "snapshot `{target_sha}` is not on branch `{branch}`"
        )));
    };
    let old_head = chain
        .last()
        .cloned()
        .ok_or_else(|| AppError::Git("no snapshots to delete".into()))?;
    let branch_ref = format!("refs/heads/{branch}");

    if chain.len() == 1 {
        // Sole snapshot: return repository to clean unborn state while preserving `.git` (and remotes).
        run_git(
            &backup,
            &["update-ref", "-d", &branch_ref, &old_head],
            extra_env,
        )?;
        run_git(&backup, &["read-tree", "--empty"], extra_env)?;
        for entry in std::fs::read_dir(&backup)? {
            let entry = entry?;
            if entry.file_name() == OsStr::new(".git") {
                continue;
            }
            let path = entry.path();
            if path.is_dir() {
                std::fs::remove_dir_all(path)?;
            } else {
                std::fs::remove_file(path)?;
            }
        }
        tracing::info!(sha = %target_sha, branch = %branch, "deleted sole git snapshot");
        return Ok(());
    }

    if idx == chain.len() - 1 {
        let parent_sha = &chain[idx - 1];
        run_git(&backup, &["reset", "--hard", parent_sha], extra_env)?;
        tracing::info!(sha = %target_sha, new_head = %parent_sha, "deleted HEAD git snapshot");
        return Ok(());
    }

    // Middle or root snapshot: replay descendant snapshot trees verbatim via `git commit-tree`
    // so every surviving snapshot retains its exact files, timestamps, and messages without conflicts.
    let mut new_parent: Option<String> = (idx > 0).then(|| chain[idx - 1].clone());
    for orig_sha in &chain[(idx + 1)..] {
        let meta = read_commit_metadata(&backup, orig_sha, extra_env)?;
        let replayed = commit_tree_with_metadata(&backup, &meta, new_parent.as_deref(), extra_env)?;
        new_parent = Some(replayed);
    }

    let final_head =
        new_parent.ok_or_else(|| AppError::Git("failed to rebuild snapshot history".into()))?;
    run_git(
        &backup,
        &["update-ref", &branch_ref, &final_head, &old_head],
        extra_env,
    )?;
    run_git(&backup, &["reset", "--hard", "HEAD"], extra_env)?;
    tracing::info!(sha = %target_sha, new_head = %final_head, "deleted historical git snapshot");
    Ok(())
}

struct CommitMetadata {
    tree: String,
    author_name: String,
    author_email: String,
    author_date: String,
    committer_name: String,
    committer_email: String,
    committer_date: String,
    message: String,
}

fn read_commit_metadata(
    backup: &Path,
    sha: &str,
    extra_env: &[(&str, &OsStr)],
) -> AppResult<CommitMetadata> {
    let raw = run_git(
        backup,
        &[
            "show",
            "-s",
            "--format=%T%x1f%an%x1f%ae%x1f%aI%x1f%cn%x1f%ce%x1f%cI%x1f%B",
            sha,
        ],
        extra_env,
    )?;
    let mut fields = raw.splitn(8, LOG_FIELD_SEP);
    let (
        Some(tree),
        Some(author_name),
        Some(author_email),
        Some(author_date),
        Some(committer_name),
        Some(committer_email),
        Some(committer_date),
        Some(message),
    ) = (
        fields.next(),
        fields.next(),
        fields.next(),
        fields.next(),
        fields.next(),
        fields.next(),
        fields.next(),
        fields.next(),
    )
    else {
        return Err(AppError::Git(format!(
            "failed to parse commit metadata for `{sha}`"
        )));
    };
    Ok(CommitMetadata {
        tree: tree.trim().to_string(),
        author_name: author_name.to_string(),
        author_email: author_email.to_string(),
        author_date: author_date.to_string(),
        committer_name: committer_name.to_string(),
        committer_email: committer_email.to_string(),
        committer_date: committer_date.to_string(),
        message: message.strip_suffix('\n').unwrap_or(message).to_string(),
    })
}

fn commit_tree_with_metadata(
    backup: &Path,
    meta: &CommitMetadata,
    parent: Option<&str>,
    extra_env: &[(&str, &OsStr)],
) -> AppResult<String> {
    let mut args: Vec<&str> = vec!["commit-tree", &meta.tree];
    if let Some(p) = parent {
        args.push("-p");
        args.push(p);
    }
    args.push("-F");
    args.push("-");

    let mut env_pairs: Vec<(&str, &OsStr)> = Vec::with_capacity(extra_env.len() + 6);
    env_pairs.extend_from_slice(extra_env);
    env_pairs.push(("GIT_AUTHOR_NAME", OsStr::new(&meta.author_name)));
    env_pairs.push(("GIT_AUTHOR_EMAIL", OsStr::new(&meta.author_email)));
    env_pairs.push(("GIT_AUTHOR_DATE", OsStr::new(&meta.author_date)));
    env_pairs.push(("GIT_COMMITTER_NAME", OsStr::new(&meta.committer_name)));
    env_pairs.push(("GIT_COMMITTER_EMAIL", OsStr::new(&meta.committer_email)));
    env_pairs.push(("GIT_COMMITTER_DATE", OsStr::new(&meta.committer_date)));

    let out = run_git_with_stdin(backup, &args, &env_pairs, meta.message.as_bytes())?;
    if !out.status.success() {
        return Err(command_failure(&args, &out));
    }
    let sha = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if sha.is_empty() {
        return Err(AppError::Git("git commit-tree returned empty SHA".into()));
    }
    Ok(sha)
}

struct RestoreContext<'a> {
    data_root: &'a Path,
    backup: &'a Path,
    sha: &'a str,
    commit_paths: &'a BTreeSet<String>,
    manifest: Option<&'a SnapshotManifest>,
    agent_docs: &'a BTreeMap<&'a str, &'a DocRef>,
    extra_env: &'a [(&'a str, &'a OsStr)],
}

fn restore_single_agent(ctx: &RestoreContext<'_>, id: &str) -> RestoreItemResult {
    let fallback_name = ctx
        .agent_docs
        .get(id)
        .map(|d| d.display_name.clone())
        .or_else(|| {
            ctx.manifest.and_then(|m| {
                m.agents
                    .iter()
                    .find(|a| a.id == id)
                    .map(|a| a.display_name.clone())
            })
        })
        .unwrap_or_else(|| id.to_string());

    let outcome = (|| -> AppResult<String> {
        validate_item_id(id)?;
        let rel = agent_snapshot_rel_path(id);
        if !ctx.commit_paths.contains(&rel) {
            return Err(AppError::Git(format!(
                "agent `{id}` not found in snapshot `{}`",
                ctx.sha
            )));
        }
        let raw = git_show_text(ctx.backup, ctx.sha, &rel, ctx.extra_env)?;
        let snapshot: AgentSnapshot = serde_json::from_str(&raw)?;
        let id_matches =
            snapshot.agent_id == id || (id == "deepseek-web" && snapshot.agent_id == "deepseek");
        if !id_matches {
            return Err(AppError::Message(format!(
                "agent snapshot id `{}` does not match `{id}`",
                snapshot.agent_id
            )));
        }
        let adapter = match ctx.agent_docs.get(id) {
            Some(doc) => sync::resolve_doc(ctx.data_root, doc)?,
            None => adapters::resolve_agent_by_id(id, None)?,
        };
        let display_name = adapter.display_name().to_string();
        adapter.replace_all_entries(&snapshot.entries)?;
        Ok(display_name)
    })();

    match outcome {
        Ok(display_name) => RestoreItemResult {
            kind: SnapshotItemKind::Agent,
            id: id.to_string(),
            display_name,
            ok: true,
            message: None,
        },
        Err(err) => RestoreItemResult {
            kind: SnapshotItemKind::Agent,
            id: id.to_string(),
            display_name: fallback_name,
            ok: false,
            message: Some(err.to_string()),
        },
    }
}

fn restore_single_template(ctx: &RestoreContext<'_>, id: &str) -> RestoreItemResult {
    let fallback_name = ctx
        .manifest
        .and_then(|m| {
            m.templates
                .iter()
                .find(|t| t.id == id)
                .map(|t| t.display_name.clone())
        })
        .unwrap_or_else(|| id.to_string());

    let outcome = (|| -> AppResult<String> {
        validate_item_id(id)?;
        let meta_rel = template_meta_rel_path(id);
        if !ctx.commit_paths.contains(&meta_rel) {
            return Err(AppError::Git(format!(
                "template `{id}` not found in snapshot `{}`",
                ctx.sha
            )));
        }
        let meta_raw = git_show_text(ctx.backup, ctx.sha, &meta_rel, ctx.extra_env)?;
        let meta: TemplateMeta = serde_json::from_str(&meta_raw)?;
        validate_item_id(&meta.id)?;
        if meta.id != id {
            return Err(AppError::Message(format!(
                "template snapshot meta id `{}` does not match `{id}`",
                meta.id
            )));
        }
        let meta_canonical = canonical_json(&meta)?;

        let mcp_rel = template_mcp_rel_path(id);
        let mcp_canonical = if ctx.commit_paths.contains(&mcp_rel) {
            let mcp_raw = git_show_text(ctx.backup, ctx.sha, &mcp_rel, ctx.extra_env)?;
            let parsed: Value = adapters::jsonc::parse_value(&mcp_raw)?;
            Some(canonical_json(&parsed)?)
        } else {
            None
        };

        let tpl_dir = ctx.data_root.join("templates").join(id);
        std::fs::create_dir_all(&tpl_dir)?;
        let mcp_path = tpl_dir.join("mcp.json");
        match mcp_canonical {
            Some(mcp) => adapters::atomic_write_bytes(&mcp_path, mcp.as_bytes())?,
            None if mcp_path.exists() => std::fs::remove_file(&mcp_path)?,
            None => {}
        }
        adapters::atomic_write_bytes(&tpl_dir.join("meta.json"), meta_canonical.as_bytes())?;
        Ok(meta.display_name)
    })();

    match outcome {
        Ok(display_name) => RestoreItemResult {
            kind: SnapshotItemKind::Template,
            id: id.to_string(),
            display_name,
            ok: true,
            message: None,
        },
        Err(err) => RestoreItemResult {
            kind: SnapshotItemKind::Template,
            id: id.to_string(),
            display_name: fallback_name,
            ok: false,
            message: Some(err.to_string()),
        },
    }
}

fn collect_live_state(data_root: &Path, docs: &[DocRef]) -> AppResult<SnapshotState> {
    let mut state = SnapshotState::default();

    for doc in docs {
        if doc.kind != DocKind::Agent || !doc.present {
            continue;
        }
        validate_item_id(&doc.id)?;
        let adapter = sync::resolve_doc(data_root, doc)?;
        let mut entries = match adapter.list_entries() {
            Ok(entries) => entries,
            Err(err) if err.is_not_found() => continue,
            Err(err) => return Err(err),
        };
        entries.sort_by(|a, b| a.name.cmp(&b.name));
        let entry_count = entries.len();
        let snapshot = AgentSnapshot {
            agent_id: doc.id.clone(),
            format_id: doc.format_id.clone(),
            entries,
        };
        let snapshot_json = canonical_json(&snapshot)?;
        state.agents.insert(
            doc.id.clone(),
            AgentState {
                display_name: doc.display_name.clone(),
                format_id: doc.format_id.clone(),
                entry_count,
                snapshot_json,
            },
        );
    }

    for meta in template_store::list_templates(data_root)? {
        validate_item_id(&meta.id)?;
        let meta_json = canonical_json(&meta)?;
        let mcp_path = template_store::template_mcp_path(data_root, &meta.id)?;
        let mcp_json = match std::fs::read_to_string(&mcp_path) {
            Ok(raw) => {
                let value: Value = adapters::jsonc::parse_value(&raw)?;
                Some(canonical_json(&value)?)
            }
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => None,
            Err(err) => return Err(AppError::Io(err)),
        };
        state.templates.insert(
            meta.id.clone(),
            TemplateState {
                display_name: meta.display_name,
                meta_json,
                mcp_json,
            },
        );
    }

    Ok(state)
}

fn collect_live_state_lenient(data_root: &Path, docs: &[DocRef]) -> AppResult<SnapshotState> {
    let mut state = SnapshotState::default();

    for doc in docs {
        if doc.kind != DocKind::Agent || !doc.present {
            continue;
        }
        if let Err(err) = validate_item_id(&doc.id) {
            state.unreadable.insert(
                (SnapshotItemKind::Agent, doc.id.clone()),
                (doc.display_name.clone(), err.to_string()),
            );
            continue;
        }
        let adapter = match sync::resolve_doc(data_root, doc) {
            Ok(adapter) => adapter,
            Err(err) => {
                state.unreadable.insert(
                    (SnapshotItemKind::Agent, doc.id.clone()),
                    (doc.display_name.clone(), err.to_string()),
                );
                continue;
            }
        };
        let mut entries = match adapter.list_entries() {
            Ok(entries) => entries,
            Err(err) if err.is_not_found() => continue,
            Err(err) => {
                state.unreadable.insert(
                    (SnapshotItemKind::Agent, doc.id.clone()),
                    (doc.display_name.clone(), err.to_string()),
                );
                continue;
            }
        };
        entries.sort_by(|a, b| a.name.cmp(&b.name));
        let entry_count = entries.len();
        let snapshot = AgentSnapshot {
            agent_id: doc.id.clone(),
            format_id: doc.format_id.clone(),
            entries,
        };
        let snapshot_json = canonical_json(&snapshot)?;
        state.agents.insert(
            doc.id.clone(),
            AgentState {
                display_name: doc.display_name.clone(),
                format_id: doc.format_id.clone(),
                entry_count,
                snapshot_json,
            },
        );
    }

    for meta in template_store::list_templates(data_root)? {
        if let Err(err) = validate_item_id(&meta.id) {
            state.unreadable.insert(
                (SnapshotItemKind::Template, meta.id.clone()),
                (meta.display_name.clone(), err.to_string()),
            );
            continue;
        }
        let meta_json = canonical_json(&meta)?;
        let mcp_path = template_store::template_mcp_path(data_root, &meta.id)?;
        let mcp_json = match std::fs::read_to_string(&mcp_path) {
            Ok(raw) => match adapters::jsonc::parse_value(&raw) {
                Ok(value) => Some(canonical_json(&value)?),
                Err(err) => {
                    state.unreadable.insert(
                        (SnapshotItemKind::Template, meta.id.clone()),
                        (meta.display_name.clone(), err.to_string()),
                    );
                    continue;
                }
            },
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => None,
            Err(err) => {
                state.unreadable.insert(
                    (SnapshotItemKind::Template, meta.id.clone()),
                    (meta.display_name.clone(), err.to_string()),
                );
                continue;
            }
        };
        state.templates.insert(
            meta.id.clone(),
            TemplateState {
                display_name: meta.display_name,
                meta_json,
                mcp_json,
            },
        );
    }

    Ok(state)
}

fn read_snapshot_state(
    backup: &Path,
    sha: &str,
    extra_env: &[(&str, &OsStr)],
) -> AppResult<SnapshotState> {
    let paths = list_commit_paths(backup, sha, extra_env)?;
    let manifest = read_manifest_optional(backup, sha, &paths, extra_env);
    let mut state = SnapshotState::default();

    for path in &paths {
        if let Some(id) = path
            .strip_prefix("agents/")
            .and_then(|rest| rest.strip_suffix("/mcp.snapshot.json"))
            && !id.contains('/')
        {
            let raw = git_show_text(backup, sha, path, extra_env)?;
            let mut snapshot: AgentSnapshot = serde_json::from_str(&raw)?;
            snapshot.entries.sort_by(|a, b| a.name.cmp(&b.name));
            let display_name = manifest
                .as_ref()
                .and_then(|m| {
                    m.agents
                        .iter()
                        .find(|a| a.id == id)
                        .map(|a| a.display_name.clone())
                })
                .unwrap_or_else(|| id.to_string());
            let entry_count = snapshot.entries.len();
            let snapshot_json = canonical_json(&snapshot)?;
            state.agents.insert(
                id.to_string(),
                AgentState {
                    display_name,
                    format_id: snapshot.format_id,
                    entry_count,
                    snapshot_json,
                },
            );
        } else if let Some(id) = path
            .strip_prefix("templates/")
            .and_then(|rest| rest.strip_suffix("/meta.json"))
            && !id.contains('/')
        {
            let meta_raw = git_show_text(backup, sha, path, extra_env)?;
            let meta: TemplateMeta = serde_json::from_str(&meta_raw)?;
            let meta_json = canonical_json(&meta)?;
            let mcp_rel = template_mcp_rel_path(id);
            let mcp_json = if paths.contains(&mcp_rel) {
                let mcp_raw = git_show_text(backup, sha, &mcp_rel, extra_env)?;
                let value: Value = adapters::jsonc::parse_value(&mcp_raw)?;
                Some(canonical_json(&value)?)
            } else {
                None
            };
            state.templates.insert(
                id.to_string(),
                TemplateState {
                    display_name: meta.display_name,
                    meta_json,
                    mcp_json,
                },
            );
        }
    }

    Ok(state)
}

fn diff_states(base: &SnapshotState, live: &SnapshotState) -> Vec<SnapshotChange> {
    let mut changes = Vec::new();

    let agent_ids: BTreeSet<&str> = base
        .agents
        .keys()
        .chain(live.agents.keys())
        .map(String::as_str)
        .chain(
            live.unreadable
                .keys()
                .filter(|(kind, _)| *kind == SnapshotItemKind::Agent)
                .map(|(_, id)| id.as_str()),
        )
        .collect();
    for id in agent_ids {
        if let Some((display_name, err)) = live
            .unreadable
            .get(&(SnapshotItemKind::Agent, id.to_string()))
        {
            let change = if base.agents.contains_key(id) {
                SnapshotChangeKind::Modified
            } else {
                SnapshotChangeKind::Added
            };
            changes.push(SnapshotChange {
                kind: SnapshotItemKind::Agent,
                id: id.to_string(),
                display_name: display_name.clone(),
                change,
                detail: Some(format!("unreadable: {err}")),
            });
            continue;
        }
        match (base.agents.get(id), live.agents.get(id)) {
            (None, Some(l)) => changes.push(SnapshotChange {
                kind: SnapshotItemKind::Agent,
                id: id.to_string(),
                display_name: l.display_name.clone(),
                change: SnapshotChangeKind::Added,
                detail: Some(format!("{} server(s)", l.entry_count)),
            }),
            (Some(b), None) => changes.push(SnapshotChange {
                kind: SnapshotItemKind::Agent,
                id: id.to_string(),
                display_name: b.display_name.clone(),
                change: SnapshotChangeKind::Deleted,
                detail: Some(format!("{} server(s)", b.entry_count)),
            }),
            (Some(b), Some(l)) if b.snapshot_json == l.snapshot_json => {
                changes.push(SnapshotChange {
                    kind: SnapshotItemKind::Agent,
                    id: id.to_string(),
                    display_name: l.display_name.clone(),
                    change: SnapshotChangeKind::Unchanged,
                    detail: None,
                });
            }
            (Some(b), Some(l)) => {
                let detail = if b.entry_count != l.entry_count {
                    format!("{} -> {} server(s)", b.entry_count, l.entry_count)
                } else {
                    "entries changed".to_string()
                };
                changes.push(SnapshotChange {
                    kind: SnapshotItemKind::Agent,
                    id: id.to_string(),
                    display_name: l.display_name.clone(),
                    change: SnapshotChangeKind::Modified,
                    detail: Some(detail),
                });
            }
            (None, None) => {}
        }
    }

    let template_ids: BTreeSet<&str> = base
        .templates
        .keys()
        .chain(live.templates.keys())
        .map(String::as_str)
        .chain(
            live.unreadable
                .keys()
                .filter(|(kind, _)| *kind == SnapshotItemKind::Template)
                .map(|(_, id)| id.as_str()),
        )
        .collect();
    for id in template_ids {
        if let Some((display_name, err)) = live
            .unreadable
            .get(&(SnapshotItemKind::Template, id.to_string()))
        {
            let change = if base.templates.contains_key(id) {
                SnapshotChangeKind::Modified
            } else {
                SnapshotChangeKind::Added
            };
            changes.push(SnapshotChange {
                kind: SnapshotItemKind::Template,
                id: id.to_string(),
                display_name: display_name.clone(),
                change,
                detail: Some(format!("unreadable: {err}")),
            });
            continue;
        }
        match (base.templates.get(id), live.templates.get(id)) {
            (None, Some(l)) => changes.push(SnapshotChange {
                kind: SnapshotItemKind::Template,
                id: id.to_string(),
                display_name: l.display_name.clone(),
                change: SnapshotChangeKind::Added,
                detail: Some("new template".into()),
            }),
            (Some(b), None) => changes.push(SnapshotChange {
                kind: SnapshotItemKind::Template,
                id: id.to_string(),
                display_name: b.display_name.clone(),
                change: SnapshotChangeKind::Deleted,
                detail: Some("template removed".into()),
            }),
            (Some(b), Some(l)) => {
                let meta_changed = b.meta_json != l.meta_json;
                let mcp_changed = b.mcp_json != l.mcp_json;
                if !meta_changed && !mcp_changed {
                    changes.push(SnapshotChange {
                        kind: SnapshotItemKind::Template,
                        id: id.to_string(),
                        display_name: l.display_name.clone(),
                        change: SnapshotChangeKind::Unchanged,
                        detail: None,
                    });
                } else {
                    let detail = match (meta_changed, mcp_changed) {
                        (true, true) => "meta.json and mcp.json changed",
                        (true, false) => "meta.json changed",
                        (false, true) => "mcp.json changed",
                        (false, false) => unreachable!(),
                    };
                    changes.push(SnapshotChange {
                        kind: SnapshotItemKind::Template,
                        id: id.to_string(),
                        display_name: l.display_name.clone(),
                        change: SnapshotChangeKind::Modified,
                        detail: Some(detail.into()),
                    });
                }
            }
            (None, None) => {}
        }
    }

    changes
}

fn write_snapshot_tree(
    backup: &Path,
    manifest: &SnapshotManifest,
    live: &SnapshotState,
) -> AppResult<()> {
    let manifest_json = canonical_json(manifest)?;
    adapters::atomic_write_bytes(&backup.join(MANIFEST_PATH), manifest_json.as_bytes())?;

    let agents_dir = backup.join("agents");
    std::fs::create_dir_all(&agents_dir)?;
    for (id, state) in &live.agents {
        adapters::atomic_write_bytes(
            &agents_dir.join(id).join("mcp.snapshot.json"),
            state.snapshot_json.as_bytes(),
        )?;
    }
    prune_stale_subdirs(&agents_dir, &live.agents)?;

    let templates_dir = backup.join("templates");
    std::fs::create_dir_all(&templates_dir)?;
    for (id, state) in &live.templates {
        let dir = templates_dir.join(id);
        std::fs::create_dir_all(&dir)?;
        adapters::atomic_write_bytes(&dir.join("meta.json"), state.meta_json.as_bytes())?;
        let mcp_path = dir.join("mcp.json");
        match &state.mcp_json {
            Some(mcp_json) => adapters::atomic_write_bytes(&mcp_path, mcp_json.as_bytes())?,
            None if mcp_path.exists() => std::fs::remove_file(&mcp_path)?,
            None => {}
        }
    }
    prune_stale_subdirs(&templates_dir, &live.templates)?;

    Ok(())
}

fn prune_stale_subdirs<T>(parent: &Path, keep: &BTreeMap<String, T>) -> AppResult<()> {
    if !parent.is_dir() {
        return Ok(());
    }
    for entry in std::fs::read_dir(parent)? {
        let entry = entry?;
        let name = entry.file_name().to_string_lossy().into_owned();
        if !keep.contains_key(&name) {
            let path = entry.path();
            if path.is_dir() {
                std::fs::remove_dir_all(path)?;
            } else {
                std::fs::remove_file(path)?;
            }
        }
    }
    Ok(())
}

fn list_snapshots_in_repo(
    backup: &Path,
    limit: usize,
    extra_env: &[(&str, &OsStr)],
) -> AppResult<Vec<SnapshotCommit>> {
    if !has_head_commit(backup, extra_env) {
        return Ok(Vec::new());
    }
    let limit_arg = limit.to_string();
    let stdout = run_git(backup, &["log", "-n", &limit_arg, LOG_FORMAT], extra_env)?;
    let mut commits = Vec::new();
    for record in stdout.split(LOG_RECORD_SEP) {
        let record = record.trim();
        if record.is_empty() {
            continue;
        }
        let mut fields = record.splitn(4, LOG_FIELD_SEP);
        let (Some(sha), Some(short_sha), Some(timestamp), Some(message)) =
            (fields.next(), fields.next(), fields.next(), fields.next())
        else {
            continue;
        };
        let item_count = manifest_item_count(backup, sha, extra_env);
        commits.push(SnapshotCommit {
            sha: sha.to_string(),
            short_sha: short_sha.to_string(),
            timestamp: timestamp.to_string(),
            message: message.to_string(),
            item_count,
        });
    }
    Ok(commits)
}

fn manifest_item_count(backup: &Path, sha: &str, extra_env: &[(&str, &OsStr)]) -> usize {
    let Ok(raw) = git_show_text(backup, sha, MANIFEST_PATH, extra_env) else {
        return 0;
    };
    let Ok(manifest) = serde_json::from_str::<SnapshotManifest>(&raw) else {
        return 0;
    };
    manifest.agents.len() + manifest.templates.len()
}

fn read_manifest_optional(
    backup: &Path,
    sha: &str,
    commit_paths: &BTreeSet<String>,
    extra_env: &[(&str, &OsStr)],
) -> Option<SnapshotManifest> {
    if !commit_paths.contains(MANIFEST_PATH) {
        return None;
    }
    let raw = git_show_text(backup, sha, MANIFEST_PATH, extra_env).ok()?;
    serde_json::from_str(&raw).ok()
}

fn list_commit_paths(
    backup: &Path,
    sha: &str,
    extra_env: &[(&str, &OsStr)],
) -> AppResult<BTreeSet<String>> {
    let out = run_git(
        backup,
        &[
            "-c",
            "core.quotepath=false",
            "ls-tree",
            "-r",
            "--name-only",
            sha,
        ],
        extra_env,
    )?;
    Ok(out
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .map(str::to_string)
        .collect())
}

fn git_show_text(
    backup: &Path,
    sha: &str,
    rel_path: &str,
    extra_env: &[(&str, &OsStr)],
) -> AppResult<String> {
    let spec = format!("{sha}:{rel_path}");
    run_git(backup, &["show", &spec], extra_env)
}

fn canonical_json<T: Serialize>(value: &T) -> AppResult<String> {
    let mut json = serde_json::to_string_pretty(value)?;
    json.push('\n');
    Ok(json)
}

fn agent_snapshot_rel_path(id: &str) -> String {
    format!("agents/{id}/mcp.snapshot.json")
}

fn template_meta_rel_path(id: &str) -> String {
    format!("templates/{id}/meta.json")
}

fn template_mcp_rel_path(id: &str) -> String {
    format!("templates/{id}/mcp.json")
}

fn is_repo_initialized(backup: &Path) -> bool {
    backup.join(".git").exists()
}

fn ensure_repo_initialized(backup: &Path, extra_env: &[(&str, &OsStr)]) -> AppResult<()> {
    std::fs::create_dir_all(backup)?;
    if !is_repo_initialized(backup) {
        run_git(backup, &["init", "-b", "main"], extra_env)?;
    }
    run_git(
        backup,
        &["config", "--local", "core.autocrlf", "false"],
        extra_env,
    )?;
    run_git(
        backup,
        &["config", "--local", "core.quotepath", "false"],
        extra_env,
    )?;
    Ok(())
}

fn ensure_local_author(backup: &Path, extra_env: &[(&str, &OsStr)]) -> AppResult<()> {
    if !git_config_is_set(backup, "user.name", extra_env)? {
        run_git(
            backup,
            &["config", "--local", "user.name", DEFAULT_AUTHOR_NAME],
            extra_env,
        )?;
    }
    if !git_config_is_set(backup, "user.email", extra_env)? {
        run_git(
            backup,
            &["config", "--local", "user.email", DEFAULT_AUTHOR_EMAIL],
            extra_env,
        )?;
    }
    Ok(())
}

fn git_config_is_set(backup: &Path, key: &str, extra_env: &[(&str, &OsStr)]) -> AppResult<bool> {
    let out = run_git_raw(backup, &["config", "--get", key], extra_env)?;
    if out.status.success() {
        return Ok(!String::from_utf8_lossy(&out.stdout).trim().is_empty());
    }
    if out.status.code() == Some(1) {
        return Ok(false);
    }
    Err(command_failure(&["config", "--get", key], &out))
}

fn get_remote_url(backup: &Path, extra_env: &[(&str, &OsStr)]) -> AppResult<Option<String>> {
    let out = run_git_raw(backup, &["remote", "get-url", "origin"], extra_env)?;
    if !out.status.success() {
        return Ok(None);
    }
    let url = String::from_utf8_lossy(&out.stdout).trim().to_string();
    Ok((!url.is_empty()).then_some(url))
}

fn has_head_commit(backup: &Path, extra_env: &[(&str, &OsStr)]) -> bool {
    run_git_raw(backup, &["rev-parse", "--verify", "HEAD"], extra_env)
        .is_ok_and(|out| out.status.success())
}

fn resolve_commit_sha(backup: &Path, sha: &str, extra_env: &[(&str, &OsStr)]) -> AppResult<String> {
    let trimmed = sha.trim();
    if trimmed.is_empty()
        || trimmed.starts_with('-')
        || trimmed.contains(':')
        || trimmed.chars().any(|c| c.is_whitespace() || c.is_control())
    {
        return Err(AppError::Git(format!("invalid commit revision `{sha}`")));
    }
    let spec = format!("{trimmed}^{{commit}}");
    Ok(
        run_git(backup, &["rev-parse", "--verify", &spec], extra_env)?
            .trim()
            .to_string(),
    )
}

fn current_branch(backup: &Path, extra_env: &[(&str, &OsStr)]) -> AppResult<String> {
    let out = run_git_raw(backup, &["symbolic-ref", "--short", "HEAD"], extra_env)?;
    if !out.status.success() {
        return Err(AppError::Git("HEAD is detached".into()));
    }
    let branch = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if branch.is_empty() {
        return Err(AppError::Git("could not determine current branch".into()));
    }
    Ok(branch)
}

fn detect_remote_default_branch(
    backup: &Path,
    extra_env: &[(&str, &OsStr)],
) -> AppResult<Option<String>> {
    let args = ["ls-remote", "--symref", "origin", "HEAD"];
    let out = run_git_raw(backup, &args, extra_env)?;
    if !out.status.success() {
        return Err(command_failure(&args, &out));
    }
    let stdout = String::from_utf8_lossy(&out.stdout);
    for line in stdout.lines() {
        if let Some(rest) = line.strip_prefix("ref: refs/heads/")
            && let Some(branch) = rest.strip_suffix("\tHEAD")
        {
            let branch = branch.trim();
            if !branch.is_empty() && !branch.starts_with('-') {
                return Ok(Some(branch.to_string()));
            }
        }
    }
    Ok(None)
}

fn git_command(cwd: Option<&Path>, args: &[&str], extra_env: &[(&str, &OsStr)]) -> Command {
    let mut cmd = Command::new("git");
    platform::configure_hidden_command(&mut cmd);
    cmd.stdin(Stdio::null());
    cmd.env("GIT_TERMINAL_PROMPT", "0");
    cmd.env("GCM_INTERACTIVE", "never");
    for (k, v) in extra_env {
        cmd.env(k, v);
    }
    if let Some(dir) = cwd {
        cmd.current_dir(dir);
    }
    cmd.args(args);
    cmd
}

fn is_git_available(extra_env: &[(&str, &OsStr)]) -> bool {
    git_command(None, &["--version"], extra_env)
        .output()
        .is_ok_and(|out| out.status.success())
}

fn ensure_git_available(extra_env: &[(&str, &OsStr)]) -> AppResult<()> {
    if is_git_available(extra_env) {
        Ok(())
    } else {
        Err(AppError::Git("git executable not found".into()))
    }
}

fn run_git_raw(repo: &Path, args: &[&str], extra_env: &[(&str, &OsStr)]) -> AppResult<Output> {
    git_command(Some(repo), args, extra_env)
        .output()
        .map_err(|e| AppError::Git(format!("failed to execute git: {e}")))
}

fn run_git_with_stdin(
    repo: &Path,
    args: &[&str],
    extra_env: &[(&str, &OsStr)],
    input: &[u8],
) -> AppResult<Output> {
    use std::io::Write;
    let mut cmd = git_command(Some(repo), args, extra_env);
    cmd.stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = cmd
        .spawn()
        .map_err(|e| AppError::Git(format!("failed to execute git: {e}")))?;
    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(input);
    }
    child
        .wait_with_output()
        .map_err(|e| AppError::Git(format!("failed to wait for git: {e}")))
}

fn run_git(repo: &Path, args: &[&str], extra_env: &[(&str, &OsStr)]) -> AppResult<String> {
    let out = run_git_raw(repo, args, extra_env)?;
    if !out.status.success() {
        return Err(command_failure(args, &out));
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

fn command_failure(args: &[&str], out: &Output) -> AppError {
    let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
    let stdout = String::from_utf8_lossy(&out.stdout).trim().to_string();
    let detail = if !stderr.is_empty() {
        stderr
    } else if !stdout.is_empty() {
        stdout
    } else {
        format!("exit status {}", out.status)
    };
    AppError::Git(format!("git {} failed: {detail}", args.join(" ")))
}

fn format_git_output(out: &Output, fallback: &str) -> String {
    let stdout = String::from_utf8_lossy(&out.stdout).trim().to_string();
    let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
    match (stdout.is_empty(), stderr.is_empty()) {
        (false, true) => stdout,
        (true, false) => stderr,
        (false, false) => format!("{stdout}\n{stderr}"),
        (true, true) => fallback.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use std::ffi::{OsStr, OsString};
    use std::path::{Path, PathBuf};
    use std::process::Command;

    use serde_json::{Value, json};

    use super::*;
    use crate::adapters::AgentAdapter;
    use crate::adapters::claude_code::ClaudeCodeAdapter;
    use crate::adapters::codex::CodexAdapter;
    use crate::domain::DocKind;
    use crate::paths;
    use crate::template_store;

    struct IsolatedGitEnv {
        _dir: tempfile::TempDir,
        global_config: PathBuf,
        home: PathBuf,
    }

    impl IsolatedGitEnv {
        fn empty() -> Self {
            let dir = tempfile::tempdir().unwrap();
            let global_config = dir.path().join("empty.gitconfig");
            std::fs::write(&global_config, "").unwrap();
            let home = dir.path().join("home");
            std::fs::create_dir_all(&home).unwrap();
            Self {
                _dir: dir,
                global_config,
                home,
            }
        }

        fn with_identity(name: &str, email: &str) -> Self {
            let env = Self::empty();
            std::fs::write(
                &env.global_config,
                format!("[user]\n\tname = {name}\n\temail = {email}\n"),
            )
            .unwrap();
            env
        }

        fn pairs(&self) -> Vec<(&'static str, OsString)> {
            vec![
                (
                    "GIT_CONFIG_GLOBAL",
                    self.global_config.as_os_str().to_os_string(),
                ),
                ("GIT_CONFIG_NOSYSTEM", OsString::from("1")),
                ("HOME", self.home.as_os_str().to_os_string()),
                ("XDG_CONFIG_HOME", self.home.as_os_str().to_os_string()),
            ]
        }

        fn refs<'a>(&'a self, pairs: &'a [(&'static str, OsString)]) -> Vec<(&'a str, &'a OsStr)> {
            pairs.iter().map(|(k, v)| (*k, v.as_os_str())).collect()
        }
    }

    fn raw_git(repo: &Path, args: &[&str], extra_env: &[(&str, &OsStr)]) -> String {
        let mut cmd = Command::new("git");
        cmd.current_dir(repo)
            .args(args)
            .env("GIT_TERMINAL_PROMPT", "0");
        for (k, v) in extra_env {
            cmd.env(k, v);
        }
        let out = cmd.output().expect("spawn git");
        assert!(
            out.status.success(),
            "git {:?} failed: {}",
            args,
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    }

    fn agent_doc(id: &str, display_name: &str, path: &Path, format_id: &str) -> DocRef {
        DocRef {
            kind: DocKind::Agent,
            id: id.into(),
            display_name: display_name.into(),
            path: path.display().to_string(),
            format_id: format_id.into(),
            present: path.is_file(),
            entry_count: None,
            shared_file: matches!(id, "claude-code" | "codex"),
        }
    }

    #[test]
    fn snapshot_works_without_global_git_identity_and_ignores_non_mcp_sibling_churn() {
        let env = IsolatedGitEnv::empty();
        let pairs = env.pairs();
        let extra = env.refs(&pairs);

        let data_root = tempfile::tempdir().unwrap();
        let home_dir = tempfile::tempdir().unwrap();
        let claude_path = home_dir.path().join(".claude.json");
        std::fs::write(
            &claude_path,
            include_str!("../tests/fixtures/claude_code.json"),
        )
        .unwrap();

        let docs = vec![agent_doc(
            "claude-code",
            "Claude Code",
            &claude_path,
            "claude-code-json",
        )];

        let commit =
            create_snapshot_with_env(data_root.path(), &docs, "initial snapshot", &extra).unwrap();
        assert_eq!(commit.message, "initial snapshot");
        assert_eq!(commit.item_count, 1);
        assert!(commit.sha.len() >= 7);
        assert_eq!(commit.short_sha, &commit.sha[..commit.short_sha.len()]);

        // Repo-local fallback identity was written without touching global gitconfig.
        let backup = paths::backup_dir(data_root.path());
        assert_eq!(
            raw_git(&backup, &["config", "--local", "user.name"], &extra),
            "MCP Manager"
        );
        assert_eq!(
            raw_git(&backup, &["config", "--local", "user.email"], &extra),
            "local@mcp-manager"
        );
        assert!(
            std::fs::read_to_string(&env.global_config)
                .unwrap()
                .is_empty()
        );

        let status = git_status_with_env(data_root.path(), &docs, &extra).unwrap();
        assert!(status.git_available);
        assert!(status.initialized);
        assert_eq!(status.last_commit.as_ref().unwrap().sha, commit.sha);
        assert!(
            status.pending_changes.is_empty(),
            "{:?}",
            status.pending_changes
        );

        // Mutate unrelated sibling key `projects` in live ~/.claude.json.
        let mut live: Value =
            serde_json::from_str(&std::fs::read_to_string(&claude_path).unwrap()).unwrap();
        live["projects"]["/work/another-repo"] = json!({"hasTrustDialogAccepted": true});
        std::fs::write(&claude_path, serde_json::to_string_pretty(&live).unwrap()).unwrap();

        let after_sibling_churn = git_status_with_env(data_root.path(), &docs, &extra).unwrap();
        assert!(
            after_sibling_churn.pending_changes.is_empty(),
            "non-MCP churn must not trigger pending changes: {:?}",
            after_sibling_churn.pending_changes
        );

        // Mutate an entry inside `mcpServers`.
        live["mcpServers"]["memory"]["command"] = json!("node");
        std::fs::write(&claude_path, serde_json::to_string_pretty(&live).unwrap()).unwrap();

        let after_mcp_change = git_status_with_env(data_root.path(), &docs, &extra).unwrap();
        assert_eq!(after_mcp_change.pending_changes.len(), 1);
        assert_eq!(
            after_mcp_change.pending_changes[0].kind,
            SnapshotItemKind::Agent
        );
        assert_eq!(after_mcp_change.pending_changes[0].id, "claude-code");
        assert_eq!(
            after_mcp_change.pending_changes[0].change,
            SnapshotChangeKind::Modified
        );
    }

    #[test]
    fn snapshot_preserves_existing_global_git_identity_without_writing_local_override() {
        let env = IsolatedGitEnv::with_identity("Real Author", "real@example.com");
        let pairs = env.pairs();
        let extra = env.refs(&pairs);

        let data_root = tempfile::tempdir().unwrap();
        let home_dir = tempfile::tempdir().unwrap();
        let claude_path = home_dir.path().join(".claude.json");
        std::fs::write(&claude_path, r#"{"mcpServers":{"fs":{"command":"npx"}}}"#).unwrap();

        let docs = vec![agent_doc(
            "claude-code",
            "Claude Code",
            &claude_path,
            "claude-code-json",
        )];
        create_snapshot_with_env(data_root.path(), &docs, "with global id", &extra).unwrap();

        let backup = paths::backup_dir(data_root.path());
        assert_eq!(
            raw_git(&backup, &["log", "-n", "1", "--format=%an <%ae>"], &extra),
            "Real Author <real@example.com>"
        );
        let local_name = git_command(
            Some(&backup),
            &["config", "--local", "--get", "user.name"],
            &extra,
        )
        .output()
        .unwrap();
        assert!(
            !local_name.status.success(),
            "should not override existing global user.name"
        );
    }

    #[test]
    fn selective_restore_replaces_only_mcp_section_preserving_siblings_and_toml_comments() {
        let env = IsolatedGitEnv::empty();
        let pairs = env.pairs();
        let extra = env.refs(&pairs);

        let data_root = tempfile::tempdir().unwrap();
        let codex_dir = tempfile::tempdir().unwrap();
        let codex_path = codex_dir.path().join("config.toml");
        std::fs::write(
            &codex_path,
            include_str!("../tests/fixtures/codex_config.toml"),
        )
        .unwrap();

        let tpl = template_store::create_template(data_root.path(), "T1").unwrap();
        let tpl_mcp_path = template_store::template_mcp_path(data_root.path(), &tpl.id).unwrap();
        let original_tpl_mcp = r#"{
  "mcpServers": {
    "memory": {
      "command": "npx",
      "args": ["-y", "@modelcontextprotocol/server-memory"]
    }
  }
}"#;
        std::fs::write(&tpl_mcp_path, original_tpl_mcp).unwrap();

        let docs = vec![agent_doc(
            "codex",
            "OpenAI Codex",
            &codex_path,
            "codex-config-toml",
        )];

        let commit1 =
            create_snapshot_with_env(data_root.path(), &docs, "commit 1", &extra).unwrap();
        assert_eq!(commit1.item_count, 2);

        // Mutate live Codex config.toml: change model, keep comment & [profiles.default], add `extra`.
        let mutated_toml = r#"# user comment
model = "new-model"

[profiles.default]
approval_policy = "on-request"

[mcp_servers.fs]
command = "npx"
args = ["-y", "@modelcontextprotocol/server-filesystem", "."]
startup_timeout_sec = 20

[mcp_servers.fs.env]
FS_MODE = "ro"

[mcp_servers.extra]
command = "uvx"
args = ["extra-server"]
"#;
        std::fs::write(&codex_path, mutated_toml).unwrap();

        // Also mutate & rename template T1, then delete it on disk to test full template restore.
        template_store::rename_template(data_root.path(), &tpl.id, "T1 Changed").unwrap();
        template_store::delete_template(data_root.path(), &tpl.id).unwrap();

        let results = restore_items_with_env(
            data_root.path(),
            &docs,
            &commit1.sha,
            &[
                RestoreSelection {
                    kind: SnapshotItemKind::Agent,
                    id: "codex".into(),
                },
                RestoreSelection {
                    kind: SnapshotItemKind::Template,
                    id: tpl.id.clone(),
                },
            ],
            &extra,
        )
        .unwrap();
        assert_eq!(results.len(), 2);
        assert!(results.iter().all(|r| r.ok), "{results:?}");

        let restored_toml = std::fs::read_to_string(&codex_path).unwrap();
        assert!(restored_toml.contains("# user comment"), "{restored_toml}");
        assert!(
            restored_toml.contains("model = \"new-model\""),
            "{restored_toml}"
        );
        assert!(
            restored_toml.contains("[profiles.default]"),
            "{restored_toml}"
        );
        assert!(!restored_toml.contains("extra-server"), "{restored_toml}");
        let entries = CodexAdapter::with_path(codex_path).list_entries().unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].name, "fs");

        let restored_tpls = template_store::list_templates(data_root.path()).unwrap();
        assert_eq!(restored_tpls.len(), 1);
        assert_eq!(restored_tpls[0].id, tpl.id);
        assert_eq!(restored_tpls[0].display_name, "T1");
        let restored_tpl_mcp: Value =
            serde_json::from_str(&std::fs::read_to_string(&tpl_mcp_path).unwrap()).unwrap();
        assert_eq!(restored_tpl_mcp["mcpServers"]["memory"]["command"], "npx");
    }

    #[test]
    fn restore_refuses_corrupt_live_file_and_creates_skeleton_only_when_missing() {
        let env = IsolatedGitEnv::empty();
        let pairs = env.pairs();
        let extra = env.refs(&pairs);

        let data_root = tempfile::tempdir().unwrap();
        let home_dir = tempfile::tempdir().unwrap();
        let claude_path = home_dir.path().join(".claude.json");
        std::fs::write(
            &claude_path,
            include_str!("../tests/fixtures/claude_code.json"),
        )
        .unwrap();

        let docs = vec![agent_doc(
            "claude-code",
            "Claude Code",
            &claude_path,
            "claude-code-json",
        )];
        let commit1 = create_snapshot_with_env(data_root.path(), &docs, "c1", &extra).unwrap();

        // Corrupt live file must not be wiped or overwritten.
        let corrupt = "{not valid json";
        std::fs::write(&claude_path, corrupt).unwrap();
        let corrupt_res = restore_items_with_env(
            data_root.path(),
            &docs,
            &commit1.sha,
            &[RestoreSelection {
                kind: SnapshotItemKind::Agent,
                id: "claude-code".into(),
            }],
            &extra,
        )
        .unwrap();
        assert_eq!(corrupt_res.len(), 1);
        assert!(!corrupt_res[0].ok);
        assert!(corrupt_res[0].message.is_some());
        assert_eq!(std::fs::read_to_string(&claude_path).unwrap(), corrupt);

        // Missing live file creates skeleton containing only restored mcpServers.
        std::fs::remove_file(&claude_path).unwrap();
        let missing_res = restore_items_with_env(
            data_root.path(),
            &docs,
            &commit1.sha,
            &[RestoreSelection {
                kind: SnapshotItemKind::Agent,
                id: "claude-code".into(),
            }],
            &extra,
        )
        .unwrap();
        assert!(missing_res[0].ok, "{missing_res:?}");
        let entries = ClaudeCodeAdapter::with_path(claude_path)
            .list_entries()
            .unwrap();
        let names: Vec<_> = entries.into_iter().map(|e| e.name).collect();
        assert_eq!(names, vec!["context7", "memory"]);
    }

    #[cfg(windows)]
    #[test]
    fn restore_refuses_unreadable_live_file_without_wiping_siblings() {
        let env = IsolatedGitEnv::empty();
        let pairs = env.pairs();
        let extra = env.refs(&pairs);

        let data_root = tempfile::tempdir().unwrap();
        let home_dir = tempfile::tempdir().unwrap();
        let claude_path = home_dir.path().join(".claude.json");
        let original = include_str!("../tests/fixtures/claude_code.json");
        std::fs::write(&claude_path, original).unwrap();

        let docs = vec![agent_doc(
            "claude-code",
            "Claude Code",
            &claude_path,
            "claude-code-json",
        )];
        let commit1 = create_snapshot_with_env(data_root.path(), &docs, "c1", &extra).unwrap();

        let guard = crate::adapters::test_acl::ReadDenyGuard::acquire(&claude_path);
        let res = restore_items_with_env(
            data_root.path(),
            &docs,
            &commit1.sha,
            &[RestoreSelection {
                kind: SnapshotItemKind::Agent,
                id: "claude-code".into(),
            }],
            &extra,
        )
        .unwrap();
        assert_eq!(res.len(), 1);
        assert!(!res[0].ok, "{res:?}");
        assert!(res[0].message.is_some());
        drop(guard);
        assert_eq!(std::fs::read_to_string(&claude_path).unwrap(), original);
    }

    #[test]
    fn list_snapshots_and_diff_against_live_report_all_change_kinds() {
        let env = IsolatedGitEnv::empty();
        let pairs = env.pairs();
        let extra = env.refs(&pairs);

        let data_root = tempfile::tempdir().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let claude_path = dir.path().join(".claude.json");
        let codex_path = dir.path().join("config.toml");
        std::fs::write(&claude_path, r#"{"mcpServers":{"fs":{"command":"npx"}}}"#).unwrap();
        std::fs::write(&codex_path, "[mcp_servers.alpha]\ncommand = \"uvx\"\n").unwrap();
        let t1 = template_store::create_template(data_root.path(), "T1").unwrap();

        let docs_initial = vec![
            agent_doc(
                "claude-code",
                "Claude Code",
                &claude_path,
                "claude-code-json",
            ),
            agent_doc("codex", "OpenAI Codex", &codex_path, "codex-config-toml"),
        ];

        // Uninitialized repo state.
        let uninit = git_status_with_env(data_root.path(), &docs_initial, &extra).unwrap();
        assert!(uninit.git_available);
        assert!(!uninit.initialized);
        assert!(uninit.last_commit.is_none());
        assert_eq!(uninit.pending_changes.len(), 3);
        assert!(
            uninit
                .pending_changes
                .iter()
                .all(|c| c.change == SnapshotChangeKind::Added)
        );
        assert!(
            list_snapshots_with_env(data_root.path(), 10, &extra)
                .unwrap()
                .is_empty()
        );

        // Initialized repo with zero commits (unborn HEAD).
        let backup = paths::backup_dir(data_root.path());
        std::fs::create_dir_all(&backup).unwrap();
        raw_git(&backup, &["init"], &extra);
        assert!(
            list_snapshots_with_env(data_root.path(), 10, &extra)
                .unwrap()
                .is_empty()
        );

        let c1 =
            create_snapshot_with_env(data_root.path(), &docs_initial, "first", &extra).unwrap();

        // Modify claude-code, delete codex file, add T2, leave T1 unchanged.
        std::fs::write(&claude_path, r#"{"mcpServers":{"fs":{"command":"node"}}}"#).unwrap();
        std::fs::remove_file(&codex_path).unwrap();
        let t2 = template_store::create_template(data_root.path(), "T2").unwrap();

        let docs_after = vec![
            agent_doc(
                "claude-code",
                "Claude Code",
                &claude_path,
                "claude-code-json",
            ),
            agent_doc("codex", "OpenAI Codex", &codex_path, "codex-config-toml"),
        ];

        let diff =
            diff_snapshot_against_live_with_env(data_root.path(), &docs_after, &c1.sha, &extra)
                .unwrap();
        let find = |kind: SnapshotItemKind, id: &str| {
            diff.iter()
                .find(|c| c.kind == kind && c.id == id)
                .unwrap_or_else(|| panic!("missing {kind:?}:{id} in {diff:?}"))
                .change
        };
        assert_eq!(
            find(SnapshotItemKind::Agent, "claude-code"),
            SnapshotChangeKind::Modified
        );
        assert_eq!(
            find(SnapshotItemKind::Agent, "codex"),
            SnapshotChangeKind::Deleted
        );
        assert_eq!(
            find(SnapshotItemKind::Template, &t1.id),
            SnapshotChangeKind::Unchanged
        );
        assert_eq!(
            find(SnapshotItemKind::Template, &t2.id),
            SnapshotChangeKind::Added
        );

        let c2 = create_snapshot_with_env(data_root.path(), &docs_after, "second", &extra).unwrap();
        let all = list_snapshots_with_env(data_root.path(), 10, &extra).unwrap();
        assert_eq!(all.len(), 2);
        assert_eq!(all[0].sha, c2.sha);
        assert_eq!(all[0].message, "second");
        assert_eq!(all[0].item_count, 3);
        assert_eq!(all[1].sha, c1.sha);
        assert_eq!(all[1].item_count, 3);

        let limited = list_snapshots_with_env(data_root.path(), 1, &extra).unwrap();
        assert_eq!(limited.len(), 1);
        assert_eq!(limited[0].sha, c2.sha);
    }

    #[test]
    fn remote_set_push_and_pull_roundtrip_and_rejects_diverged_history() {
        let env = IsolatedGitEnv::empty();
        let pairs = env.pairs();
        let extra = env.refs(&pairs);

        let bare_dir = tempfile::tempdir().unwrap();
        raw_git(bare_dir.path(), &["init", "--bare"], &extra);
        let remote_url = bare_dir.path().to_string_lossy().into_owned();

        let data_a = tempfile::tempdir().unwrap();
        let data_b = tempfile::tempdir().unwrap();
        let fixtures = tempfile::tempdir().unwrap();
        let claude_a = fixtures.path().join("a.claude.json");
        let claude_b = fixtures.path().join("b.claude.json");
        std::fs::write(&claude_a, r#"{"mcpServers":{"s1":{"command":"npx"}}}"#).unwrap();
        std::fs::write(&claude_b, r#"{"mcpServers":{"s2":{"command":"uvx"}}}"#).unwrap();

        let docs_a = vec![agent_doc(
            "claude-code",
            "Claude Code",
            &claude_a,
            "claude-code-json",
        )];
        let docs_b = vec![agent_doc(
            "claude-code",
            "Claude Code",
            &claude_b,
            "claude-code-json",
        )];

        set_remote_with_env(data_a.path(), &remote_url, &extra).unwrap();
        let status_a = git_status_with_env(data_a.path(), &docs_a, &extra).unwrap();
        assert_eq!(status_a.remote_url.as_deref(), Some(remote_url.as_str()));

        let c_a1 = create_snapshot_with_env(data_a.path(), &docs_a, "from A", &extra).unwrap();
        push_with_env(data_a.path(), &extra).unwrap();

        // Repo B pulls initial snapshot from remote.
        set_remote_with_env(data_b.path(), &remote_url, &extra).unwrap();
        pull_with_env(data_b.path(), &extra).unwrap();
        let log_b = list_snapshots_with_env(data_b.path(), 10, &extra).unwrap();
        assert_eq!(log_b.len(), 1);
        assert_eq!(log_b[0].sha, c_a1.sha);

        // Diverge A and B histories: push new commit from A, commit separately on B, pull must fail without clobbering.
        std::fs::write(&claude_a, r#"{"mcpServers":{"s1":{"command":"node"}}}"#).unwrap();
        create_snapshot_with_env(data_a.path(), &docs_a, "A diverged", &extra).unwrap();
        push_with_env(data_a.path(), &extra).unwrap();

        let c_b2 = create_snapshot_with_env(data_b.path(), &docs_b, "B diverged", &extra).unwrap();
        let err = pull_with_env(data_b.path(), &extra).expect_err("diverged pull must fail");
        assert!(matches!(err, AppError::Git(_)), "{err:?}");
        let log_b_after = list_snapshots_with_env(data_b.path(), 10, &extra).unwrap();
        assert_eq!(log_b_after[0].sha, c_b2.sha);

        // Clearing remote removes origin.
        set_remote_with_env(data_a.path(), "   ", &extra).unwrap();
        let status_cleared = git_status_with_env(data_a.path(), &docs_a, &extra).unwrap();
        assert!(status_cleared.remote_url.is_none());
    }

    #[test]
    fn restore_rejects_path_traversal_ids() {
        let env = IsolatedGitEnv::empty();
        let pairs = env.pairs();
        let extra = env.refs(&pairs);

        let data_root = tempfile::tempdir().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let claude_path = dir.path().join(".claude.json");
        std::fs::write(&claude_path, r#"{"mcpServers":{"fs":{"command":"npx"}}}"#).unwrap();
        let docs = vec![agent_doc(
            "claude-code",
            "Claude Code",
            &claude_path,
            "claude-code-json",
        )];
        let c1 = create_snapshot_with_env(data_root.path(), &docs, "c1", &extra).unwrap();

        let res = restore_items_with_env(
            data_root.path(),
            &docs,
            &c1.sha,
            &[RestoreSelection {
                kind: SnapshotItemKind::Template,
                id: "../escape".into(),
            }],
            &extra,
        )
        .unwrap();
        assert_eq!(res.len(), 1);
        assert!(!res[0].ok);
        assert!(res[0].message.is_some());
    }

    #[test]
    fn snapshot_file_entries_are_sorted_deterministically() {
        let env = IsolatedGitEnv::empty();
        let pairs = env.pairs();
        let extra = env.refs(&pairs);

        let data_root = tempfile::tempdir().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let claude_path = dir.path().join(".claude.json");
        std::fs::write(
            &claude_path,
            r#"{"mcpServers":{"zeta":{"command":"z"},"alpha":{"command":"a"}}}"#,
        )
        .unwrap();
        let docs = vec![agent_doc(
            "claude-code",
            "Claude Code",
            &claude_path,
            "claude-code-json",
        )];
        let c1 = create_snapshot_with_env(data_root.path(), &docs, "sorted", &extra).unwrap();

        let backup = paths::backup_dir(data_root.path());
        let raw = raw_git(
            &backup,
            &[
                "show",
                &format!("{}:agents/claude-code/mcp.snapshot.json", c1.sha),
            ],
            &extra,
        );
        let parsed: Value = serde_json::from_str(&raw).unwrap();
        assert_eq!(parsed["agent_id"], "claude-code");
        assert_eq!(parsed["format_id"], "claude-code-json");
        let names: Vec<_> = parsed["entries"]
            .as_array()
            .unwrap()
            .iter()
            .map(|e| e["name"].as_str().unwrap())
            .collect();
        assert_eq!(names, vec!["alpha", "zeta"]);
    }

    #[test]
    fn restore_template_removes_stale_mcp_json_when_snapshot_lacks_it() {
        let env = IsolatedGitEnv::empty();
        let pairs = env.pairs();
        let extra = env.refs(&pairs);

        let data_root = tempfile::tempdir().unwrap();
        let tpl = template_store::create_template(data_root.path(), "Meta Only").unwrap();
        let tpl_mcp_path = template_store::template_mcp_path(data_root.path(), &tpl.id).unwrap();
        std::fs::remove_file(&tpl_mcp_path).unwrap();

        let commit1 =
            create_snapshot_with_env(data_root.path(), &[], "without mcp", &extra).unwrap();
        assert_eq!(commit1.item_count, 1);

        std::fs::write(
            &tpl_mcp_path,
            r#"{"mcpServers":{"stale":{"command":"npx"}}}"#,
        )
        .unwrap();
        let modified = git_status_with_env(data_root.path(), &[], &extra).unwrap();
        assert_eq!(modified.pending_changes.len(), 1);
        assert_eq!(
            modified.pending_changes[0].change,
            SnapshotChangeKind::Modified
        );

        let results = restore_items_with_env(
            data_root.path(),
            &[],
            &commit1.sha,
            &[RestoreSelection {
                kind: SnapshotItemKind::Template,
                id: tpl.id.clone(),
            }],
            &extra,
        )
        .unwrap();
        assert_eq!(results.len(), 1);
        assert!(results[0].ok, "{results:?}");
        assert!(
            !tpl_mcp_path.exists(),
            "stale mcp.json must be removed on restore"
        );

        let after = git_status_with_env(data_root.path(), &[], &extra).unwrap();
        assert!(
            after.pending_changes.is_empty(),
            "expected clean status after restoring meta-only template: {:?}",
            after.pending_changes
        );
    }

    #[test]
    fn fresh_repo_on_main_pulls_from_remote_using_master_default_branch() {
        let env = IsolatedGitEnv::empty();
        let pairs = env.pairs();
        let extra = env.refs(&pairs);

        let bare_dir = tempfile::tempdir().unwrap();
        raw_git(bare_dir.path(), &["init", "--bare", "-b", "master"], &extra);
        let remote_url = bare_dir.path().to_string_lossy().into_owned();

        let data_a = tempfile::tempdir().unwrap();
        let data_b = tempfile::tempdir().unwrap();
        let fixtures = tempfile::tempdir().unwrap();
        let claude_a = fixtures.path().join("a.claude.json");
        std::fs::write(&claude_a, r#"{"mcpServers":{"s1":{"command":"npx"}}}"#).unwrap();
        let docs_a = vec![agent_doc(
            "claude-code",
            "Claude Code",
            &claude_a,
            "claude-code-json",
        )];

        // Seed Repo A explicitly on `master` to match the bare remote default branch.
        let backup_a = paths::backup_dir(data_a.path());
        std::fs::create_dir_all(&backup_a).unwrap();
        raw_git(&backup_a, &["init", "-b", "master"], &extra);
        set_remote_with_env(data_a.path(), &remote_url, &extra).unwrap();
        let c1 =
            create_snapshot_with_env(data_a.path(), &docs_a, "first on master", &extra).unwrap();
        push_with_env(data_a.path(), &extra).unwrap();

        // Fresh Repo B initializes on `main` via ensure_repo_initialized, then pulls.
        set_remote_with_env(data_b.path(), &remote_url, &extra).unwrap();
        let backup_b = paths::backup_dir(data_b.path());
        assert_eq!(
            raw_git(&backup_b, &["symbolic-ref", "--short", "HEAD"], &extra),
            "main"
        );
        pull_with_env(data_b.path(), &extra).unwrap();
        assert_eq!(
            raw_git(&backup_b, &["symbolic-ref", "--short", "HEAD"], &extra),
            "master"
        );
        let log_b = list_snapshots_with_env(data_b.path(), 10, &extra).unwrap();
        assert_eq!(log_b.len(), 1);
        assert_eq!(log_b[0].sha, c1.sha);

        // Subsequent pull after HEAD is born continues to succeed on `master`.
        std::fs::write(&claude_a, r#"{"mcpServers":{"s1":{"command":"node"}}}"#).unwrap();
        let c2 =
            create_snapshot_with_env(data_a.path(), &docs_a, "second on master", &extra).unwrap();
        push_with_env(data_a.path(), &extra).unwrap();
        pull_with_env(data_b.path(), &extra).unwrap();
        let log_b2 = list_snapshots_with_env(data_b.path(), 10, &extra).unwrap();
        assert_eq!(log_b2.len(), 2);
        assert_eq!(log_b2[0].sha, c2.sha);
    }

    #[test]
    fn restore_rejects_tampered_template_meta_id_and_mismatched_agent_id() {
        let env = IsolatedGitEnv::empty();
        let pairs = env.pairs();
        let extra = env.refs(&pairs);

        let data_root = tempfile::tempdir().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let cursor_path = dir.path().join("mcp.json");
        std::fs::write(&cursor_path, r#"{"mcpServers":{"keep":{"command":"npx"}}}"#).unwrap();

        let backup = paths::backup_dir(data_root.path());
        ensure_repo_initialized(&backup, &extra).unwrap();
        ensure_local_author(&backup, &extra).unwrap();

        let tpl_dir = backup.join("templates").join("legit");
        std::fs::create_dir_all(&tpl_dir).unwrap();
        std::fs::write(
            tpl_dir.join("meta.json"),
            r#"{"id":"../backup","display_name":"Tampered","created_at":"2026-01-01T00:00:00Z","updated_at":"2026-01-01T00:00:00Z"}"#,
        )
        .unwrap();
        let ag_dir = backup.join("agents").join("cursor");
        std::fs::create_dir_all(&ag_dir).unwrap();
        std::fs::write(
            ag_dir.join("mcp.snapshot.json"),
            r#"{"agent_id":"codex","format_id":"codex-config-toml","entries":[]}"#,
        )
        .unwrap();
        raw_git(&backup, &["add", "-A"], &extra);
        raw_git(&backup, &["commit", "-m", "tampered"], &extra);
        let sha = raw_git(&backup, &["rev-parse", "HEAD"], &extra);

        let docs = vec![agent_doc(
            "cursor",
            "Cursor",
            &cursor_path,
            "cursor-mcp-json",
        )];
        let results = restore_items_with_env(
            data_root.path(),
            &docs,
            &sha,
            &[
                RestoreSelection {
                    kind: SnapshotItemKind::Template,
                    id: "legit".into(),
                },
                RestoreSelection {
                    kind: SnapshotItemKind::Agent,
                    id: "cursor".into(),
                },
            ],
            &extra,
        )
        .unwrap();
        assert_eq!(results.len(), 2);
        assert!(!results[0].ok, "{results:?}");
        assert!(
            results[0]
                .message
                .as_deref()
                .unwrap_or("")
                .contains("invalid item id"),
            "{results:?}"
        );
        assert!(!results[1].ok, "{results:?}");
        assert!(
            results[1]
                .message
                .as_deref()
                .unwrap_or("")
                .contains("does not match"),
            "{results:?}"
        );
        assert!(backup.is_dir());
        assert!(
            std::fs::read_to_string(&cursor_path)
                .unwrap()
                .contains("keep")
        );
    }

    #[test]
    fn lenient_status_and_diff_survive_corrupt_template_and_agent_while_create_snapshot_stays_strict()
     {
        let env = IsolatedGitEnv::empty();
        let pairs = env.pairs();
        let extra = env.refs(&pairs);

        let data_root = tempfile::tempdir().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let cursor_path = dir.path().join("mcp.json");
        let codex_path = dir.path().join("config.toml");
        std::fs::write(&cursor_path, r#"{"mcpServers":{"fs":{"command":"npx"}}}"#).unwrap();
        std::fs::write(&codex_path, "[mcp_servers.alpha]\ncommand = \"uvx\"\n").unwrap();
        let healthy_tpl = template_store::create_template(data_root.path(), "Healthy").unwrap();
        let broken_tpl = template_store::create_template(data_root.path(), "Broken").unwrap();
        let broken_tpl_mcp =
            template_store::template_mcp_path(data_root.path(), &broken_tpl.id).unwrap();

        let docs = vec![
            agent_doc("cursor", "Cursor", &cursor_path, "cursor-mcp-json"),
            agent_doc("codex", "OpenAI Codex", &codex_path, "codex-config-toml"),
        ];
        let commit1 =
            create_snapshot_with_env(data_root.path(), &docs, "baseline", &extra).unwrap();

        // Corrupt one template mcp.json and one agent config, and mutate healthy template.
        std::fs::write(&broken_tpl_mcp, "{not valid json").unwrap();
        std::fs::write(&codex_path, "[mcp_servers.\n").unwrap();
        std::fs::write(
            template_store::template_mcp_path(data_root.path(), &healthy_tpl.id).unwrap(),
            r#"{"mcpServers":{"updated":{"command":"node"}}}"#,
        )
        .unwrap();

        // create_snapshot stays strict and refuses to drop corrupt items.
        assert!(create_snapshot_with_env(data_root.path(), &docs, "should fail", &extra).is_err());

        // git_status succeeds and reports dirty with unreadable items included.
        let status = git_status_with_env(data_root.path(), &docs, &extra).unwrap();
        assert_eq!(
            status.pending_changes.len(),
            3,
            "{:?}",
            status.pending_changes
        );
        let find_pending = |kind: SnapshotItemKind, id: &str| {
            status
                .pending_changes
                .iter()
                .find(|c| c.kind == kind && c.id == id)
                .unwrap_or_else(|| panic!("missing {kind:?}:{id} in {:?}", status.pending_changes))
        };
        assert_eq!(
            find_pending(SnapshotItemKind::Template, &broken_tpl.id).change,
            SnapshotChangeKind::Modified
        );
        assert!(
            find_pending(SnapshotItemKind::Template, &broken_tpl.id)
                .detail
                .as_deref()
                .unwrap_or("")
                .starts_with("unreadable:")
        );
        assert_eq!(
            find_pending(SnapshotItemKind::Agent, "codex").change,
            SnapshotChangeKind::Modified
        );
        assert!(
            find_pending(SnapshotItemKind::Agent, "codex")
                .detail
                .as_deref()
                .unwrap_or("")
                .starts_with("unreadable:")
        );

        // diff_snapshot_against_live succeeds and shows corrupt + healthy items together.
        let diff =
            diff_snapshot_against_live_with_env(data_root.path(), &docs, &commit1.sha, &extra)
                .unwrap();
        assert_eq!(diff.len(), 4, "{diff:?}");

        // Selective restore succeeds for both the healthy template and the corrupt template.
        let restored = restore_items_with_env(
            data_root.path(),
            &docs,
            &commit1.sha,
            &[
                RestoreSelection {
                    kind: SnapshotItemKind::Template,
                    id: healthy_tpl.id.clone(),
                },
                RestoreSelection {
                    kind: SnapshotItemKind::Template,
                    id: broken_tpl.id.clone(),
                },
            ],
            &extra,
        )
        .unwrap();
        assert!(restored.iter().all(|r| r.ok), "{restored:?}");
        let repaired: Value =
            serde_json::from_str(&std::fs::read_to_string(&broken_tpl_mcp).unwrap()).unwrap();
        assert_eq!(repaired, json!({ "mcpServers": {} }));
    }

    #[test]
    fn delete_snapshot_removes_middle_root_head_and_sole_commits_without_altering_remaining_trees()
    {
        let env = IsolatedGitEnv::empty();
        let pairs = env.pairs();
        let extra = env.refs(&pairs);

        let data_root = tempfile::tempdir().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let cursor_path = dir.path().join("mcp.json");
        // Configure a remote so we can verify deleting the sole commit preserves origin.
        set_remote_with_env(data_root.path(), "https://example.com/backup.git", &extra).unwrap();

        // Snapshot 1: only alpha
        std::fs::write(&cursor_path, r#"{"mcpServers":{"alpha":{"command":"a"}}}"#).unwrap();
        let docs = vec![agent_doc(
            "cursor",
            "Cursor",
            &cursor_path,
            "cursor-mcp-json",
        )];
        let c1 = create_snapshot_with_env(data_root.path(), &docs, "snap-1", &extra).unwrap();

        // Snapshot 2: alpha + beta
        std::fs::write(
            &cursor_path,
            r#"{"mcpServers":{"alpha":{"command":"a"},"beta":{"command":"b"}}}"#,
        )
        .unwrap();
        let c2 = create_snapshot_with_env(data_root.path(), &docs, "snap-2", &extra).unwrap();

        // Snapshot 3: alpha + beta + gamma
        std::fs::write(
            &cursor_path,
            r#"{"mcpServers":{"alpha":{"command":"a"},"beta":{"command":"b"},"gamma":{"command":"c"}}}"#,
        )
        .unwrap();
        let c3 = create_snapshot_with_env(data_root.path(), &docs, "snap-3", &extra).unwrap();

        // 1) Delete middle commit (c2): c3 must survive with its exact 3-server snapshot tree!
        delete_snapshot_with_env(data_root.path(), &c2.sha, &extra).unwrap();
        let after_mid = list_snapshots_with_env(data_root.path(), 10, &extra).unwrap();
        assert_eq!(after_mid.len(), 2);
        assert_eq!(after_mid[0].message, "snap-3");
        assert_eq!(after_mid[1].sha, c1.sha);
        assert_eq!(after_mid[1].message, "snap-1");
        let status_after_mid = git_status_with_env(data_root.path(), &docs, &extra).unwrap();
        assert!(
            status_after_mid.pending_changes.is_empty(),
            "HEAD snapshot tree must still match live 3-server state: {:?}",
            status_after_mid.pending_changes
        );

        // Verify c3's tree still contains beta even though c2 introduced beta.
        let backup = paths::backup_dir(data_root.path());
        let raw_c3 = raw_git(
            &backup,
            &[
                "show",
                &format!("{}:agents/cursor/mcp.snapshot.json", after_mid[0].sha),
            ],
            &extra,
        );
        let parsed_c3: Value = serde_json::from_str(&raw_c3).unwrap();
        let names_c3: Vec<_> = parsed_c3["entries"]
            .as_array()
            .unwrap()
            .iter()
            .map(|e| e["name"].as_str().unwrap())
            .collect();
        assert_eq!(names_c3, vec!["alpha", "beta", "gamma"]);
        assert_eq!(after_mid[0].timestamp, c3.timestamp);

        // 2) Delete root commit (c1): snap-3 becomes the sole root commit with intact tree.
        delete_snapshot_with_env(data_root.path(), &c1.sha, &extra).unwrap();
        let after_root = list_snapshots_with_env(data_root.path(), 10, &extra).unwrap();
        assert_eq!(after_root.len(), 1);
        assert_eq!(after_root[0].message, "snap-3");
        let status_after_root = git_status_with_env(data_root.path(), &docs, &extra).unwrap();
        assert!(status_after_root.pending_changes.is_empty());

        // Add snap-4 then delete HEAD (snap-4): rolls back cleanly to snap-3.
        std::fs::write(
            &cursor_path,
            r#"{"mcpServers":{"alpha":{"command":"a"},"beta":{"command":"b"},"gamma":{"command":"c"},"delta":{"command":"d"}}}"#,
        )
        .unwrap();
        let c4 = create_snapshot_with_env(data_root.path(), &docs, "snap-4", &extra).unwrap();
        delete_snapshot_with_env(data_root.path(), &c4.sha, &extra).unwrap();
        let after_head = list_snapshots_with_env(data_root.path(), 10, &extra).unwrap();
        assert_eq!(after_head.len(), 1);
        assert_eq!(after_head[0].sha, after_root[0].sha);

        // 3) Delete the sole remaining commit: repo becomes empty (no commits), keeps origin, and can snapshot again.
        delete_snapshot_with_env(data_root.path(), &after_head[0].sha, &extra).unwrap();
        let after_sole = list_snapshots_with_env(data_root.path(), 10, &extra).unwrap();
        assert!(after_sole.is_empty());
        let status_empty = git_status_with_env(data_root.path(), &docs, &extra).unwrap();
        assert!(status_empty.initialized);
        assert!(status_empty.last_commit.is_none());
        assert_eq!(
            status_empty.remote_url.as_deref(),
            Some("https://example.com/backup.git")
        );
        assert_eq!(status_empty.pending_changes.len(), 1);
        assert_eq!(
            status_empty.pending_changes[0].change,
            SnapshotChangeKind::Added
        );

        let recreated =
            create_snapshot_with_env(data_root.path(), &docs, "fresh-after-empty", &extra).unwrap();
        assert_eq!(recreated.message, "fresh-after-empty");
        assert_eq!(
            list_snapshots_with_env(data_root.path(), 10, &extra)
                .unwrap()
                .len(),
            1
        );
    }

    #[test]
    fn delete_snapshot_rejects_uninitialized_repo_and_unknown_sha() {
        let env = IsolatedGitEnv::empty();
        let pairs = env.pairs();
        let extra = env.refs(&pairs);

        let data_root = tempfile::tempdir().unwrap();
        assert!(delete_snapshot_with_env(data_root.path(), "deadbeef", &extra).is_err());

        let c1 = create_snapshot_with_env(data_root.path(), &[], "only", &extra).unwrap();
        assert!(delete_snapshot_with_env(data_root.path(), "0000000", &extra).is_err());
        assert!(delete_snapshot_with_env(data_root.path(), "--bad", &extra).is_err());
        // Original commit still untouched after failed deletes.
        let list = list_snapshots_with_env(data_root.path(), 10, &extra).unwrap();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].sha, c1.sha);
    }
}
