//! Directory of public APIs, taken from APIs.guru and kept on disk for a week.

use std::path::Path;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::Value;

const LIST: &str = "https://api.apis.guru/v2/list.json";
const FILE: &str = "public-apis.json";
const KEEP: Duration = Duration::from_secs(7 * 24 * 3600);

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PublicApi {
    /// Name in the directory, such as "github.com" or "amazonaws.com:s3".
    pub id: String,
    pub title: String,
    pub description: String,
    pub categories: Vec<String>,
    pub version: String,
    /// OpenAPI document.
    pub spec: String,
    /// Documentation of the maker.
    pub docs: String,
    /// Year and month.
    pub updated: String,
}

fn parse(list: &Value) -> Vec<PublicApi> {
    let mut out: Vec<PublicApi> = list.as_object().into_iter().flatten().filter_map(|(id, api)| read(id, api)).collect();
    out.sort_by_key(|a| a.title.to_lowercase());
    out
}

fn read(id: &str, api: &Value) -> Option<PublicApi> {
    let versions = api["versions"].as_object()?;
    let version = api["preferred"].as_str().filter(|p| versions.contains_key(*p)).or_else(|| versions.keys().last().map(String::as_str))?;
    let v = &versions[version];
    let text = |v: &Value| v.as_str().unwrap_or_default().trim().to_string();
    let https = |v: &Value| Some(text(v)).filter(|u| u.starts_with("https://") || u.starts_with("http://")).unwrap_or_default();
    let info = &v["info"];
    let docs = [&v["externalDocs"]["url"], &info["contact"]["url"], &info["x-origin"][0]["url"]].into_iter().map(https).find(|u| !u.is_empty()).unwrap_or_default();
    Some(PublicApi {
        id: id.into(),
        title: Some(text(&info["title"])).filter(|t| !t.is_empty()).unwrap_or_else(|| id.into()),
        description: text(&info["description"]).chars().take(4000).collect(),
        categories: info["x-apisguru-categories"].as_array().into_iter().flatten().filter_map(Value::as_str).map(|c| c.replace('_', " ")).collect(),
        version: version.into(),
        spec: Some(https(&v["swaggerUrl"])).filter(|s| !s.is_empty())?,
        docs,
        updated: text(&v["updated"]).chars().take(7).collect(),
    })
}

/// Reads the directory, from disk when it is recent or when there is no network.
pub async fn load(folder: &Path, fresh: bool) -> Result<Vec<PublicApi>, String> {
    let file = folder.join(FILE);
    let saved = || -> Option<Vec<PublicApi>> { serde_json::from_str(&std::fs::read_to_string(&file).ok()?).ok() };
    let is_recent = std::fs::metadata(&file).and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok()).is_some_and(|age| age < KEEP);
    if is_recent && !fresh {
        if let Some(list) = saved().filter(|l| !l.is_empty()) {
            return Ok(list);
        }
    }
    let answer = async {
        let text = get(LIST).await?;
        let list = tokio::task::spawn_blocking(move || serde_json::from_str::<Value>(&text).map(|v| parse(&v))).await.map_err(|e| e.to_string())?;
        list.map_err(|_| "The directory answered something unexpected.".to_string())
    }
    .await;
    match answer {
        Ok(list) => {
            if let Ok(json) = serde_json::to_string(&list) {
                let _ = super::schedule::write_atomic(&file, &json);
            }
            Ok(list)
        }
        Err(e) => saved().filter(|l| !l.is_empty()).ok_or(e),
    }
}

pub async fn get(url: &str) -> Result<String, String> {
    let client = reqwest::Client::builder().timeout(Duration::from_secs(60)).user_agent("PutMan").build().map_err(|e| e.to_string())?;
    let answer = client.get(url).send().await.map_err(|e| format!("Could not reach the directory: {e}"))?;
    if !answer.status().is_success() {
        return Err(format!("The directory answered {}.", answer.status()));
    }
    answer.text().await.map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_preferred_version_is_read() {
        let list = serde_json::json!({
            "b.com": { "preferred": "2", "versions": {
                "1": { "swaggerUrl": "https://x/1.json", "info": { "title": "Old" } },
                "2": { "swaggerUrl": "https://x/2.json", "updated": "2024-05-01T00:00:00Z", "info": { "title": "Bee", "x-apisguru-categories": ["open_data"], "contact": { "url": "javascript:alert(1)" } } }
            } },
            "a.com": { "preferred": "9", "versions": { "1": { "swaggerUrl": "https://x/a.json", "info": {} } } },
            "broken": { "versions": {} }
        });
        let apis = parse(&list);
        assert_eq!(apis.iter().map(|a| a.title.as_str()).collect::<Vec<_>>(), ["a.com", "Bee"]);
        assert_eq!((apis[1].spec.as_str(), apis[1].updated.as_str(), apis[1].docs.as_str()), ("https://x/2.json", "2024-05", ""));
        assert_eq!(apis[1].categories, ["open data"]);
    }
}
