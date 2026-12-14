//! Files the system asks FerrumData to open (Finder's Open With, a
//! double-click once FerrumData is the default): a SQLite database is
//! connected (its saved connection, or a new one named after the file), a
//! `.sql` script opens in a new query tab.

use std::path::{Path, PathBuf};

use super::{background, log_dropped};
use crate::app::FerrumData;
use crate::state::EditorTab;
use ferrum_ui::prelude::*;
use ferrumdata_application::PasswordChange;
use ferrumdata_domain::{ConnectionProfile, DatabaseEngine, Endpoint};

/// The saved SQLite connection for `file`, if any.
fn profile_for<'a>(
    profiles: &'a [ConnectionProfile],
    file: &Path,
) -> Option<&'a ConnectionProfile> {
    profiles.iter().find(|p| {
        p.engine == DatabaseEngine::Sqlite
            && matches!(&p.endpoint, Endpoint::File { path } if Path::new(path) == file)
    })
}

impl FerrumData {
    /// Opens `file` by its kind (see the module docs).
    pub fn open_file(&mut self, file: PathBuf, cx: &mut Context<Self>) {
        match ferrum_defaults::open::doc_for("data", &file).map(|d| d.id) {
            Some("sqlite") => self.open_database(file, cx),
            Some("sql") => self.open_script(&file, cx),
            _ => self.notify_user(
                format!("FerrumData can't open {}", file.display()),
                true,
                cx,
            ),
        }
    }

    fn open_script(&mut self, file: &Path, cx: &mut Context<Self>) {
        let sql = match std::fs::read_to_string(file) {
            Ok(sql) => sql,
            Err(e) => {
                self.notify_user(format!("Could not read {}: {e}", file.display()), true, cx);
                return;
            }
        };
        let profile = self.state.active_tab().and_then(|t| t.profile_id);
        let mut tab = EditorTab::new(self.state.tabs.len() + 1, profile);
        if let Some(name) = file.file_name() {
            tab.title = name.to_string_lossy().into_owned();
        }
        tab.sql = sql;
        self.state.active_tab = Some(tab.id);
        self.state.tabs.push(tab);
        self.save_tabs(cx);
        cx.notify();
    }

    fn open_database(&mut self, file: PathBuf, cx: &mut Context<Self>) {
        if let Some(existing) = profile_for(&self.state.profiles, &file) {
            let id = existing.id;
            self.connect(id, cx);
            return;
        }
        let name = file
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "SQLite".to_owned());
        let mut profile = ConnectionProfile::new(DatabaseEngine::Sqlite, name);
        profile.endpoint = Endpoint::File {
            path: file.to_string_lossy().into_owned(),
        };
        let services = self.services.clone();
        cx.spawn(async move |this, cx| {
            let svc = services.clone();
            let result = background(&services, async move {
                svc.connections
                    .save_profile(profile, PasswordChange::Keep)
                    .await
            })
            .await;
            log_dropped(this.update(cx, |this, cx| match result {
                Ok(Ok(saved)) => {
                    let id = saved.id;
                    this.state.profiles.push(saved);
                    this.connect(id, cx);
                }
                Ok(Err(e)) => this.notify_user(e.message, true, cx),
                Err(e) => this.notify_user(e, true, cx),
            }));
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_the_saved_connection_for_a_file() {
        let mut db = ConnectionProfile::new(DatabaseEngine::Sqlite, "shop");
        db.endpoint = Endpoint::File {
            path: "/data/shop.db".into(),
        };
        let other = ConnectionProfile::new(DatabaseEngine::Postgres, "pg");
        let profiles = vec![other, db.clone()];
        assert_eq!(
            profile_for(&profiles, Path::new("/data/shop.db")).map(|p| p.id),
            Some(db.id)
        );
        assert!(profile_for(&profiles, Path::new("/data/other.db")).is_none());
    }
}
