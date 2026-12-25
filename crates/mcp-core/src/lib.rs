pub mod adapters;
pub mod app_config;
pub mod domain;
pub mod error;
pub mod git;
pub mod logging;
pub mod paths;
pub mod platform;
pub mod runtime_ops;
pub mod scan;
pub mod sync;
pub mod template_store;
pub mod updater;

pub use adapters::{all_agent_adapters, resolve_agent_by_id};
pub use git::{
    GitRepoStatus, RestoreItemResult, RestoreSelection, SnapshotChange, SnapshotChangeKind,
    SnapshotCommit, SnapshotItemKind, create_snapshot, delete_snapshot, diff_snapshot_against_live,
    git_status, list_snapshots, pull, push, restore_items, set_remote,
};
pub use runtime_ops::{
    DiscoveredItem, DiscoveredTool, ProbeResult, ProbeStatus, probe_batch, probe_entry,
};
pub use scan::scan_all;
pub use sync::{
    FieldChange, SyncItemResult, SyncPlanStatus, SyncPreview, SyncPreviewItem, SyncRequest,
    apply_sync, apply_sync_to_many, preview_sync, resolve_doc,
};
pub use updater::{
    CheckTrigger, ManifestAsset, ReleaseInfo, UpdateCheckOutcome, UpdateManifest, UpdateState,
};
