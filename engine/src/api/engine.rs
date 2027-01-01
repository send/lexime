use std::path::PathBuf;
use std::sync::Arc;

use crate::user_history::wipe;

use super::session::LexSessionEvents;
use super::{
    LexConnection, LexDictionary, LexError, LexSession, LexUserDictionary, LexUserHistory,
    LexUserWord,
};

#[derive(uniffi::Object)]
pub struct LexEngine {
    dict: Arc<LexDictionary>,
    conn: Option<Arc<LexConnection>>,
    history: Option<Arc<LexUserHistory>>,
    /// Where the history is, for wiping it when it could not be opened.
    history_path: PathBuf,
    user_dict: Option<Arc<LexUserDictionary>>,
}

#[uniffi::export]
impl LexEngine {
    #[uniffi::constructor]
    fn new(
        dict: Arc<LexDictionary>,
        conn: Option<Arc<LexConnection>>,
        history: Option<Arc<LexUserHistory>>,
        history_path: String,
        user_dict: Option<Arc<LexUserDictionary>>,
    ) -> Arc<Self> {
        Arc::new(Self {
            dict,
            conn,
            history,
            history_path: history_path.into(),
            user_dict,
        })
    }

    fn create_session(&self, listener: Arc<dyn LexSessionEvents>) -> Arc<LexSession> {
        LexSession::new(
            Arc::clone(&self.dict),
            self.conn.as_ref().map(Arc::clone),
            self.history.as_ref().map(Arc::clone),
            listener,
        )
    }

    fn register_word(&self, reading: String, surface: String) -> bool {
        match &self.user_dict {
            Some(ud) => ud.inner.register(&reading, &surface),
            None => false,
        }
    }

    fn unregister_word(&self, reading: String, surface: String) -> bool {
        match &self.user_dict {
            Some(ud) => ud.inner.unregister(&reading, &surface),
            None => false,
        }
    }

    fn list_user_words(&self) -> Vec<LexUserWord> {
        match &self.user_dict {
            Some(ud) => ud
                .inner
                .list()
                .into_iter()
                .map(|(reading, surface)| LexUserWord { reading, surface })
                .collect(),
            None => Vec::new(),
        }
    }

    fn save_user_dict(&self, path: String) -> Result<(), LexError> {
        if let Some(ud) = &self.user_dict {
            ud.inner.save(std::path::Path::new(&path))?;
        }
        Ok(())
    }

    /// Clear all learning history (in-memory, WAL, and checkpoint files).
    fn clear_history(&self) -> Result<(), LexError> {
        match &self.history {
            Some(h) => h.clear_impl(),
            // It could not be opened, so nothing in this process writes to it.
            None => match wipe::erase_unopened(&self.history_path)?.problem {
                None => Ok(()),
                Some(msg) => Err(LexError::Io { msg }),
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dict::CompositeDictionary;
    use crate::user_history::recovery::open_recovering;
    use crate::user_history::wal::{HistoryWal, WalRecord};
    use crate::user_history::UserHistory;
    use std::os::unix::fs::PermissionsExt;
    use std::path::Path;

    fn engine_without_history(path: &Path) -> Arc<LexEngine> {
        let dict = Arc::new(LexDictionary {
            inner: Arc::new(CompositeDictionary::new(Vec::new())),
        });
        LexEngine::new(dict, None, None, path.display().to_string(), None)
    }

    #[test]
    fn clear_history_erases_a_history_that_could_not_be_opened() {
        // 0o200: writable, so it can be truncated and would still block the
        // next open.
        for (unreadable, mode) in [
            ("history.lxud", 0o000),
            ("history.lxud.wal", 0o000),
            ("history.lxud.wal", 0o200),
        ] {
            let dir = tempfile::tempdir().unwrap();
            let cp = dir.path().join("history.lxud");
            {
                let mut h = UserHistory::new();
                h.record_at(&[("きょう".into(), "今日".into())], 1_700_000_000);
                h.save(&cp).unwrap();
                let record = WalRecord::Committed {
                    segments: vec![("あす".into(), "明日".into())],
                    timestamp: 1_700_000_000,
                };
                HistoryWal::new(&cp).append_record(&record).unwrap();
            }
            let blocked = cp.with_file_name(unreadable);
            std::fs::set_permissions(&blocked, PermissionsExt::from_mode(mode)).unwrap();
            if std::fs::read(&blocked).is_ok() {
                eprintln!("skipping: file permissions are not enforced here");
                return;
            }
            assert!(open_recovering(&cp, 0).is_err(), "{unreadable}");

            engine_without_history(&cp).clear_history().unwrap();

            let (history, _, report) = open_recovering(&cp, 0).unwrap();
            assert!(report.is_clean(), "{unreadable}: {report:?}");
            assert!(history.unigrams().next().is_none());
        }
    }

    #[test]
    fn clear_history_that_cannot_start_is_an_error() {
        // The checkpoint's name is taken by something a rename cannot replace.
        let dir = tempfile::tempdir().unwrap();
        let cp = dir.path().join("history.lxud");
        std::fs::create_dir(&cp).unwrap();
        std::fs::write(cp.join("inside"), b"x").unwrap();
        let wal = cp.with_file_name("history.lxud.wal");
        std::fs::write(&wal, b"frames").unwrap();
        assert!(engine_without_history(&cp).clear_history().is_err());
        assert_eq!(
            std::fs::read(&wal).unwrap(),
            b"frames",
            "nothing is erased before the commit point"
        );
    }

    #[test]
    fn clear_history_names_what_it_could_not_erase() {
        let dir = tempfile::tempdir().unwrap();
        let cp = dir.path().join("history.lxud");
        let target = dir.path().join("elsewhere");
        std::fs::write(&target, b"kept").unwrap();
        std::os::unix::fs::symlink(&target, cp.with_file_name("history.lxud.wal")).unwrap();
        let Err(LexError::Io { msg }) = engine_without_history(&cp).clear_history() else {
            panic!("the link's target still holds the input");
        };
        assert!(msg.contains("history.lxud.wal"), "{msg}");
    }
}
