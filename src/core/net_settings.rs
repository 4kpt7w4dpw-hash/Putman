//! Which proxy and which certificate a request to one address uses.

use serde::{Deserialize, Serialize};

use super::settings::{AppSettings, ClientCertSettings, ProxyMode, ProxySettings};

/// Client certificate for one host.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct HostCert {
    /// `api.example.com`, `*.example.com`, both also with a port.
    pub host: String,
    /// PEM or PKCS#12 file.
    pub cert_path: String,
    /// Key as PEM, when it is not in the same file.
    pub key_path: String,
    pub passphrase: String,
}

/// Host and port of an address that may lack its scheme.
fn place(url: &str) -> Option<(String, u16)> {
    let url = url.trim();
    let full = if url.contains("://") { url.to_string() } else { format!("http://{url}") };
    let u = url::Url::parse(&full).ok()?;
    Some((u.host_str()?.trim_matches(['[', ']']).to_ascii_lowercase(), u.port_or_known_default().unwrap_or(443)))
}

pub fn matches(pattern: &str, host: &str, port: u16) -> bool {
    let p = pattern.trim().to_ascii_lowercase();
    let p = p.split_once("://").map_or(p.as_str(), |(_, r)| r).trim_end_matches('/');
    let (name, wanted) = match p.rsplit_once(':') {
        Some((n, d)) if !n.contains(':') && !d.is_empty() && d.chars().all(|c| c.is_ascii_digit()) => (n, d.parse::<u16>().ok()),
        _ => (p, None),
    };
    if name.is_empty() || wanted.is_some_and(|w| w != port) {
        return false;
    }
    match name.strip_prefix('*') {
        Some("") => true,
        Some(end) => host.ends_with(end) || host == end.trim_start_matches('.'),
        None => host == name,
    }
}

/// Hosts that are reached directly: `localhost, *.corp.example, <local>`.
pub fn bypassed(list: &str, host: &str, port: u16) -> bool {
    list.split([',', ';', '\n']).map(str::trim).filter(|p| !p.is_empty()).any(|p| if p == "<local>" { !host.contains('.') } else { matches(p, host, port) })
}

/// What is wrong with an entry, or `None`.
pub fn problem(c: &HostCert) -> Option<String> {
    if c.host.trim().is_empty() {
        return Some("Enter the host, such as api.example.com".into());
    }
    if c.host.contains(char::is_whitespace) || c.host.trim_start_matches('*').contains('*') {
        return Some("Enter one host. A * may only stand at the beginning.".into());
    }
    if c.cert_path.trim().is_empty() {
        return Some("Choose the certificate file".into());
    }
    [&c.cert_path, &c.key_path].into_iter().map(|p| p.trim()).find(|p| !p.is_empty() && !std::path::Path::new(p).is_file()).map(|p| format!("There is no file at {p}"))
}

/// What is wrong with a proxy address, or `None`.
pub fn proxy_problem(address: &str) -> Option<String> {
    let a = address.trim();
    if a.is_empty() {
        return Some("Enter the address of the proxy".into());
    }
    let full = if a.contains("://") { a.to_string() } else { format!("http://{a}") };
    match url::Url::parse(&full) {
        Err(e) => Some(format!("This is not an address: {e}")),
        Ok(u) if !["http", "https", "socks5", "socks5h", "socks4"].contains(&u.scheme()) => Some(format!("Proxies of the kind {} are not supported", u.scheme())),
        Ok(u) if u.host_str().is_none_or(str::is_empty) => Some("The host is missing".into()),
        Ok(_) => None,
    }
}

/// Settings of the operating system: address for this scheme, and the hosts reached directly.
fn system(secure: bool) -> Option<(String, String)> {
    use std::sync::Mutex;
    use std::time::{Duration, Instant};
    static SEEN: Mutex<Option<(Instant, String)>> = Mutex::new(None);
    let mut seen = SEEN.lock().unwrap_or_else(|e| e.into_inner());
    let text = match &*seen {
        Some((at, text)) if at.elapsed() < Duration::from_secs(20) => text.clone(),
        _ => {
            let text = ask_system();
            *seen = Some((Instant::now(), text.clone()));
            text
        }
    };
    if cfg!(windows) { windows_proxy(&text, secure) } else { mac_proxy(&text, secure) }
}

fn ask_system() -> String {
    let (program, args): (&str, &[&str]) = if cfg!(target_os = "macos") {
        ("/usr/sbin/scutil", &["--proxy"])
    } else if cfg!(windows) {
        ("reg", &["query", r"HKCU\Software\Microsoft\Windows\CurrentVersion\Internet Settings"])
    } else {
        return String::new();
    };
    super::background_command(program).args(args).output().map(|o| String::from_utf8_lossy(&o.stdout).into_owned()).unwrap_or_default()
}

/// Reads the answer of `scutil --proxy`.
fn mac_proxy(text: &str, secure: bool) -> Option<(String, String)> {
    let get = |k: &str| text.lines().find_map(|l| l.trim().strip_prefix(k)?.trim_start().strip_prefix(':').map(|v| v.trim().to_string()));
    let kinds = if secure { ["HTTPS", "SOCKS"] } else { ["HTTP", "SOCKS"] };
    let kind = kinds.into_iter().find(|k| get(&format!("{k}Enable")).as_deref() == Some("1"))?;
    let scheme = if kind == "SOCKS" { "socks5h" } else { "http" };
    let address = format!("{scheme}://{}:{}", get(&format!("{kind}Proxy"))?, get(&format!("{kind}Port"))?);
    let list = text.split_once("ExceptionsList").and_then(|(_, r)| r.split_once('{')).map_or("", |(_, r)| r.split_once('}').map_or(r, |(l, _)| l));
    let mut direct: Vec<&str> = list.lines().filter_map(|l| l.split_once(" : ")).map(|(_, v)| v.trim()).collect();
    if get("ExcludeSimpleHostnames").as_deref() == Some("1") {
        direct.push("<local>");
    }
    Some((address, direct.join(",")))
}

/// Reads the answer of `reg query`.
fn windows_proxy(text: &str, secure: bool) -> Option<(String, String)> {
    let get = |k: &str| {
        text.lines().find_map(|l| {
            let mut w = l.split_whitespace();
            (w.next() == Some(k)).then(|| w.nth(1).unwrap_or_default().to_string())
        })
    };
    if get("ProxyEnable").as_deref() != Some("0x1") {
        return None;
    }
    let server = get("ProxyServer")?;
    let want = if secure { "https=" } else { "http=" };
    let address = if server.contains('=') { server.split(';').find_map(|s| s.strip_prefix(want))?.to_string() } else { server };
    let address = if address.contains("://") { address } else { format!("http://{address}") };
    Some((address, get("ProxyOverride").unwrap_or_default()))
}

/// The settings to build a connection to `url` with.
pub fn for_url(app: &AppSettings, url: &str) -> AppSettings {
    let mut proxy = app.proxy.clone();
    let mut client_cert = app.client_cert.clone();
    if let Some((host, port)) = place(url) {
        if proxy.mode == ProxyMode::System {
            let found = system(url.trim_start().to_ascii_lowercase().starts_with("https"));
            proxy = match found {
                Some((address, direct)) if !bypassed(&direct, &host, port) => ProxySettings { mode: ProxyMode::Custom, host_port: address, ..proxy },
                _ => ProxySettings { mode: ProxyMode::None, ..proxy },
            };
        }
        if proxy.mode != ProxyMode::None && bypassed(&proxy.bypass, &host, port) {
            proxy.mode = ProxyMode::None;
        }
        if let Some(c) = app.host_certs.iter().find(|c| matches(&c.host, &host, port)) {
            client_cert = ClientCertSettings { cert_path: c.cert_path.clone(), key_path: c.key_path.clone(), passphrase: c.passphrase.clone(), enabled: true };
        }
    }
    AppSettings { proxy, client_cert, ca_path: app.ca_path.clone(), ..Default::default() }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hosts_match_with_star_and_port() {
        assert!(matches("*.example.com", "api.example.com", 443));
        assert!(matches("*.example.com", "example.com", 443));
        assert!(!matches("*.example.com", "badexample.com", 443));
        assert!(matches("api.test:8443", "api.test", 8443));
        assert!(!matches("api.test:8443", "api.test", 443));
        assert!(matches("https://API.test/", "api.test", 443));
        assert!(bypassed("localhost, <local>", "printer", 80));
        assert!(!bypassed("", "a.b", 80));
    }

    #[test]
    fn the_certificate_of_the_host_wins() {
        let app = AppSettings {
            host_certs: vec![HostCert { host: "a.test".into(), cert_path: "a.pem".into(), ..Default::default() }],
            proxy: ProxySettings { mode: ProxyMode::Custom, host_port: "p:1".into(), bypass: "*.local".into() },
            ..Default::default()
        };
        let got = for_url(&app, "https://a.test/x");
        assert_eq!((got.client_cert.cert_path.as_str(), got.client_cert.enabled, got.proxy.mode), ("a.pem", true, ProxyMode::Custom));
        let got = for_url(&app, "http://db.local:81");
        assert_eq!((got.client_cert.enabled, got.proxy.mode), (false, ProxyMode::None));
    }

    #[test]
    fn system_answers_are_read() {
        let mac = "<dictionary> {\n  ExceptionsList : <array> {\n    0 : *.local\n    1 : 169.254/16\n  }\n  HTTPEnable : 0\n  HTTPSEnable : 1\n  HTTPSPort : 3128\n  HTTPSProxy : proxy.corp\n}\n";
        assert_eq!(mac_proxy(mac, true), Some(("http://proxy.corp:3128".into(), "*.local,169.254/16".into())));
        assert_eq!(mac_proxy(mac, false), None);
        let win = "    ProxyEnable    REG_DWORD    0x1\r\n    ProxyServer    REG_SZ    http=a:1;https=b:2\r\n    ProxyOverride    REG_SZ    *.corp;<local>\r\n";
        assert_eq!(windows_proxy(win, true), Some(("http://b:2".into(), "*.corp;<local>".into())));
        assert!(proxy_problem("ftp://x").is_some());
        assert_eq!(proxy_problem("127.0.0.1:8080"), None);
    }
}
