//! Tables of text: CSV and JSON in, CSV out, and queries against SQLite, PostgreSQL and MySQL
//! through the command line program of each database.

use std::process::Stdio;
use std::time::Duration;

use serde_json::Value;
use tokio::io::AsyncWriteExt;
use tokio::process::Command;

use super::items::{DataRequest, DataSource, Dataset};

const TIMEOUT: Duration = Duration::from_secs(60);
/// Rows kept from a query.
const MAX_ROWS: usize = 10_000;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Table {
    pub columns: Vec<String>,
    pub rows: Vec<Vec<String>>,
}

/// Records of a CSV text. Quotes may hold separators, line breaks and `""`.
pub fn read_csv(text: &str, separator: char) -> Vec<Vec<String>> {
    let (mut records, mut record, mut cell) = (Vec::new(), Vec::new(), String::new());
    let mut quoted = false;
    let mut chars = text.trim_start_matches('\u{feff}').chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '"' if quoted && chars.peek() == Some(&'"') => {
                chars.next();
                cell.push('"');
            }
            '"' if quoted || cell.is_empty() => quoted = !quoted,
            '\r' if !quoted && chars.peek() == Some(&'\n') => {}
            '\n' if !quoted => {
                record.push(std::mem::take(&mut cell));
                records.push(std::mem::take(&mut record));
            }
            c if c == separator && !quoted => record.push(std::mem::take(&mut cell)),
            c => cell.push(c),
        }
    }
    if !cell.is_empty() || !record.is_empty() {
        record.push(cell);
        records.push(record);
    }
    records.retain(|r| r.len() > 1 || r.iter().any(|c| !c.is_empty()));
    records
}

impl Table {
    /// CSV with a header row, or a JSON array of objects.
    pub fn parse(text: &str) -> Result<Self, String> {
        let trimmed = text.trim_start_matches('\u{feff}').trim();
        if !trimmed.starts_with(['[', '{']) {
            let separator = if trimmed.lines().next().is_some_and(|l| l.contains('\t') && !l.contains(',')) { '\t' } else { ',' };
            return Self::from_records(read_csv(trimmed, separator)).ok_or_else(|| "There is no header row".into());
        }
        let value: Value = serde_json::from_str(trimmed).map_err(|e| format!("Not valid JSON: {e}"))?;
        // An answer often wraps its list: {"items": [...]}.
        let list = match &value {
            Value::Array(a) => a,
            Value::Object(o) => match o.values().find_map(Value::as_array) {
                Some(a) => a,
                None => return Err("The JSON holds no list".into()),
            },
            _ => return Err("The JSON holds no list".into()),
        };
        let mut table = Self::default();
        for v in list {
            let Value::Object(o) = v else { return Err("Every element of the list must be an object".into()) };
            let mut row = vec![String::new(); table.columns.len()];
            for (k, v) in o {
                let at = table.columns.iter().position(|c| c == k).unwrap_or_else(|| {
                    table.columns.push(k.clone());
                    row.push(String::new());
                    table.columns.len() - 1
                });
                row[at] = match v {
                    Value::Null => String::new(),
                    Value::String(s) => s.clone(),
                    other => other.to_string(),
                };
            }
            table.rows.push(row);
        }
        let width = table.columns.len();
        table.rows.iter_mut().for_each(|r| r.resize(width, String::new()));
        Ok(table)
    }

    fn from_records(records: Vec<Vec<String>>) -> Option<Self> {
        let mut records = records.into_iter();
        let columns = records.next()?;
        let width = columns.len();
        let rows = records
            .map(|mut r| {
                r.resize(width, String::new());
                r
            })
            .collect();
        Some(Self { columns, rows })
    }

    pub fn to_csv(&self) -> String {
        let cell = |c: &String| {
            if c.contains([',', '"', '\n', '\r']) { format!("\"{}\"", c.replace('"', "\"\"")) } else { c.clone() }
        };
        let line = |r: &Vec<String>| r.iter().map(cell).collect::<Vec<_>>().join(",") + "\n";
        std::iter::once(&self.columns).chain(&self.rows).map(line).collect()
    }
}

/// Table name of a dataset in a query: "Test users" becomes `test_users`.
pub fn table_name(name: &str) -> String {
    let mut out: String = name.trim().to_lowercase().chars().map(|c| if c.is_alphanumeric() { c } else { '_' }).collect();
    if out.is_empty() || out.starts_with(|c: char| c.is_ascii_digit()) {
        out.insert(0, '_');
    }
    out
}

fn quote_name(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}

/// SQL that creates the datasets as tables.
fn load_sql(datasets: &[(String, Dataset)]) -> String {
    let mut sql = String::from("BEGIN;\n");
    for (name, d) in datasets.iter().filter(|(_, d)| !d.columns.is_empty()) {
        let table = quote_name(&table_name(name));
        // NUMERIC keeps text as text, and compares numbers as numbers.
        let columns: Vec<String> = d
            .columns
            .iter()
            .enumerate()
            .map(|(i, c)| quote_name(if c.is_empty() { format!("column{}", i + 1) } else { c.clone() }.as_str()) + " NUMERIC")
            .collect();
        sql += &format!("CREATE TABLE IF NOT EXISTS {table} ({});\n", columns.join(", "));
        for row in &d.rows {
            let values: Vec<String> = row.iter().map(|v| format!("'{}'", v.replace('\0', "").replace('\'', "''"))).collect();
            sql += &format!("INSERT INTO {table} VALUES ({});\n", values.join(", "));
        }
    }
    sql + "COMMIT;\n"
}

/// Runs a query whose variables are already filled in.
pub async fn run(req: &DataRequest, datasets: &[(String, Dataset)]) -> Result<Table, String> {
    let query = req.query.trim();
    if query.is_empty() {
        return Err("Write a query first".into());
    }
    let query = format!("{}\n;\n", query.trim_end_matches(';'));
    let or = |s: &str, default: &str| if s.trim().is_empty() { default.to_string() } else { s.trim().to_string() };
    let (program, separator, mut cmd, input);
    match req.source {
        DataSource::Datasets | DataSource::Sqlite => {
            program = "sqlite3";
            separator = ',';
            cmd = tool(program);
            // Safe mode refuses dot commands that touch other files or start programs.
            cmd.args(["-safe", "-batch", "-bail", "-csv", "-header"]);
            if req.source == DataSource::Sqlite {
                let file = req.host.trim();
                if !std::path::Path::new(file).is_file() {
                    return Err(format!("The database file was not found: {file}"));
                }
                cmd.arg("--").arg(file);
                input = query;
            } else {
                input = load_sql(datasets) + &query;
            }
        }
        DataSource::Postgres => {
            if query.lines().any(|l| l.trim_start().starts_with('\\')) {
                return Err("psql commands that start with \\ are not supported. Use SQL.".into());
            }
            program = "psql";
            separator = ',';
            cmd = tool(program);
            cmd.args(["-X", "-q", "-w", "--csv", "-v", "ON_ERROR_STOP=1"]);
            cmd.args(["-h", &or(&req.host, "localhost"), "-p", &or(&req.port, "5432")]);
            cmd.args(["-U", &or(&req.user, "postgres"), "-d", &or(&req.database, "postgres")]);
            // `-c` keeps psql from reading commands inside the text.
            cmd.arg("-c").arg(query);
            cmd.env("PGPASSWORD", &req.password).env("PGCONNECT_TIMEOUT", "10");
            input = String::new();
        }
        DataSource::Mysql => {
            program = "mysql";
            separator = '\t';
            cmd = tool(program);
            // Binary mode switches off the client's own commands.
            cmd.args(["--batch", "--binary-mode", "--connect-timeout=10", "--default-character-set=utf8mb4"]);
            cmd.arg(format!("--host={}", or(&req.host, "127.0.0.1")));
            cmd.arg(format!("--port={}", or(&req.port, "3306")));
            cmd.arg(format!("--user={}", or(&req.user, "root")));
            if !req.database.trim().is_empty() {
                cmd.arg(format!("--database={}", req.database.trim()));
            }
            cmd.env("MYSQL_PWD", &req.password);
            input = query;
        }
    }
    let mut child = cmd
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .map_err(|e| match e.kind() {
            std::io::ErrorKind::NotFound => format!("The program “{program}” is not installed. Install it to query this database."),
            _ => format!("{program}: {e}"),
        })?;
    let stdin = child.stdin.take();
    // Written while the output is read, so neither side waits for the other.
    let write = async move {
        if let Some(mut stdin) = stdin {
            let _ = stdin.write_all(input.as_bytes()).await;
        }
    };
    let both = async { tokio::join!(write, child.wait_with_output()).1 };
    let out = tokio::time::timeout(TIMEOUT, both)
        .await
        .map_err(|_| format!("No answer after {} seconds", TIMEOUT.as_secs()))?
        .map_err(|e| e.to_string())?;
    if !out.status.success() {
        let text = String::from_utf8_lossy(&out.stderr);
        return Err(if text.trim().is_empty() { format!("{program} ended with {}", out.status) } else { text.trim().to_string() });
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let records = if separator == '\t' {
        text.lines().map(|l| l.split('\t').map(unescape_mysql).collect()).collect()
    } else {
        read_csv(&text, separator)
    };
    let mut table = Table::from_records(records).unwrap_or_default();
    table.rows.truncate(MAX_ROWS);
    Ok(table)
}

fn unescape_mysql(cell: &str) -> String {
    cell.replace("\\n", "\n").replace("\\t", "\t").replace("\\\\", "\\")
}

/// Apps opened from Finder do not see Homebrew's folders.
fn tool(name: &str) -> Command {
    let mut path = std::env::var("PATH").unwrap_or_default();
    if cfg!(unix) {
        for dir in ["/opt/homebrew/bin", "/usr/local/bin", "/opt/homebrew/opt/libpq/bin", "/usr/local/opt/libpq/bin"] {
            path.push(':');
            path.push_str(dir);
        }
    }
    let mut cmd = Command::new(name);
    cmd.env("PATH", path);
    cmd
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn csv_and_json_become_tables() {
        let t = Table::parse("id,name\r\n1,\"a \"\"b\"\", c\"\n2\n").unwrap();
        assert_eq!(t.columns, ["id", "name"]);
        assert_eq!(t.rows, [["1", "a \"b\", c"], ["2", ""]]);
        assert_eq!(Table::parse(&t.to_csv()).unwrap(), t);
        let t = Table::parse(r#"{"total":2,"items":[{"a":1},{"a":null,"b":[2]}]}"#).unwrap();
        assert_eq!(t.columns, ["a", "b"]);
        assert_eq!(t.rows, [["1", ""], ["", "[2]"]]);
        assert!(Table::parse("[1]").is_err());
    }

    #[tokio::test]
    async fn datasets_are_queried_as_tables() {
        if std::process::Command::new("sqlite3").arg("--version").output().is_err() {
            return;
        }
        let users = Dataset {
            columns: vec!["name".into(), "age".into()],
            rows: vec![vec!["O'Neil".into(), "9".into()], vec!["Ann".into(), "31".into()]],
            ..Default::default()
        };
        let sets = [("Test users".to_string(), users)];
        let ask = |q: &str| DataRequest { query: q.into(), ..Default::default() };
        let t = run(&ask("select name from test_users where age < 10;"), &sets).await.unwrap();
        assert_eq!(t.rows, [["O'Neil"]]);
        assert!(run(&ask("select nothing from test_users"), &sets).await.unwrap_err().contains("nothing"));
        assert!(run(&ask(".shell echo hi"), &sets).await.is_err());
    }
}
