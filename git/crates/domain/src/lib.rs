//! Pure FerrumGIT domain types. No UI, no processes, no database.
//!
//! Persisted types are serde (JSON) with `#[serde(default)]` on structs so
//! older records keep loading when fields are added.

mod bisect;
mod commit;
mod conflict;
mod diff;
mod forge;
mod history;
mod ids;
mod ops;
mod profile;
mod rebase;
mod refs;
mod repo;
mod review;
pub mod search;
mod secret;
mod status;
pub mod text;
mod undo;
mod workspace;

pub use bisect::{BisectMark, BisectState, found_in_log};
pub use commit::{Commit, CommitDetails, Oid, Stash};
pub use conflict::{ConflictChoice, ConflictFile, ConflictSegment, PARSE_MARKER_SIZE};
pub use diff::{DiffLine, DiffSource, FileDiff, Hunk, LineKind, SplitRow};
pub use forge::{ForgeHost, ForgeKind, GhRepoAccount, RepoForge, TokenSource};
pub use history::{Blame, BlameCommit, BlameLine, FileCommit};
pub use ids::{ProfileId, RepoId};
pub use ops::{PullMode, RepoOp, ResetMode};
pub use profile::{Profile, SshAuth};
pub use rebase::{PreviewCommit, RebaseAction, RebasePlan, RebaseProgress, RebaseStep};
pub use refs::{GitRef, RefKind, Remote, is_ssh_url, ssh_host};
pub use repo::RepoEntry;
pub use review::{AiHint, DraftComment, PendingReview, Severity};
pub use secret::Secret;
pub use status::{BranchInfo, ChangeKind, FileStatus, RepoOperation, WorkingStatus};
pub use undo::Undo;
pub use workspace::{AppSettings, Theme, WorkspaceState};
