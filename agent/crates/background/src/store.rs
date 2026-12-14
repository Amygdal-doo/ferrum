//! Saved state: `tasks.json` (every task, written atomically) and one
//! `logs/<id>.jsonl` per task, under [`crate::paths::background_home`].
//!
//! Nothing runs after the app quits (there is no daemon), so a task saved
//! while it was setting up, running or waiting on the user comes back
//! [`TaskStatus::Interrupted`]; the user resumes or retries it.

use std::io::{BufRead, Write};
use std::path::{Path, PathBuf};

use crate::model::{BackgroundTask, LogEntry, TaskStatus};

#[derive(Debug, Clone)]
pub struct TaskStore {
    dir: PathBuf,
}

impl TaskStore {
    pub fn new(dir: &Path) -> Self {
        Self {
            dir: dir.to_path_buf(),
        }
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    pub fn tasks_file(&self) -> PathBuf {
        self.dir.join("tasks.json")
    }

    pub fn log_file(&self, id: &str) -> PathBuf {
        self.dir.join("logs").join(format!("{id}.jsonl"))
    }

    /// The saved tasks (none when there is no file yet), active ones
    /// marked Interrupted. An unreadable file is an error, not an empty
    /// list, so it is never overwritten by mistake.
    pub fn load(&self) -> Result<Vec<BackgroundTask>, String> {
        let file = self.tasks_file();
        let text = match std::fs::read_to_string(&file) {
            Ok(text) => text,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(e) => return Err(format!("{}: {e}", file.display())),
        };
        let mut tasks: Vec<BackgroundTask> =
            serde_json::from_str(&text).map_err(|e| format!("{}: {e}", file.display()))?;
        for task in &mut tasks {
            if task.status.is_active() {
                task.set_status(TaskStatus::Interrupted);
            }
        }
        Ok(tasks)
    }

    /// Writes every task through a temporary file.
    pub fn save(&self, tasks: &[BackgroundTask]) -> Result<(), String> {
        std::fs::create_dir_all(&self.dir).map_err(|e| format!("{}: {e}", self.dir.display()))?;
        let json = serde_json::to_vec_pretty(tasks).map_err(|e| e.to_string())?;
        let file = self.tasks_file();
        ferrumagent_core::fsutil::write_atomic(&file, &json)
            .map_err(|e| format!("{}: {e}", file.display()))
    }

    /// Adds one line to the task's log.
    pub fn append_log(&self, id: &str, entry: &LogEntry) -> Result<(), String> {
        let file = self.log_file(id);
        if let Some(dir) = file.parent() {
            std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        }
        let mut line = serde_json::to_string(entry).map_err(|e| e.to_string())?;
        line.push('\n');
        std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&file)
            .and_then(|mut f| f.write_all(line.as_bytes()))
            .map_err(|e| format!("{}: {e}", file.display()))
    }

    /// The task's log; lines that do not parse (a write cut short) are
    /// skipped.
    pub fn read_log(&self, id: &str) -> Vec<LogEntry> {
        let Ok(file) = std::fs::File::open(self.log_file(id)) else {
            return Vec::new();
        };
        std::io::BufReader::new(file)
            .lines()
            .map_while(Result::ok)
            .filter_map(|line| serde_json::from_str(&line).ok())
            .collect()
    }

    pub fn remove_log(&self, id: &str) {
        let _ = std::fs::remove_file(self.log_file(id));
    }
}
