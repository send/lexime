use std::sync::Arc;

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
    user_dict: Option<Arc<LexUserDictionary>>,
}

#[uniffi::export]
impl LexEngine {
    #[uniffi::constructor]
    fn new(
        dict: Arc<LexDictionary>,
        conn: Option<Arc<LexConnection>>,
        history: Option<Arc<LexUserHistory>>,
        user_dict: Option<Arc<LexUserDictionary>>,
    ) -> Arc<Self> {
        Arc::new(Self {
            dict,
            conn,
            history,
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
            // Not `Ok`: nothing was cleared, and the caller would report a wipe
            // that did not happen.
            None => Err(LexError::Io {
                msg: "learning history is not open; nothing was cleared".to_string(),
            }),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dict::CompositeDictionary;

    #[test]
    fn clear_history_without_an_open_history_is_an_error() {
        // Nothing was cleared, so reporting Ok would tell the user a wipe
        // happened that did not.
        let dict = Arc::new(LexDictionary {
            inner: Arc::new(CompositeDictionary::new(Vec::new())),
        });
        let engine = LexEngine::new(dict, None, None, None);
        assert!(matches!(engine.clear_history(), Err(LexError::Io { .. })));
    }
}
