//! Workspace items besides collections and environments: specs, flows, mocks, datasets and more.
//!
//! One file per item under `items/` of the data folder. Sync mirrors the folder into the shared
//! repository, so two people can change different items without a conflict.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs;
use std::path::{Path, PathBuf};

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::schedule::write_atomic;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Item {
    pub id: Uuid,
    pub name: String,
    #[serde(default)]
    pub owner: String,
    pub updated_at: DateTime<Utc>,
    pub body: ItemBody,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ItemBody {
    Spec(Spec),
    Flow(Flow),
    Mock(Mock),
    Simulation(Simulation),
    Dataset(Dataset),
    DataRequest(DataRequest),
    AiRequest(AiRequest),
    Kafka(KafkaRequest),
    Package(Package),
    Thread(Thread),
    Overview(Overview),
    Governance(Governance),
    Integration(Integration),
    /// Written by a newer PutMan. Kept as it is.
    #[serde(other)]
    Unknown,
}

/// Kinds with a section in the sidebar.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ItemKind {
    Spec,
    Flow,
    Mock,
    Simulation,
    Dataset,
    DataRequest,
    AiRequest,
    Kafka,
    Package,
}

impl ItemKind {
    pub const ALL: [Self; 9] = [
        Self::Spec,
        Self::Flow,
        Self::Mock,
        Self::Simulation,
        Self::Dataset,
        Self::DataRequest,
        Self::AiRequest,
        Self::Kafka,
        Self::Package,
    ];

    /// Key in `UiSettings::hidden_sidebar_sections`.
    pub fn key(self) -> &'static str {
        match self {
            Self::Spec => "specs",
            Self::Flow => "flows",
            Self::Mock => "mocks",
            Self::Simulation => "simulations",
            Self::Dataset => "datasets",
            Self::DataRequest => "data-requests",
            Self::AiRequest => "ai-requests",
            Self::Kafka => "kafka",
            Self::Package => "packages",
        }
    }

    /// Section heading.
    pub fn plural(self) -> &'static str {
        match self {
            Self::Spec => "Specs",
            Self::Flow => "Flows",
            Self::Mock => "Mock servers",
            Self::Simulation => "Simulations",
            Self::Dataset => "Datasets",
            Self::DataRequest => "Data requests",
            Self::AiRequest => "AI requests",
            Self::Kafka => "Kafka requests",
            Self::Package => "Packages",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Spec => "Specification",
            Self::Flow => "Flow",
            Self::Mock => "Mock server",
            Self::Simulation => "Simulation",
            Self::Dataset => "Dataset",
            Self::DataRequest => "Data request",
            Self::AiRequest => "AI request",
            Self::Kafka => "Kafka request",
            Self::Package => "Package",
        }
    }

    pub fn icon(self) -> &'static str {
        match self {
            Self::Spec => "braces",
            Self::Flow => "workflow",
            Self::Mock => "server",
            Self::Simulation => "activity",
            Self::Dataset => "table",
            Self::DataRequest => "database",
            Self::AiRequest => "sparkles",
            Self::Kafka => "radio",
            Self::Package => "box",
        }
    }

    pub fn empty_body(self) -> ItemBody {
        match self {
            Self::Spec => ItemBody::Spec(Spec::default()),
            Self::Flow => ItemBody::Flow(Flow::starter()),
            Self::Mock => ItemBody::Mock(Mock::default()),
            Self::Simulation => ItemBody::Simulation(Simulation::default()),
            Self::Dataset => ItemBody::Dataset(Dataset::starter()),
            Self::DataRequest => ItemBody::DataRequest(DataRequest::default()),
            Self::AiRequest => ItemBody::AiRequest(AiRequest::default()),
            Self::Kafka => ItemBody::Kafka(KafkaRequest::default()),
            Self::Package => ItemBody::Package(Package::default()),
        }
    }
}

impl Item {
    pub fn new(name: impl Into<String>, body: ItemBody) -> Self {
        Self { id: Uuid::new_v4(), name: name.into(), owner: String::new(), updated_at: Utc::now(), body }
    }

    /// `None` for items without a page of their own, such as comments.
    pub fn kind(&self) -> Option<ItemKind> {
        Some(match self.body {
            ItemBody::Spec(_) => ItemKind::Spec,
            ItemBody::Flow(_) => ItemKind::Flow,
            ItemBody::Mock(_) => ItemKind::Mock,
            ItemBody::Simulation(_) => ItemKind::Simulation,
            ItemBody::Dataset(_) => ItemKind::Dataset,
            ItemBody::DataRequest(_) => ItemKind::DataRequest,
            ItemBody::AiRequest(_) => ItemKind::AiRequest,
            ItemBody::Kafka(_) => ItemKind::Kafka,
            ItemBody::Package(_) => ItemKind::Package,
            _ => return None,
        })
    }

    /// Copy for other people: without passwords, keys and results that belong to this computer.
    pub fn shared(&self) -> Self {
        let mut item = self.clone();
        // A variable such as {{db_password}} may be shared, a typed secret may not.
        let hide = |s: &mut String| {
            if !(s.contains("{{") && s.contains("}}")) {
                s.clear();
            }
        };
        match &mut item.body {
            ItemBody::DataRequest(d) => hide(&mut d.password),
            ItemBody::Kafka(k) => hide(&mut k.password),
            ItemBody::Integration(i) => hide(&mut i.secret),
            ItemBody::Simulation(s) => s.runs.clear(),
            _ => {}
        }
        item
    }

    /// Puts back what [`Item::shared`] took out.
    fn with_local_secrets(mut self, local: &Self) -> Self {
        let keep = |new: &mut String, old: &String| {
            if new.is_empty() {
                new.clone_from(old);
            }
        };
        match (&mut self.body, &local.body) {
            (ItemBody::DataRequest(n), ItemBody::DataRequest(o)) => keep(&mut n.password, &o.password),
            (ItemBody::Kafka(n), ItemBody::Kafka(o)) => keep(&mut n.password, &o.password),
            (ItemBody::Integration(n), ItemBody::Integration(o)) => keep(&mut n.secret, &o.secret),
            (ItemBody::Simulation(n), ItemBody::Simulation(o)) => n.runs.clone_from(&o.runs),
            _ => {}
        }
        self
    }
}

// ------------------------------------------------------------------ Bodies

/// OpenAPI document edited in PutMan.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Spec {
    pub text: String,
    /// Collection made from this spec.
    pub collection_id: Option<Uuid>,
    /// Text the collection was last matched with.
    pub synced_text: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Flow {
    pub blocks: Vec<Block>,
    pub links: Vec<Link>,
    /// Path under which the flow answers while it is deployed.
    pub path: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Block {
    pub id: Uuid,
    pub x: f64,
    pub y: f64,
    #[serde(flatten)]
    pub kind: BlockKind,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "block", rename_all = "snake_case")]
pub enum BlockKind {
    Start,
    Request { request_id: Option<Uuid> },
    /// JSON or text handed on as it is.
    Value { text: String },
    /// Path into the incoming value, such as `body.items[0].id`.
    Select { path: String },
    /// JavaScript expression over `value`.
    Evaluate { code: String },
    /// Goes on through "true" or "false".
    Condition { code: String },
    /// Runs what follows once for every element of a list.
    ForEach,
    Delay { ms: u64 },
    Log,
    /// Shows its value, and is the answer of a deployed flow.
    Output,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Link {
    pub from: Uuid,
    /// Port of `from`: "out", "true", "false" or "fail".
    pub port: String,
    pub to: Uuid,
}

impl Flow {
    fn starter() -> Self {
        let block = Block { id: Uuid::new_v4(), x: 60.0, y: 120.0, kind: BlockKind::Start };
        Self { blocks: vec![block], links: Vec::new(), path: String::new() }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Mock {
    pub collection_id: Option<Uuid>,
    /// Answers written by hand or taken from History.
    pub routes: Vec<MockAnswer>,
    pub scenarios: Vec<Scenario>,
    /// Scenario in force; `None` uses the default answers.
    pub active: Option<Uuid>,
    pub port: u16,
    pub delay_ms: u64,
}

impl Default for Mock {
    fn default() -> Self {
        Self { collection_id: None, routes: Vec::new(), scenarios: Vec::new(), active: None, port: 4010, delay_ms: 0 }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct MockAnswer {
    pub id: Uuid,
    pub method: String,
    pub path: String,
    /// Conditions, see `MockRoute::when`.
    pub when: Vec<(String, String)>,
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: String,
    pub delay_ms: u64,
    /// Share of requests that fail with 503, in percent.
    pub fail_percent: u8,
}

impl Default for MockAnswer {
    fn default() -> Self {
        Self {
            id: Uuid::new_v4(),
            method: "GET".into(),
            path: "/".into(),
            when: Vec::new(),
            status: 200,
            headers: vec![("Content-Type".into(), "application/json".into())],
            body: "{}".into(),
            delay_ms: 0,
            fail_percent: 0,
        }
    }
}

/// Answers that replace the default ones while the scenario is active.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Scenario {
    pub id: Uuid,
    pub name: String,
    pub description: String,
    pub answers: Vec<MockAnswer>,
}

impl Default for Scenario {
    fn default() -> Self {
        Self { id: Uuid::new_v4(), name: String::new(), description: String::new(), answers: Vec::new() }
    }
}

/// Runs a collection against a mock with one scenario in force.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Simulation {
    pub mock_id: Option<Uuid>,
    pub scenario: Option<Uuid>,
    pub collection_id: Option<Uuid>,
    /// Collection variable that holds the base address; it is pointed at the mock.
    pub url_variable: String,
    /// Past runs, newest first. Stay on this computer.
    pub runs: Vec<SimulationRun>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SimulationRun {
    pub id: Uuid,
    pub at: DateTime<Utc>,
    pub scenario: String,
    pub passed: usize,
    pub failed: usize,
    pub duration_ms: u64,
    pub log: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Dataset {
    pub description: String,
    pub columns: Vec<String>,
    pub rows: Vec<Vec<String>>,
    /// Where the rows came from, for display.
    pub source: String,
}

/// Marks a dataset where the runner expects the path of a data file.
pub const DATASET_PREFIX: &str = "dataset:";

impl Dataset {
    fn starter() -> Self {
        Self {
            columns: vec!["name".into(), "value".into()],
            rows: vec![vec![String::new(); 2]],
            ..Default::default()
        }
    }

    /// Rows as the Collection Runner wants them. Rows without any value are left out.
    pub fn iterations(&self) -> Vec<HashMap<String, String>> {
        self.rows
            .iter()
            .filter(|r| r.iter().any(|v| !v.is_empty()))
            .map(|r| self.columns.iter().cloned().zip(r.iter().cloned()).filter(|(c, _)| !c.is_empty()).collect())
            .collect()
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct DataRequest {
    pub source: DataSource,
    /// Database file of SQLite, or the server.
    pub host: String,
    pub port: String,
    pub database: String,
    pub user: String,
    pub password: String,
    pub query: String,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DataSource {
    /// Datasets of this workspace, one table each.
    #[default]
    Datasets,
    Sqlite,
    Postgres,
    Mysql,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AiRequest {
    pub provider: String,
    pub model: String,
    pub system: String,
    pub messages: Vec<AiMessage>,
    /// Message being written.
    pub prompt: String,
    pub temperature: Option<f64>,
    pub max_tokens: u32,
    /// Empty leaves it to the model.
    pub effort: String,
}

impl Default for AiRequest {
    fn default() -> Self {
        Self {
            provider: "anthropic".into(),
            model: "claude-opus-5-6".into(),
            system: String::new(),
            messages: Vec::new(),
            prompt: String::new(),
            temperature: None,
            max_tokens: 16_000,
            effort: String::new(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AiMessage {
    /// "user" or "assistant".
    pub role: String,
    pub text: String,
    #[serde(default)]
    pub note: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct KafkaRequest {
    pub brokers: String,
    pub tls: bool,
    /// "none", "plain", "scram-sha-256" or "scram-sha-512".
    pub auth: String,
    pub user: String,
    pub password: String,
    pub topic: String,
    /// Consumer mode; otherwise the request sends messages.
    pub consume: bool,
    pub from_start: bool,
    pub partition: Option<i32>,
    pub key: String,
    pub value: String,
    pub headers: Vec<(String, String)>,
}

impl Default for KafkaRequest {
    fn default() -> Self {
        Self {
            brokers: "localhost:9092".into(),
            tls: false,
            auth: "none".into(),
            user: String::new(),
            password: String::new(),
            topic: String::new(),
            consume: false,
            from_start: false,
            partition: None,
            key: String::new(),
            value: String::new(),
            headers: Vec::new(),
        }
    }
}

/// Script code used by several requests: `pm.require("name")`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Package {
    pub description: String,
    pub code: String,
}

/// Comments on one collection, folder, request or example.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Thread {
    pub target: Uuid,
    /// Text the comment is about, when some was selected.
    #[serde(default)]
    pub quote: String,
    pub messages: Vec<Comment>,
    #[serde(default)]
    pub resolved: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Comment {
    pub id: Uuid,
    pub author: String,
    pub at: DateTime<Utc>,
    pub text: String,
    #[serde(default)]
    pub edited: bool,
}

/// Overview page of the workspace.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Overview {
    pub summary: String,
    pub description: String,
    pub tags: Vec<String>,
    /// Pinned collections and items.
    pub pinned: Vec<Uuid>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Governance {
    /// Built-in rules that are switched off.
    pub off: BTreeSet<String>,
    /// Rules reported as errors instead of warnings, and the other way round.
    pub severity: BTreeMap<String, String>,
    pub custom: Vec<CustomRule>,
    /// Extra patterns of the secret scanner.
    pub secret_patterns: Vec<CustomRule>,
    /// Findings someone marked as harmless.
    pub ignored: BTreeSet<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct CustomRule {
    pub name: String,
    /// What is checked: "url", "name", "description", "header" or "body".
    pub field: String,
    pub pattern: String,
    /// The text must match; otherwise it must not.
    pub required: bool,
}

/// Outgoing connection to another service.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Integration {
    /// Key in `integrations::SERVICES`.
    pub service: String,
    pub url: String,
    /// Token or key the service asks for.
    pub secret: String,
    /// Keys of `integrations::EVENTS`.
    pub events: BTreeSet<String>,
    pub enabled: bool,
}

// ------------------------------------------------------------------ Storage

const DIR: &str = "items";
/// Ids known to be in the shared repository. Tells "deleted here" from "new there".
const SYNCED: &str = "synced.json";

fn file_of(dir: &Path, id: Uuid) -> PathBuf {
    dir.join(format!("{id}.json"))
}

fn read_dir(dir: &Path) -> Vec<Item> {
    let Ok(entries) = fs::read_dir(dir) else { return Vec::new() };
    let mut items: Vec<Item> = entries
        .flatten()
        .filter(|e| e.path().extension().is_some_and(|x| x == "json") && e.file_name() != SYNCED)
        .filter_map(|e| serde_json::from_str(&fs::read_to_string(e.path()).ok()?).ok())
        .collect();
    items.sort_by_key(|i| (i.name.to_lowercase(), i.id));
    items
}

pub fn load(root: &Path) -> Vec<Item> {
    read_dir(&root.join(DIR))
}

pub fn save(root: &Path, item: &Item) -> Result<(), String> {
    let dir = root.join(DIR);
    fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let text = serde_json::to_string_pretty(item).map_err(|e| e.to_string())?;
    write_atomic(&file_of(&dir, item.id), &text)
}

pub fn remove(root: &Path, id: Uuid) -> Result<(), String> {
    match fs::remove_file(file_of(&root.join(DIR), id)) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.to_string()),
        _ => Ok(()),
    }
}

#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
struct Synced {
    repo: PathBuf,
    ids: BTreeSet<Uuid>,
}

fn synced(root: &Path) -> Synced {
    fs::read_to_string(root.join(DIR).join(SYNCED)).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
}

fn set_synced(root: &Path, repo: &Path, ids: BTreeSet<Uuid>) -> Result<(), String> {
    let now = Synced { repo: repo.to_path_buf(), ids };
    if now == synced(root) || (now.ids.is_empty() && !root.join(DIR).is_dir()) {
        return Ok(());
    }
    fs::create_dir_all(root.join(DIR)).map_err(|e| e.to_string())?;
    write_atomic(&root.join(DIR).join(SYNCED), &serde_json::to_string(&now).map_err(|e| e.to_string())?)
}

/// Writes the local items into the repository `clone`, without their secrets.
pub fn export_to(root: &Path, clone: &Path) -> Result<(), String> {
    let (local, shared_dir) = (load(root), clone.join(DIR));
    let there: Vec<Item> = read_dir(&shared_dir);
    let known = synced(root).ids;
    if local.is_empty() && there.is_empty() {
        return Ok(());
    }
    fs::create_dir_all(&shared_dir).map_err(|e| e.to_string())?;
    for item in local.iter().filter(|i| i.body != ItemBody::Unknown) {
        let shared = item.shared();
        if there.iter().any(|t| *t == shared) {
            continue;
        }
        let text = serde_json::to_string_pretty(&shared).map_err(|e| e.to_string())?;
        fs::write(file_of(&shared_dir, item.id), text + "\n").map_err(|e| e.to_string())?;
    }
    for gone in there.iter().filter(|t| t.body != ItemBody::Unknown && known.contains(&t.id) && !local.iter().any(|l| l.id == t.id)) {
        fs::remove_file(file_of(&shared_dir, gone.id)).map_err(|e| e.to_string())?;
    }
    set_synced(root, clone, read_dir(&shared_dir).iter().map(|i| i.id).collect())
}

/// Takes over the items of the repository, keeping local secrets and items not shared yet.
pub fn import_from(root: &Path, clone: &Path) -> Result<(), String> {
    let (local, there, known) = (load(root), read_dir(&clone.join(DIR)), synced(root).ids);
    for item in &there {
        let old = local.iter().find(|l| l.id == item.id);
        let merged = old.map_or_else(|| item.clone(), |l| item.clone().with_local_secrets(l));
        if item.body != ItemBody::Unknown && old != Some(&merged) {
            save(root, &merged)?;
        }
    }
    for gone in local.iter().filter(|l| known.contains(&l.id) && !there.iter().any(|t| t.id == l.id)) {
        remove(root, gone.id)?;
    }
    set_synced(root, clone, there.iter().map(|i| i.id).collect())
}

/// Before `clone` is opened: sets the items of another repository aside. Items that were never
/// shared come along.
pub fn set_aside(root: &Path, clone: &Path) -> Result<(), String> {
    let last = synced(root);
    if last.ids.is_empty() || last.repo == clone {
        return Ok(());
    }
    let to = root.join(format!("items-before-{}", Utc::now().format("%Y%m%d-%H%M%S")));
    fs::rename(root.join(DIR), to).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder() -> PathBuf {
        let dir = std::env::temp_dir().join(format!("putman-items-{}", Uuid::new_v4()));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn names(root: &Path) -> Vec<String> {
        load(root).into_iter().map(|i| i.name).collect()
    }

    #[test]
    fn every_kind_is_stored() {
        let root = folder();
        for kind in ItemKind::ALL {
            let item = Item::new(kind.key(), kind.empty_body());
            save(&root, &item).unwrap();
            assert_eq!(item.kind(), Some(kind));
            assert!(load(&root).contains(&item));
        }
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn two_people_share_items() {
        let (ann, bob, repo) = (folder(), folder(), folder());
        let query = DataRequest { password: "hush".into(), query: "select 1".into(), ..Default::default() };
        let a = Item::new("a", ItemBody::DataRequest(query));
        let b = Item::new("b", ItemKind::Spec.empty_body());
        save(&ann, &a).unwrap();
        export_to(&ann, &repo).unwrap();
        assert!(!fs::read_to_string(file_of(&repo.join(DIR), a.id)).unwrap().contains("hush"));

        // Someone new does not wipe what is already there.
        save(&bob, &b).unwrap();
        export_to(&bob, &repo).unwrap();
        import_from(&bob, &repo).unwrap();
        assert_eq!(names(&bob), ["a", "b"]);
        import_from(&ann, &repo).unwrap();
        assert_eq!(load(&ann)[0], a, "the password stays");

        // A deletion reaches the other side and does not come back.
        remove(&bob, a.id).unwrap();
        export_to(&bob, &repo).unwrap();
        export_to(&ann, &repo).unwrap_or_default();
        fs::remove_file(file_of(&repo.join(DIR), a.id)).ok();
        import_from(&ann, &repo).unwrap();
        assert_eq!(names(&ann), ["b"]);
        for dir in [ann, bob, repo] {
            fs::remove_dir_all(dir).unwrap();
        }
    }

    #[test]
    fn items_of_a_newer_version_are_not_lost() {
        let (root, repo) = (folder(), folder());
        fs::create_dir_all(repo.join(DIR)).unwrap();
        let id = Uuid::new_v4();
        let text = format!(r#"{{"id":"{id}","name":"x","updated_at":"2026-01-01T00:00:00Z","body":{{"kind":"hologram","z":1}}}}"#);
        fs::write(file_of(&repo.join(DIR), id), &text).unwrap();
        import_from(&root, &repo).unwrap();
        export_to(&root, &repo).unwrap();
        assert_eq!(fs::read_to_string(file_of(&repo.join(DIR), id)).unwrap(), text);
        for dir in [root, repo] {
            fs::remove_dir_all(dir).unwrap();
        }
    }
}
