//! Zero-Cloud Interactive Static API Documentation Exporter.
//! Compiles any PutMan collection into a single, self-contained page with a tree of folders,
//! search, snippets in several languages and saved examples.

use std::collections::HashMap;

use crate::core::cloud_sync::looks_like_secret_key;
use crate::core::codegen::generate_snippet_resolved;
use crate::core::collection::{Collection, CollectionItem};
use crate::core::environment::Environment;
use crate::core::markdown::to_html;
use crate::core::request::{AuthType, BodyMode, KeyValue, RequestDraft, RequestProtocol};
use crate::core::variables::VariableContext;

/// How a documentation page is made.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct DocOptions {
    /// Name of an environment and the values that take the place of its variables.
    pub environment: Option<(String, HashMap<String, String>)>,
    /// Snippet language shown first.
    pub language: String,
}

/// Languages every page offers.
const LANGUAGES: [&str; 5] = ["cURL", "JavaScript fetch", "Python (requests)", "Rust (reqwest)", "Go net/http"];

/// Shared values of an environment that may appear on a page others can open. A person's own
/// values and everything that looks like a secret stay out, so `{{name}}` is shown for them.
pub fn public_values(env: &Environment) -> HashMap<String, String> {
    env.values
        .iter()
        .filter(|v| v.enabled && !v.key.is_empty() && !v.initial_value.is_empty())
        .filter(|v| !looks_like_secret_key(&v.key) && !v.initial_value.starts_with("secret://"))
        .map(|v| (v.key.clone(), v.initial_value.clone()))
        .collect()
}

/// Compiles a collection into a standalone HTML file string.
pub fn generate_static_doc_html(collection: &Collection) -> String {
    doc_html(collection, &DocOptions::default())
}

fn table(title: &str, rows: &[KeyValue], fill: &dyn Fn(&str) -> String) -> String {
    let rows: String = rows
        .iter()
        .filter(|r| !r.key.trim().is_empty())
        .map(|r| {
            let off = if r.enabled { "" } else { " <small>optional</small>" };
            format!("<tr><td><code>{}</code>{off}</td><td>{}</td><td>{}</td></tr>", html_escape(&r.key), html_escape(&fill(&r.value)), to_html(&r.description))
        })
        .collect();
    if rows.is_empty() {
        return String::new();
    }
    format!("<h4>{title}</h4><table class=\"rows\"><thead><tr><th>Key</th><th>Value</th><th>Description</th></tr></thead><tbody>{rows}</tbody></table>")
}

fn block(title: &str, text: &str) -> String {
    if text.trim().is_empty() {
        return String::new();
    }
    format!("<h4>{title}</h4><pre><code>{}</code></pre>", html_escape(text))
}

fn body_html(r: &RequestDraft, fill: &dyn Fn(&str) -> String) -> String {
    match r.body_mode {
        BodyMode::None => String::new(),
        BodyMode::Urlencoded => table("Body (urlencoded)", &r.body_urlencoded, fill),
        BodyMode::FormData => {
            let rows: Vec<KeyValue> = r
                .body_formdata
                .iter()
                .map(|f| KeyValue { key: f.key.clone(), value: if f.is_file { "File".into() } else { f.value.clone() }, enabled: f.enabled, description: String::new() })
                .collect();
            table("Body (form-data)", &rows, fill)
        }
        BodyMode::Graphql => block("GraphQL query", &r.graphql_query) + &block("GraphQL variables", &fill(&r.graphql_variables)),
        BodyMode::Binary => "<h4>Body</h4><p>A file</p>".into(),
        _ => block("Body", &fill(&r.body)),
    }
}

struct Page<'a> {
    fill: &'a dyn Fn(&str) -> String,
    context: VariableContext,
    languages: Vec<&'a str>,
    first: usize,
    nav: String,
    main: String,
}

impl Page<'_> {
    fn walk(&mut self, items: &[CollectionItem], depth: usize) {
        for item in items {
            match item {
                CollectionItem::Folder(f) => {
                    let (id, name) = (f.id.simple(), html_escape(if f.name.is_empty() { "Folder" } else { &f.name }));
                    self.nav.push_str(&format!("<details open><summary><a href=\"#f{id}\">{name}</a></summary><div>"));
                    self.main.push_str(&format!("<section id=\"f{id}\" class=\"folder\"><h2>{name}</h2>{}</section>", to_html(&f.description)));
                    self.walk(&f.items, depth + 1);
                    self.nav.push_str("</div></details>");
                }
                CollectionItem::Request(r) => self.request(r),
            }
        }
    }

    fn request(&mut self, r: &RequestDraft) {
        let id = r.id.simple();
        let name = html_escape(if r.name.is_empty() { "Untitled Request" } else { &r.name });
        let method = match r.protocol {
            RequestProtocol::Http => r.method.as_str().to_string(),
            other => other.to_string(),
        };
        let class = method.to_ascii_lowercase().replace(|c: char| !c.is_ascii_alphanumeric(), "");
        let method = html_escape(&method);
        self.nav.push_str(&format!("<a class=\"req\" href=\"#r{id}\"><b class=\"m m-{class}\">{method}</b><span>{name}</span></a>"));
        let fill = self.fill;
        let mut out = format!(
            "<section id=\"r{id}\"><h3><b class=\"m m-{class}\">{method}</b> {name}</h3><p class=\"url\">{}</p>{}",
            html_escape(&fill(&r.url)),
            to_html(&r.description)
        );
        if !matches!(r.auth.auth_type, AuthType::NoAuth | AuthType::Inherit) {
            out.push_str(&format!("<h4>Authorization</h4><p>{}</p>", html_escape(&format!("{:?}", r.auth.auth_type))));
        }
        out.push_str(&table("Path variables", &r.path_params, fill));
        out.push_str(&table("Query parameters", &r.params, fill));
        out.push_str(&table("Headers", &r.headers, fill));
        out.push_str(&body_html(r, fill));
        if r.protocol == RequestProtocol::Http {
            out.push_str("<h4>Example request</h4>");
            for (i, l) in self.languages.iter().enumerate() {
                let hidden = if i == self.first { "" } else { " hidden" };
                let code = html_escape(&generate_snippet_resolved(l, r, Some(&self.context)));
                out.push_str(&format!("<div class=\"code\" data-lang=\"{i}\"{hidden}><button onclick=\"copyCode(this)\">Copy</button><pre><code>{code}</code></pre></div>"));
            }
        }
        for e in &r.examples {
            out.push_str(&format!(
                "<details class=\"example\"><summary><b class=\"s s-{}\">{}</b> {}</summary>{}<pre><code>{}</code></pre></details>",
                e.status / 100,
                e.status,
                html_escape(&e.name),
                to_html(&e.description),
                html_escape(&e.body)
            ));
        }
        out.push_str("</section>");
        self.main.push_str(&out);
    }
}

const STYLE: &str = r#"
:root{--bg:#fff;--side:#f9f9f9;--line:#e6e6e6;--text:#212121;--soft:#6b6b6b;--code:#f4f5f6;--link:#0265d2}
@media (prefers-color-scheme:dark){:root{--bg:#212121;--side:#262626;--line:#3b3b3b;--text:#ededed;--soft:#a6a6a6;--code:#2b2b2b;--link:#58a6ff}}
*{box-sizing:border-box}
body{margin:0;display:flex;height:100vh;font:14px/1.6 -apple-system,BlinkMacSystemFont,"Segoe UI",Roboto,sans-serif;background:var(--bg);color:var(--text)}
nav{width:300px;flex-shrink:0;overflow:auto;padding:16px;background:var(--side);border-right:1px solid var(--line)}
nav h1{font-size:16px;margin:0 0 12px}
nav input{width:100%;padding:6px 8px;margin-bottom:12px;border:1px solid var(--line);border-radius:4px;background:var(--bg);color:inherit}
nav a{color:inherit;text-decoration:none}
nav a:hover{text-decoration:underline}
nav details>div{padding-left:12px}
nav summary{cursor:pointer;padding:4px 0;font-weight:600}
.req{display:flex;gap:8px;padding:4px 0;align-items:baseline}
.req span{overflow:hidden;text-overflow:ellipsis;white-space:nowrap}
main{flex:1;overflow:auto;padding:24px 40px 80px;scroll-behavior:smooth}
main>*{max-width:900px}
header{display:flex;gap:12px;align-items:center;flex-wrap:wrap;color:var(--soft)}
select,button{font:inherit;padding:3px 8px;border:1px solid var(--line);border-radius:4px;background:var(--bg);color:inherit}
section{padding:24px 0;border-top:1px solid var(--line)}
h2,h3{margin:0 0 8px}h4{margin:20px 0 6px}
.m{font:600 11px ui-monospace,Menlo,monospace;color:var(--soft)}
.m-get{color:#007f31}.m-post{color:#ad7a03}.m-put{color:#0053b8}.m-patch{color:#623497}.m-delete{color:#8e1a10}
@media (prefers-color-scheme:dark){.m-get{color:#6bdd9a}.m-post{color:#ffe47e}.m-put{color:#74aef6}.m-patch{color:#c0a8e1}.m-delete{color:#f79a8e}}
.url{font-family:ui-monospace,Menlo,monospace;font-size:13px;padding:8px 12px;background:var(--code);border-radius:4px;overflow-wrap:anywhere}
pre{background:var(--code);padding:12px;border-radius:4px;overflow:auto;font-size:12px;line-height:1.5}
code{font-family:ui-monospace,Menlo,monospace;font-size:12px}
table{border-collapse:collapse;width:100%}th,td{text-align:left;padding:6px 8px;border:1px solid var(--line);vertical-align:top}td p{margin:0}
th{color:var(--soft);font-weight:600}
a{color:var(--link)}ul{padding-left:20px}.numbered{list-style:none}
.code{position:relative}.code button{position:absolute;right:8px;top:8px}
.example{margin-top:8px}.example summary{cursor:pointer}.s-2{color:#007f31}.s-4,.s-5{color:#c0392b}
@media (max-width:760px){body{display:block;height:auto}nav{width:auto;max-height:40vh}main{padding:16px}}
"#;

const SCRIPT: &str = r#"
function setLang(v){document.querySelectorAll('.code').forEach(e=>{e.hidden=e.dataset.lang!==v})}
function find(q){q=q.toLowerCase();document.querySelectorAll('.req').forEach(e=>{e.style.display=e.textContent.toLowerCase().includes(q)?'':'none'})}
function copyCode(b){const t=b.nextElementSibling.textContent;const a=document.createElement('textarea');a.value=t;document.body.append(a);a.select();document.execCommand('copy');a.remove();b.textContent='Copied';setTimeout(()=>{b.textContent='Copy'},1500)}
"#;

pub fn doc_html(collection: &Collection, options: &DocOptions) -> String {
    let mut context = VariableContext { collection: collection.variables_map(), ..Default::default() };
    context.collection.retain(|k, v| !looks_like_secret_key(k) && !v.starts_with("secret://"));
    let environment = options.environment.as_ref();
    if let Some((_, values)) = environment {
        context.environment = values.clone();
    }
    // Without an environment the names of the variables say more than half of their values.
    let known = if environment.is_some() { context } else { VariableContext::default() };
    let lookup = known.clone();
    let fill = move |t: &str| lookup.resolve_string(t);
    let mut languages: Vec<&str> = LANGUAGES.to_vec();
    if !options.language.is_empty() && !languages.contains(&options.language.as_str()) {
        languages.push(&options.language);
    }
    let first = languages.iter().position(|l| *l == options.language).unwrap_or(0);
    let picks: String = languages.iter().enumerate().map(|(i, l)| format!("<option value=\"{i}\"{}>{}</option>", if i == first { " selected" } else { "" }, html_escape(l))).collect();
    let mut page = Page { fill: &fill, context: known, languages, first, nav: String::new(), main: String::new() };
    page.walk(&collection.items, 0);
    let title = html_escape(&collection.name);
    let about = to_html(&collection.description);
    let env = environment.map(|(n, _)| format!("<span>Environment: {}</span>", html_escape(n))).unwrap_or_default();
    let (nav, main) = (page.nav, page.main);
    format!(
        "<!DOCTYPE html>\n<html lang=\"en\">\n<head>\n<meta charset=\"UTF-8\">\n<meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\n<title>{title} — API Documentation</title>\n<style>{STYLE}</style>\n</head>\n<body>\n<nav><h1>{title}</h1><input type=\"search\" placeholder=\"Search requests\" aria-label=\"Search requests\" oninput=\"find(this.value)\">{nav}</nav>\n<main><h1>{title}</h1><header><label>Language <select onchange=\"setLang(this.value)\">{picks}</select></label>{env}</header>{about}{main}</main>\n<script>{SCRIPT}</script>\n</body>\n</html>\n"
    )
}

/// Compiles a collection into a standalone interactive Swagger UI HTML file.
pub fn generate_swagger_ui_html(collection: &Collection) -> Result<String, crate::core::impex::ImpexError> {
    let openapi_json = crate::core::impex::export_openapi3(collection)?.replace("</", "<\\/");
    let escaped_title = html_escape(&collection.name);

    let html = format!(
        r#"<!DOCTYPE html>
<html lang="en">
<head>
  <meta charset="utf-8" />
  <meta name="viewport" content="width=device-width, initial-scale=1" />
  <title>{title} — Swagger UI</title>
  <link rel="stylesheet" href="https://unpkg.com/swagger-ui-dist@5/swagger-ui.css" />
  <style>
    body {{
      margin: 0;
      padding: 0;
      background: #0d1117;
      color: #c9d1d9;
      font-family: -apple-system, BlinkMacSystemFont, "Segoe UI", Roboto, Helvetica, Arial, sans-serif;
    }}
    .swagger-ui {{
      filter: invert(88%) hue-rotate(180deg);
    }}
    .swagger-ui .topbar {{
      display: none;
    }}
    .top-header {{
      background: #161b22;
      border-bottom: 1px solid #30363d;
      padding: 12px 24px;
      display: flex;
      align-items: center;
      justify-content: space-between;
    }}
    .top-header h1 {{
      margin: 0;
      font-size: 18px;
      color: #58a6ff;
      font-weight: 600;
      display: flex;
      align-items: center;
      gap: 8px;
    }}
    .top-header .tag {{
      background: #238636;
      color: #fff;
      font-size: 11px;
      font-weight: 700;
      padding: 2px 8px;
      border-radius: 12px;
      text-transform: uppercase;
      letter-spacing: 0.5px;
    }}
    .top-header .meta {{
      font-size: 12px;
      color: #8b949e;
    }}
  </style>
</head>
<body>
  <div class="top-header">
    <h1><span>⚡</span> {title} <span class="tag">OpenAPI 3.0</span></h1>
    <div class="meta">Exported from PutMan API Workbench</div>
  </div>
  <div id="swagger-ui"></div>
  <script src="https://unpkg.com/swagger-ui-dist@5/swagger-ui-bundle.js" crossorigin></script>
  <script src="https://unpkg.com/swagger-ui-dist@5/swagger-ui-standalone-preset.js" crossorigin></script>
  <script id="openapi-spec" type="application/json">
{openapi_json}
  </script>
  <script>
    window.onload = () => {{
      const spec = JSON.parse(document.getElementById('openapi-spec').textContent);
      window.ui = SwaggerUIBundle({{
        spec: spec,
        dom_id: '#swagger-ui',
        deepLinking: true,
        presets: [
          SwaggerUIBundle.presets.apis,
          SwaggerUIStandalonePreset
        ],
        plugins: [
          SwaggerUIBundle.plugins.DownloadUrl
        ],
        layout: "BaseLayout",
        defaultModelsExpandDepth: -1
      }});
    }};
  </script>
</body>
</html>
"#,
        title = escaped_title,
        openapi_json = openapi_json
    );

    Ok(html)
}

pub fn html_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::collection::Folder;

    #[test]
    fn test_generate_static_doc_html() {
        let mut col = Collection::new("Demo API");
        col.description = "Test Description".into();

        let mut folder = Folder::new("Authentication");
        let req = RequestDraft {
            name: "Get Users".into(),
            url: "https://api.example.com/users".into(),
            ..Default::default()
        };
        folder.items.push(CollectionItem::Request(req));
        col.items.push(CollectionItem::Folder(folder));

        let html = generate_static_doc_html(&col);
        assert!(html.contains("Demo API"));
        assert!(html.contains("Authentication"));
        assert!(html.contains("Get Users"));
        assert!(html.contains("https://api.example.com/users"));
        assert!(html.contains("cURL"));
        assert!(html.contains("reqwest"));
    }

    #[test]
    fn a_page_shows_notes_and_keeps_secrets_out() {
        let mut env = Environment::new("Live");
        env.values = vec![
            crate::core::EnvVar::new("host", "https://api.test"),
            crate::core::EnvVar::new("api_token", "abc123"),
            crate::core::EnvVar { initial_value: String::new(), ..crate::core::EnvVar::new("mine", "private") },
        ];
        let mut p = KeyValue::new("page", "1");
        p.description = "Page **number**".into();
        let mut col = Collection::new("A");
        col.items.push(CollectionItem::Request(RequestDraft {
            name: "List".into(),
            url: "{{host}}/x?t={{api_token}}&m={{mine}}".into(),
            params: vec![p],
            ..Default::default()
        }));
        let html = doc_html(&col, &DocOptions { environment: Some((env.name.clone(), public_values(&env))), language: "Go net/http".into() });
        assert!(html.contains("https://api.test/x") && html.contains("Page <strong>number</strong>"));
        assert!(html.contains("selected>Go net/http") && html.contains("Environment: Live"));
        assert!(!html.contains("abc123") && !html.contains("private"));
    }

    #[test]
    fn test_generate_swagger_ui_html() {
        let mut col = Collection::new("Petstore API");
        col.description = "Swagger UI Export Test".into();

        let req = RequestDraft {
            name: "List Pets".into(),
            url: "https://petstore.example.com/pets".into(),
            ..Default::default()
        };
        col.items.push(CollectionItem::Request(req));

        let html = generate_swagger_ui_html(&col).expect("swagger export");
        assert!(html.contains("Petstore API"));
        assert!(html.contains("SwaggerUIBundle"));
        assert!(html.contains("openapi-spec"));
        assert!(html.contains("/pets"));
    }
}
