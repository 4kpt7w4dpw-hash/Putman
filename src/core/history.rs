//! Request history — one entry per Send.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::request::{HttpMethod, RequestDraft, ResponseView, SavedExample};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HistoryEntry {
    pub id: Uuid,
    pub at: DateTime<Utc>,
    pub method: HttpMethod,
    pub url: String,
    pub status: Option<u16>,
    pub elapsed_ms: Option<u128>,
    /// Snapshot of the draft at send time (for reopen).
    pub draft: RequestDraft,
    /// Last response snapshot (for save-as-example).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub response_example: Option<SavedExample>,
    /// Why there was no response.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

impl HistoryEntry {
    pub fn from_send(
        draft: &RequestDraft,
        resolved_url: &str,
        status: Option<u16>,
        elapsed_ms: Option<u128>,
        response_example: Option<SavedExample>,
    ) -> Self {
        Self {
            id: Uuid::new_v4(),
            at: Utc::now(),
            method: draft.method,
            url: resolved_url.to_string(),
            status,
            elapsed_ms,
            draft: draft.clone(),
            response_example,
            error: None,
        }
    }

    /// The response as it was shown then. `None` when it was not kept.
    pub fn response_view(&self) -> Option<ResponseView> {
        if let Some(error) = &self.error {
            return Some(ResponseView::error(error.clone(), vec![]));
        }
        let ex = self.response_example.as_ref()?;
        Some(ResponseView {
            status: ex.status,
            status_text: ex.status_text.clone(),
            headers: ex.headers.clone(),
            body: ex.body.clone(),
            elapsed_ms: self.elapsed_ms.unwrap_or(0),
            error: None,
            resolved_url: self.url.clone(),
            ..ResponseView::error(String::new(), vec![])
        })
    }
}

/// Newest-first; cap length.
pub fn push_history(history: &mut Vec<HistoryEntry>, entry: HistoryEntry, max: usize) {
    history.insert(0, entry);
    if history.len() > max {
        history.truncate(max);
    }
}

/// The call made right before `id` to the same method and address, for comparing.
pub fn previous_call(history: &[HistoryEntry], id: Uuid) -> Option<&HistoryEntry> {
    let pos = history.iter().position(|h| h.id == id)?;
    let this = &history[pos];
    let address = |h: &HistoryEntry| h.url.split(['?', '#']).next().unwrap_or_default().to_string();
    let older = &history[pos + 1..];
    older
        .iter()
        .find(|h| h.draft.id == this.draft.id)
        .or_else(|| older.iter().find(|h| h.method == this.method && address(h) == address(this)))
}

pub const HISTORY_MAX: usize = 100;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::RequestDraft;

    #[test]
    fn push_caps_length() {
        let mut h = Vec::new();
        for _ in 0..5 {
            push_history(
                &mut h,
                HistoryEntry::from_send(&RequestDraft::default(), "https://x", Some(200), Some(1), None),
                3,
            );
        }
        assert_eq!(h.len(), 3);
    }

    #[test]
    fn the_previous_call_is_the_same_request_or_the_same_address() {
        let send = |d: &RequestDraft, url: &str| HistoryEntry::from_send(d, url, Some(200), Some(5), None);
        let (a, b, c) = (RequestDraft::default(), RequestDraft::default(), RequestDraft::default());
        // Newest first.
        let h = vec![
            send(&a, "https://x/users?page=2"),
            send(&b, "https://x/users?page=1"),
            send(&a, "https://x/other"),
            send(&c, "https://x/lonely"),
            send(&b, "https://x/lonely/2"),
        ];
        assert_eq!(previous_call(&h, h[0].id).unwrap().id, h[2].id);
        assert_eq!(previous_call(&h, h[1].id).unwrap().id, h[4].id);
        assert!(previous_call(&h, h[3].id).is_none());
        assert!(h[0].response_view().is_none());
    }
}
