//! cURL command → request. Reads what bash, Windows cmd and PowerShell users copy, also after a
//! single-line field has turned the line breaks into spaces.

use super::impex::ImpexError;
use super::request::{extract_url_query_params, AuthType, BodyMode, FormDataField, HttpMethod, KeyValue, RequestDraft};

#[derive(Clone, Copy, PartialEq, Debug)]
enum Shell {
    Bash,
    Cmd,
    PowerShell,
}

/// The command without a byte order mark or a copied prompt.
fn without_prompt(text: &str) -> &str {
    let t = text.trim_start_matches(|c: char| c.is_whitespace() || c == '\u{feff}');
    ["$ ", "# ", "> "].iter().find_map(|p| t.strip_prefix(p)).unwrap_or(t).trim_start()
}

/// The text starts with `curl` or `curl.exe`.
pub fn looks_like_curl(text: &str) -> bool {
    let t = without_prompt(text);
    let name = t.split(char::is_whitespace).next().unwrap_or_default();
    t.len() > name.len() && (name.eq_ignore_ascii_case("curl") || name.eq_ignore_ascii_case("curl.exe"))
}

/// `^` and `` ` `` join lines in cmd and PowerShell; both are plain characters inside quotes.
fn shell_of(s: &str) -> Shell {
    let (mut single, mut double) = (false, false);
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        let next = chars.peek().copied();
        match c {
            '\\' if !single => {
                chars.next();
            }
            '\'' if !double => single = !single,
            '"' if !single => double = !double,
            '^' if !single && !double && next.is_none_or(|n| n == '"' || n.is_whitespace()) => return Shell::Cmd,
            '`' if !single && !double && next.is_none_or(char::is_whitespace) => return Shell::PowerShell,
            _ => {}
        }
    }
    Shell::Bash
}

/// What cmd passes on: `^x` is `x`, and `^` at the end of a line joins it with the next one.
fn undo_carets(s: &str) -> String {
    let c: Vec<char> = s.replace("\r\n", "\n").chars().collect();
    let mut out = String::with_capacity(s.len());
    let mut quoted = false;
    let mut i = 0;
    while i < c.len() {
        if c[i] == '^' && !quoted {
            match c.get(i + 1) {
                // The character after a joined line is taken as it is, so an empty line is a line break.
                Some('\n') if c.get(i + 2) == Some(&'\n') => {
                    out.push('\n');
                    i += 3;
                }
                Some('\n') => i += 2,
                Some(n) if !n.is_whitespace() => {
                    out.push(*n);
                    i += 2;
                }
                _ => i += 1,
            }
            continue;
        }
        if c[i] == '"' && (i == 0 || c[i - 1] != '\\') {
            quoted = !quoted;
        }
        out.push(c[i]);
        i += 1;
    }
    out
}

/// `$'…'` from `start` (after the quote): the text and the index after the closing quote.
fn ansi_quoted(c: &[char], start: usize) -> (String, usize) {
    let mut out = String::new();
    let mut i = start;
    while i < c.len() && c[i] != '\'' {
        if c[i] != '\\' || i + 1 >= c.len() {
            out.push(c[i]);
            i += 1;
            continue;
        }
        let code = c[i + 1];
        i += 2;
        let digits = match code {
            'x' => 2,
            'u' => 4,
            'U' => 8,
            _ => 0,
        };
        if digits > 0 {
            let hex: String = c[i..].iter().take(digits).take_while(|h| h.is_ascii_hexdigit()).collect();
            i += hex.len();
            out.extend(u32::from_str_radix(&hex, 16).ok().and_then(char::from_u32));
            continue;
        }
        out.push(match code {
            'n' => '\n',
            'r' => '\r',
            't' => '\t',
            other => other,
        });
    }
    (out, i + 1)
}

fn words(text: &str) -> Vec<String> {
    let shell = shell_of(text);
    let text = if shell == Shell::Cmd { undo_carets(text) } else { text.replace("\r\n", "\n") };
    let c: Vec<char> = text.chars().collect();
    let mut out = Vec::new();
    let mut cur = String::new();
    // Set by quotes too, so that '' is an empty word.
    let mut started = false;
    let mut i = 0;
    while i < c.len() {
        let next = c.get(i + 1).copied();
        match c[i] {
            '\'' if shell != Shell::Cmd => {
                started = true;
                i += 1;
                while i < c.len() {
                    if c[i] == '\'' {
                        if shell == Shell::PowerShell && c.get(i + 1) == Some(&'\'') {
                            i += 1;
                        } else {
                            break;
                        }
                    }
                    cur.push(c[i]);
                    i += 1;
                }
                i += 1;
            }
            '$' if shell == Shell::Bash && next == Some('\'') => {
                started = true;
                let (part, end) = ansi_quoted(&c, i + 2);
                cur.push_str(&part);
                i = end;
            }
            '"' => {
                started = true;
                i += 1;
                while i < c.len() && c[i] != '"' {
                    let n = c.get(i + 1).copied();
                    match (shell, c[i], n) {
                        (Shell::Bash, '\\', Some('\n')) => i += 1,
                        (Shell::Bash, '\\', Some(n @ ('"' | '\\' | '$' | '`'))) | (_, '\\', Some(n @ ('"' | '\\'))) => {
                            cur.push(n);
                            i += 1;
                        }
                        (Shell::PowerShell, '\\', Some('`')) if c.get(i + 2) == Some(&'"') => {
                            cur.push('"');
                            i += 2;
                        }
                        (Shell::PowerShell, '`', Some(n)) => {
                            cur.push(match n {
                                'n' => '\n',
                                'r' => '\r',
                                't' => '\t',
                                other => other,
                            });
                            i += 1;
                        }
                        _ => cur.push(c[i]),
                    }
                    i += 1;
                }
                i += 1;
            }
            '\\' if shell == Shell::Bash => match next {
                None | Some('\n') => i += 2,
                // The line break after `\` became a space.
                Some(n) if n.is_whitespace() && (!started || c[i + 1..].iter().find(|x| !x.is_whitespace()) == Some(&'-')) => i += 1,
                Some(n) => {
                    started = true;
                    cur.push(n);
                    i += 2;
                }
            },
            '\\' if next == Some('"') => {
                started = true;
                cur.push('"');
                i += 2;
            }
            '`' if shell == Shell::PowerShell => {
                i += 1;
                if let Some(n) = next.filter(|n| !n.is_whitespace()) {
                    started = true;
                    cur.push(n);
                    i += 1;
                }
            }
            w if w.is_whitespace() => {
                if started {
                    out.push(std::mem::take(&mut cur));
                    started = false;
                }
                i += 1;
            }
            other => {
                started = true;
                cur.push(other);
                i += 1;
            }
        }
    }
    if started {
        out.push(cur);
    }
    out
}

/// Long name of a one-letter option that takes a value.
fn short_with_value(c: char) -> Option<&'static str> {
    Some(match c {
        'X' => "request",
        'H' => "header",
        'd' => "data",
        'F' => "form",
        'u' => "user",
        'b' => "cookie",
        'A' => "user-agent",
        'e' => "referer",
        'o' => "output",
        'm' => "max-time",
        'x' => "proxy",
        'c' | 'C' | 'D' | 'E' | 'K' | 'P' | 'Q' | 'r' | 't' | 'T' | 'U' | 'w' | 'y' | 'Y' | 'z' => "other",
        _ => return None,
    })
}

fn long_takes_value(name: &str) -> bool {
    matches!(
        name,
        "request" | "header" | "data" | "data-raw" | "data-ascii" | "data-binary" | "data-urlencode" | "json" | "form"
            | "form-string" | "user" | "cookie" | "user-agent" | "referer" | "url" | "oauth2-bearer" | "output" | "max-time"
            | "connect-timeout" | "proxy" | "proxy-user" | "proxy-header" | "noproxy" | "socks4" | "socks4a" | "socks5"
            | "socks5-hostname" | "cert" | "cert-type" | "key" | "key-type" | "pass" | "cacert" | "capath" | "crlfile"
            | "pinnedpubkey" | "ciphers" | "tls13-ciphers" | "tls-max" | "curves" | "cookie-jar" | "retry" | "retry-delay"
            | "retry-max-time" | "resolve" | "connect-to" | "interface" | "local-port" | "limit-rate" | "rate" | "write-out"
            | "config" | "max-redirs" | "max-filesize" | "range" | "continue-at" | "upload-file" | "unix-socket"
            | "abstract-unix-socket" | "dump-header" | "output-dir" | "aws-sigv4" | "trace" | "trace-ascii" | "stderr"
            | "netrc-file" | "keepalive-time" | "speed-limit" | "speed-time" | "time-cond" | "doh-url" | "dns-servers"
            | "proto" | "proto-default" | "proto-redir" | "url-query"
    )
}

#[derive(Default)]
struct Seen {
    headers: Vec<KeyValue>,
    method: Option<HttpMethod>,
    data: Vec<String>,
    file: Option<String>,
    json: bool,
    in_query: bool,
    digest: bool,
}

/// `name=value` of `--data-urlencode`, encoded as curl does.
fn encode_data(v: &str) -> String {
    match v.split_once('=') {
        Some(("", value)) => urlencoding::encode(value).into_owned(),
        Some((name, value)) => format!("{name}={}", urlencoding::encode(value)),
        None => urlencoding::encode(v).into_owned(),
    }
}

fn form_field(v: &str, plain: bool) -> FormDataField {
    let (key, value) = v.split_once('=').unwrap_or((v, ""));
    let mut field = FormDataField::text(key, value);
    let Some(path) = value.strip_prefix('@').filter(|_| !plain) else { return field };
    let mut parts = path.split(';');
    field.value = parts.next().unwrap_or_default().trim_matches('"').to_string();
    field.is_file = true;
    field.content_type = parts.find_map(|p| p.trim().strip_prefix("type=")).map(str::to_string);
    field
}

fn apply(name: &str, v: String, d: &mut RequestDraft, seen: &mut Seen) {
    let mut header = |k: &str, v: &str| seen.headers.push(KeyValue::new(k.trim(), v.trim()));
    match name {
        "request" => seen.method = Some(HttpMethod::from_name(&v)),
        "header" => {
            if let Some((k, v)) = v.split_once(':') {
                header(k, v);
            }
        }
        "user-agent" => header("User-Agent", &v),
        "referer" => header("Referer", &v),
        // Without `=` it is the name of a cookie file.
        "cookie" if v.contains('=') => header("Cookie", &v),
        "data" | "data-ascii" | "data-binary" if v.starts_with('@') => seen.file = Some(v[1..].to_string()),
        "data" | "data-raw" | "data-ascii" | "data-binary" => seen.data.push(v),
        "data-urlencode" => seen.data.push(encode_data(&v)),
        "json" => {
            seen.json = true;
            seen.data.push(v);
        }
        "form" | "form-string" => {
            d.body_mode = BodyMode::FormData;
            d.body_formdata.push(form_field(&v, name == "form-string"));
        }
        "user" => {
            let (user, pass) = v.split_once(':').unwrap_or((&v, ""));
            d.auth.auth_type = AuthType::Basic;
            d.auth.username = user.into();
            d.auth.password = pass.into();
        }
        "oauth2-bearer" => {
            d.auth.auth_type = AuthType::Bearer;
            d.auth.token = v;
        }
        "url" => d.url = v,
        _ => {}
    }
}

/// Parse a cURL command into a [`RequestDraft`].
pub fn import_curl(text: &str) -> Result<RequestDraft, ImpexError> {
    let words = words(without_prompt(text));
    let is_curl = |w: &String| {
        let w = w.to_ascii_lowercase();
        w.ends_with("curl") || w.ends_with("curl.exe")
    };
    let Some(at) = words.iter().position(is_curl) else {
        return Err(ImpexError::Unsupported("not a curl command".into()));
    };
    let mut d = RequestDraft { name: "cURL import".into(), url: String::new(), body_formdata: Vec::new(), ..Default::default() };
    let mut seen = Seen::default();
    let mut rest = words.into_iter().skip(at + 1);
    while let Some(word) = rest.next() {
        if let Some(name) = word.strip_prefix("--") {
            if long_takes_value(name) {
                apply(name, rest.next().unwrap_or_default(), &mut d, &mut seen);
                continue;
            }
            match name {
                "get" => seen.in_query = true,
                "head" => seen.method = Some(HttpMethod::Head),
                "insecure" => d.settings.ssl_verify = false,
                "digest" => seen.digest = true,
                _ => {}
            }
        } else if word.len() > 1 && word.starts_with('-') {
            // `-sSLk` are four options; the value of `-XPOST` may follow at once.
            for (i, c) in word.char_indices().skip(1) {
                if let Some(name) = short_with_value(c) {
                    let glued = &word[i + c.len_utf8()..];
                    let v = if glued.is_empty() { rest.next().unwrap_or_default() } else { glued.to_string() };
                    apply(name, v, &mut d, &mut seen);
                    break;
                }
                match c {
                    'G' => seen.in_query = true,
                    'I' => seen.method = Some(HttpMethod::Head),
                    'k' => d.settings.ssl_verify = false,
                    _ => {}
                }
            }
        } else if matches!(word.as_str(), "|" | "||" | "&" | "&&" | ";" | ">" | ">>") {
            break;
        } else if d.url.is_empty() {
            d.url = word;
        }
    }
    d.url = d.url.trim().to_string();
    if d.url.is_empty() {
        return Err(ImpexError::Unsupported("curl: no URL found".into()));
    }
    finish(&mut d, seen);
    Ok(d)
}

fn finish(d: &mut RequestDraft, mut seen: Seen) {
    if seen.digest && d.auth.auth_type == AuthType::Basic {
        d.auth.auth_type = AuthType::Digest;
    }
    let has_type = seen.headers.iter().any(|h| h.key.eq_ignore_ascii_case("content-type"));
    let data = seen.data.join("&");
    let mut has_body = d.body_mode == BodyMode::FormData;
    if seen.in_query {
        if !data.is_empty() {
            d.url.push(if d.url.contains('?') { '&' } else { '?' });
            d.url.push_str(&data);
        }
    } else if let Some(path) = seen.file {
        d.body_mode = BodyMode::Binary;
        d.binary_path = path;
        has_body = true;
    } else if !seen.data.is_empty() {
        d.body_mode = BodyMode::Raw;
        has_body = true;
        let json = seen.json || matches!(data.trim_start().chars().next(), Some('{' | '['));
        if !has_type && !data.is_empty() {
            let kind = if json { "application/json" } else { "application/x-www-form-urlencoded" };
            seen.headers.push(KeyValue::new("Content-Type", kind));
        }
        d.body = data;
    }
    d.method = seen.method.unwrap_or(if has_body { HttpMethod::Post } else { HttpMethod::Get });
    // A new request comes with usual headers such as `Accept`; those of the command replace them.
    let given = &seen.headers;
    d.headers.retain(|h| !h.key.is_empty() && !given.iter().any(|g| g.key.eq_ignore_ascii_case(&h.key)));
    d.headers.append(&mut seen.headers);
    d.headers.push(KeyValue::new("", ""));
    d.body_formdata.push(FormDataField::default());
    if d.url.contains('?') {
        d.params = extract_url_query_params(&d.url).1;
        for p in &mut d.params {
            // `+` is a space in a query; a typed `+` would be sent as itself.
            p.value = p.value.replace('+', "%20");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn header<'a>(d: &'a RequestDraft, name: &str) -> Option<&'a str> {
        d.headers.iter().find(|h| h.key.eq_ignore_ascii_case(name)).map(|h| h.value.as_str())
    }

    /// The field for the address turns every line break into a space.
    fn both(cmd: &str, check: impl Fn(&RequestDraft)) {
        for text in [cmd.to_string(), cmd.replace("\r\n", "\n").replace('\n', " "), cmd.replace('\n', "\r\n")] {
            assert!(looks_like_curl(&text), "{text}");
            check(&import_curl(&text).unwrap_or_else(|e| panic!("{e}: {text}")));
        }
    }

    #[test]
    fn chrome_on_windows_copies_for_cmd() {
        let cmd = "curl ^\"https://api.example.com/v1/items?a=1^&b=2^\" ^\n  -H ^\"accept: application/json^\" ^\n  -H ^\"content-type: application/json^\" ^\n  -b ^\"sid=abc; x=1^\" ^\n  --data-raw ^\"^{^\\^\"name^\\^\":^\\^\"it's 50^%^\\^\",^\\^\"n^\\^\":1^}^\"";
        both(cmd, |d| {
            assert_eq!(d.url, "https://api.example.com/v1/items?a=1&b=2");
            assert_eq!(d.method, HttpMethod::Post);
            assert_eq!(header(d, "accept"), Some("application/json"));
            assert_eq!(header(d, "cookie"), Some("sid=abc; x=1"));
            assert_eq!(d.headers.iter().filter(|h| h.key.eq_ignore_ascii_case("accept")).count(), 1);
            let params: Vec<_> = d.params.iter().filter(|p| !p.key.is_empty()).map(|p| (p.key.as_str(), p.value.as_str())).collect();
            assert_eq!(params, [("a", "1"), ("b", "2")]);
            assert_eq!(d.body, r#"{"name":"it's 50%","n":1}"#);
        });
        let lines = import_curl("curl ^\"https://x.dev^\" ^\r\n  --data-raw ^\"a^\r\n\r\nb^\"").unwrap();
        assert_eq!(lines.body, "a\nb");
    }

    #[test]
    fn older_cmd_and_powershell_commands() {
        both("curl.exe \"https://x.dev/a?b=1&c=^2\" ^\n  -H \"X-A: it's\" ^\n  -d \"{\\\"a\\\":1}\"", |d| {
            assert_eq!(d.url, "https://x.dev/a?b=1&c=^2");
            assert_eq!(header(d, "x-a"), Some("it's"));
            assert_eq!(d.body, r#"{"a":1}"#);
        });
        both("curl.exe -X PUT \"https://x.dev/a\" `\n  -H \"X-A: 1\" `\n  -d '{\"a\":\"it''s\"}'", |d| {
            assert_eq!((d.url.as_str(), d.method), ("https://x.dev/a", HttpMethod::Put));
            assert_eq!(header(d, "x-a"), Some("1"));
            assert_eq!(d.body, r#"{"a":"it's"}"#);
        });
    }

    #[test]
    fn bash_commands_keep_every_part_on_one_line() {
        // Postman puts the options at the start of the line, Chrome indents them.
        for indent in ["", "  "] {
            let cmd = format!("curl --location --request PATCH 'http://47.0.0.1:8080/a' \\\n{indent}--header 'Authorization: Bearer t' \\\n{indent}--data '{{\"re\":\"^\\\\d+$\"}}'");
            both(&cmd, |d| {
                assert_eq!((d.url.as_str(), d.method), ("http://47.0.0.1:8080/a", HttpMethod::Patch));
                assert_eq!(header(d, "authorization"), Some("Bearer t"));
                assert_eq!(d.body, "{\"re\":\"^\\\\d+$\"}");
            });
        }
        let d = import_curl(r#"curl https://x.dev --data-raw $'{"a":"it\'s\u0021\n"}'"#).unwrap();
        assert_eq!(d.body, "{\"a\":\"it's!\n\"}");
        let d = import_curl(r#"curl https://x.dev -d "{\"a\":\"x\ny\"}""#).unwrap();
        assert_eq!(d.body, r#"{"a":"x\ny"}"#);
    }

    #[test]
    fn address_without_scheme_and_with_variables() {
        assert_eq!(import_curl("curl 47.0.0.1:8080/health").unwrap().url, "47.0.0.1:8080/health");
        assert_eq!(import_curl("curl -s '{{base}}/a' | jq .").unwrap().url, "{{base}}/a");
        assert_eq!(import_curl("$ curl -o out.json --max-time 5 --url x.dev/a").unwrap().url, "x.dev/a");
        assert!(import_curl("curl -s").is_err());
        assert!(import_curl("hello").is_err());
        assert!(!looks_like_curl("curling.example.com") && !looks_like_curl("curl"));
    }

    #[test]
    fn options_for_body_method_and_auth() {
        let d = import_curl("curl -sSLkXPOST https://x.dev -u me:pw --digest -F 'a=1' -F 'f=@/tmp/a.png;type=image/png'").unwrap();
        assert_eq!((d.method, d.body_mode, d.auth.auth_type), (HttpMethod::Post, BodyMode::FormData, AuthType::Digest));
        assert!(!d.settings.ssl_verify);
        assert!(d.body_formdata[1].is_file && d.body_formdata[1].value == "/tmp/a.png");
        assert_eq!(d.body_formdata[1].content_type.as_deref(), Some("image/png"));

        let d = import_curl("curl -G https://x.dev/s --data-urlencode 'q=a b' -d p=2").unwrap();
        assert_eq!((d.url.as_str(), d.method), ("https://x.dev/s?q=a%20b&p=2", HttpMethod::Get));

        let d = import_curl("curl https://x.dev -d a=1 -d b=2").unwrap();
        assert_eq!(d.body, "a=1&b=2");
        assert_eq!(header(&d, "content-type"), Some("application/x-www-form-urlencoded"));

        let d = import_curl("curl -X GET https://x.dev -d '{}'").unwrap();
        assert_eq!(d.method, HttpMethod::Get);
        let d = import_curl("curl -X POST https://x.dev -H 'A: 1' -d ''").unwrap();
        assert_eq!((d.body.as_str(), header(&d, "a")), ("", Some("1")));
    }
}
