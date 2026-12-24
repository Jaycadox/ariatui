//! The delta form of the state stream, for clients that would rather not
//! receive everything again every second.
//!
//! The first event is the whole state. Each later one is named `delta` and
//! holds only the top-level keys that changed. The two download lists and
//! qBittorrent's torrents (known by `hash`) change item by item instead, under
//! `<list>_delta`:
//!
//! ```json
//! {"order": ["gid", "..."], "changed": [{"gid": "...", "...": "..."}]}
//! ```
//!
//! A torrent that was already there comes with only its changed fields.
//!
//! `order` is absent while the same downloads are in the same places. A client
//! that reconnects can name the `history_id` it still holds, and the first
//! event then leaves the history out.

use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
};

use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};

use super::app::{describe, eta_seconds};
use crate::{
    api::{DownloadItem, Snapshot, WebClient},
    qbt::model::Torrent,
};

const CURRENT: &str = "current_downloads";
const HISTORY: &str = "history_downloads";
const TORRENTS: &str = "qbt_torrents";

/// Something a list can be updated by.
trait Keyed: PartialEq + serde::Serialize {
    fn key(&self) -> &str;
}

impl Keyed for DownloadItem {
    fn key(&self) -> &str {
        &self.gid
    }
}

impl Keyed for Torrent {
    fn key(&self) -> &str {
        &self.hash
    }
}

#[derive(Debug, PartialEq)]
pub enum Message {
    Full(String),
    Delta(String),
}

pub struct DeltaStream {
    client: WebClient,
    /// The history the client said it already has.
    known_history: Option<String>,
    sent: Option<Sent>,
}

struct Sent {
    snapshot: Arc<Snapshot>,
    /// Every top-level key except the download lists.
    keys: Map<String, Value>,
}

impl DeltaStream {
    pub fn new(client: WebClient, known_history: Option<String>) -> Self {
        Self {
            client,
            known_history,
            sent: None,
        }
    }

    pub fn is_started(&self) -> bool {
        self.sent.is_some()
    }

    /// What to send for a new snapshot, or `None` when nothing changed.
    pub fn next(&mut self, snapshot: &Arc<Snapshot>) -> Option<Message> {
        let Some(sent) = self.sent.take() else {
            return Some(self.first(snapshot));
        };
        let mut keys = self.keys(snapshot);
        let history_changed = sent.snapshot.history_downloads != snapshot.history_downloads;
        let history_id = match history_changed {
            true => json!(history_id(&snapshot.history_downloads)),
            false => sent.keys["history_id"].clone(),
        };
        keys.insert("history_id".into(), history_id);

        let mut delta = keys
            .iter()
            .filter(|(key, value)| sent.keys.get(*key) != Some(value))
            .map(|(key, value)| (key.clone(), value.clone()))
            .collect::<Map<_, _>>();
        let lists = [
            (
                CURRENT,
                &sent.snapshot.current_downloads,
                &snapshot.current_downloads,
            ),
            (
                HISTORY,
                &sent.snapshot.history_downloads,
                &snapshot.history_downloads,
            ),
        ];
        for (name, old, new) in lists {
            if old != new {
                match list_delta(old, new) {
                    Some(changes) => delta.insert(format!("{name}_delta"), changes),
                    None => delta.insert(name.into(), json!(new)),
                };
            }
        }
        let (old, new) = (&sent.snapshot.qbt_torrents, &snapshot.qbt_torrents);
        if old != new {
            match list_delta(old, new) {
                Some(mut changes) => {
                    trim_unchanged(&mut changes, old);
                    delta.insert(format!("{TORRENTS}_delta"), changes)
                }
                None => delta.insert(TORRENTS.into(), json!(new)),
            };
        }
        self.sent = Some(Sent {
            snapshot: snapshot.clone(),
            keys,
        });
        (!delta.is_empty()).then(|| Message::Delta(Value::Object(delta).to_string()))
    }

    fn first(&mut self, snapshot: &Arc<Snapshot>) -> Message {
        let mut keys = self.keys(snapshot);
        let id = history_id(&snapshot.history_downloads);
        keys.insert("history_id".into(), json!(id));
        let mut full = keys.clone();
        full.insert(CURRENT.into(), json!(snapshot.current_downloads));
        full.insert(TORRENTS.into(), json!(snapshot.qbt_torrents));
        if self.known_history.as_deref() != Some(&id) {
            full.insert(HISTORY.into(), json!(snapshot.history_downloads));
        }
        self.sent = Some(Sent {
            snapshot: snapshot.clone(),
            keys,
        });
        Message::Full(Value::Object(full).to_string())
    }

    fn keys(&self, snapshot: &Snapshot) -> Map<String, Value> {
        let mut value = json!(snapshot.without_downloads());
        describe(&mut value, eta_seconds(snapshot), &self.client);
        let Value::Object(mut keys) = value else {
            unreachable!("snapshots are objects")
        };
        keys.remove(CURRENT);
        keys.remove(HISTORY);
        keys.remove(TORRENTS);
        keys
    }
}

/// `None` when repeated gids make the items impossible to tell apart.
fn list_delta<T: Keyed>(old: &[T], new: &[T]) -> Option<Value> {
    let known = old
        .iter()
        .map(|item| (item.key(), item))
        .collect::<HashMap<_, _>>();
    let unique = new.iter().map(|item| item.key()).collect::<HashSet<_>>();
    if unique.len() != new.len() || known.len() != old.len() {
        return None;
    }
    let changed = new
        .iter()
        .filter(|item| known.get(item.key()) != Some(item))
        .collect::<Vec<_>>();
    let mut delta = json!({ "changed": changed });
    let gids = |items: &[T]| {
        items
            .iter()
            .map(|item| item.key().to_string())
            .collect::<Vec<_>>()
    };
    let order = gids(new);
    if gids(old) != order {
        delta["order"] = json!(order);
    }
    Some(delta)
}

/// Leave only the fields that changed, and the hash. There can be hundreds of
/// torrents whose peer counts move all the time.
fn trim_unchanged(changes: &mut Value, old: &[Torrent]) {
    let known = old
        .iter()
        .map(|torrent| (torrent.hash.as_str(), torrent))
        .collect::<HashMap<_, _>>();
    for item in changes["changed"].as_array_mut().into_iter().flatten() {
        let before = item["hash"].as_str().and_then(|hash| known.get(hash));
        if let (Some(before), Value::Object(fields)) = (before, item) {
            let before = json!(before);
            fields.retain(|key, value| key == "hash" || before[key.as_str()] != *value);
        }
    }
}

/// Names one exact history, so a client can say it has it.
fn history_id(history: &[DownloadItem]) -> String {
    let encoded = serde_json::to_vec(history).expect("downloads always serialize");
    Sha256::digest(encoded)[..8]
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::ClientKind;

    fn client() -> WebClient {
        WebClient {
            ip: "100.64.0.7".into(),
            kind: ClientKind::Tailnet,
            device: None,
            user: None,
            last_seen_unix: 0,
        }
    }

    fn item(gid: &str, completed_bytes: u64) -> DownloadItem {
        DownloadItem {
            gid: gid.into(),
            completed_bytes,
            ..Default::default()
        }
    }

    fn delta(message: Option<Message>) -> Value {
        match message {
            Some(Message::Delta(body)) => serde_json::from_str(&body).unwrap(),
            other => panic!("expected a delta, got {other:?}"),
        }
    }

    #[test]
    fn only_changes_follow_the_first_event() {
        let mut stream = DeltaStream::new(client(), None);
        let mut snapshot = Snapshot {
            current_downloads: vec![item("a", 1), item("b", 1)],
            history_downloads: vec![item("old", 9)],
            ..Default::default()
        };
        let Some(Message::Full(full)) = stream.next(&Arc::new(snapshot.clone())) else {
            panic!("expected everything first");
        };
        let full: Value = serde_json::from_str(&full).unwrap();
        assert_eq!(full[HISTORY][0]["gid"], "old");
        assert!(full["scheduler"].is_object());

        snapshot.current_downloads[1].completed_bytes = 2;
        snapshot.global.download_speed_bps = 1;
        let body = delta(stream.next(&Arc::new(snapshot.clone())));
        let changes = &body["current_downloads_delta"];
        assert_eq!(changes["changed"].as_array().unwrap().len(), 1);
        assert_eq!(changes["changed"][0]["gid"], "b");
        assert!(changes.get("order").is_none());
        assert_eq!(body["global"]["download_speed_bps"], 1);
        assert!(body.get("scheduler").is_none());
        assert!(body.get("history_id").is_none());

        // Finishing moves an item between lists without resending the rest.
        let done = snapshot.current_downloads.remove(0);
        snapshot.history_downloads.insert(0, done);
        let body = delta(stream.next(&Arc::new(snapshot.clone())));
        assert_eq!(body["current_downloads_delta"]["order"], json!(["b"]));
        assert_eq!(body["current_downloads_delta"]["changed"], json!([]));
        assert_eq!(
            body["history_downloads_delta"]["order"],
            json!(["a", "old"])
        );
        assert!(body["history_id"].is_string());
    }

    #[test]
    fn a_known_history_is_not_sent_again() {
        let snapshot = Arc::new(Snapshot {
            history_downloads: vec![item("old", 9)],
            ..Default::default()
        });
        let id = history_id(&snapshot.history_downloads);
        let Some(Message::Full(body)) = DeltaStream::new(client(), Some(id)).next(&snapshot) else {
            panic!("expected everything first");
        };
        let body: Value = serde_json::from_str(&body).unwrap();
        assert!(body.get(HISTORY).is_none());
        let Some(Message::Full(body)) =
            DeltaStream::new(client(), Some("stale".into())).next(&snapshot)
        else {
            panic!("expected everything first");
        };
        assert!(body.contains(HISTORY));
    }

    #[test]
    fn torrents_send_only_their_changed_fields() {
        let mut stream = DeltaStream::new(client(), None);
        let torrent = |hash: &str| Torrent {
            hash: hash.into(),
            name: "Name".into(),
            ..Default::default()
        };
        let mut snapshot = Snapshot {
            qbt_torrents: vec![torrent("a"), torrent("b")],
            ..Default::default()
        };
        stream.next(&Arc::new(snapshot.clone()));
        snapshot.qbt_torrents[0].seeds = 3;
        snapshot.qbt_torrents.push(torrent("c"));
        let body = delta(stream.next(&Arc::new(snapshot)));
        let changes = &body["qbt_torrents_delta"];
        assert_eq!(changes["changed"][0], json!({ "hash": "a", "seeds": 3 }));
        assert_eq!(changes["changed"][1]["name"], "Name");
        assert_eq!(changes["order"], json!(["a", "b", "c"]));
    }

    #[test]
    fn repeated_gids_fall_back_to_the_whole_list() {
        assert!(list_delta(&[item("a", 1)], &[item("a", 1), item("a", 2)]).is_none());
    }
}
