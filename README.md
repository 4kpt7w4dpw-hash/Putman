<div align="center">

<a href="https://4kpt7w4dpw-hash.github.io/Putman/"><img src="docs/img/hero-en.jpg" alt="Test APIs. Stay local. Send requests, inspect responses and run collections on your desktop. No account required."></a>

# PutMan

**A fast desktop client for HTTP APIs. No account, and your data stays on your computer.**

Inspired by Postman. Written in Rust.

[![Release](https://img.shields.io/github/v/release/4kpt7w4dpw-hash/Putman?color=2E7BFF)](https://github.com/4kpt7w4dpw-hash/Putman/releases/latest)
[![License: MIT](https://img.shields.io/badge/license-MIT-2E7BFF)](LICENSE)
![Platforms](https://img.shields.io/badge/macOS%20%7C%20Windows%20%7C%20Linux-555)

[**Download**](https://4kpt7w4dpw-hash.github.io/Putman/) · [Features](#features) · [Team server](#your-own-team-server) · [Command line](#command-line) · [Build from source](#build-from-source) · [Tiếng Việt](README.vi.md)

</div>

## Download

| System | File |
|---|---|
| macOS, Apple Silicon | [PutMan-macos-arm64.dmg](https://github.com/4kpt7w4dpw-hash/Putman/releases/latest/download/PutMan-macos-arm64.dmg) |
| macOS, Intel | [PutMan-macos-x86_64.dmg](https://github.com/4kpt7w4dpw-hash/Putman/releases/latest/download/PutMan-macos-x86_64.dmg) |
| Windows, x86_64 | [putman-windows-x86_64.zip](https://github.com/4kpt7w4dpw-hash/Putman/releases/latest/download/putman-windows-x86_64.zip) |
| Linux, x86_64 | [putman-linux-x86_64.tar.gz](https://github.com/4kpt7w4dpw-hash/Putman/releases/latest/download/putman-linux-x86_64.tar.gz) |

Every release includes `SHA256SUMS` so you can check your download.

<details>
<summary><b>Opening PutMan for the first time</b></summary>

PutMan is not signed with a paid developer certificate yet, so your system may warn you.

- **macOS:** drag PutMan to Applications, then run `xattr -cr /Applications/PutMan.app` in Terminal.
- **Windows:** in the SmartScreen window, choose **More info**, then **Run anyway**. PutMan needs the [WebView2 Runtime](https://developer.microsoft.com/microsoft-edge/webview2/), which Windows 11 already has.
- **Linux:** install the libraries first. On Ubuntu or Debian: `sudo apt install libwebkit2gtk-4.1-0 libgtk-3-0 libayatana-appindicator3-1 librsvg2-2`

</details>

## Features

**Requests**
- All common methods, with query parameters, path variables and headers
- JSON, text, form-data, URL-encoded, binary and GraphQL bodies
- Bearer, Basic, API key, Digest, OAuth 1.0, OAuth 2.0, JWT and AWS Signature
- Formatted responses with status, time, size, headers and cookies
- Code snippets for cURL, JavaScript, Python, Go, Java, C# and Rust

**Collections and variables**
- Collections with nested folders, search and drag to reorder
- Environment, collection and global variables, written as `{{name}}`
- A vault for keys and tokens, so they stay out of your collections

**Tests**
- Pre-request and post-response scripts in JavaScript with the familiar `pm.*` API
- A Collection Runner with iterations, data files and JSON, JUnit and HTML reports

**Bring your work with you**
- Import Postman, OpenAPI 3, HAR, Bruno and cURL
- Export to Postman v2.1 and OpenAPI 3

| Tests on every response | Run a whole collection |
|---|---|
| <img src="docs/img/tests.jpg" alt="Test script and its passing results"> | <img src="docs/img/runner.jpg" alt="Collection Runner report with 8 passed requests"> |

## Your own team server

PutMan works alone on your computer. When you want to share, run **putman-server** on a machine you control. Your team's collections are stored there, not in someone else's cloud.

- Shared workspaces for collections and environments, synced automatically
- Owner, Editor and Viewer roles, with invite codes for new people
- An activity log that shows who changed what
- Your Vault and your "Local" environment are never uploaded

You need Docker and a domain that points to the machine. HTTPS is set up for you.

```bash
git clone https://github.com/4kpt7w4dpw-hash/Putman.git
cd Putman/putman-server
cp .env.example .env            # set PUTMAN_DOMAIN to your domain
docker compose up -d --build
docker compose logs putman      # shows the code for the first account
```

In PutMan, click the account button at the top right, choose **Create account** and enter your server's address. The [server guide](putman-server/README.md) covers backups, settings and running without Docker.

## Command line

The same app runs collections in a terminal or in CI. It exits with an error code when a test fails.

```bash
putman run collection.json --env staging.json
putman run collection.json --reporter junit --out report.xml
```

## Privacy

Collections, environments and history are stored as files on your computer. PutMan needs no sign-in. An account is only for a team server, and you choose which server that is. Usage statistics are off unless you turn them on in Settings.

## Build from source

You need [Rust](https://rustup.rs). On Linux and Windows, run the dependency check in `scripts/` first.

```bash
git clone https://github.com/4kpt7w4dpw-hash/Putman.git
cd Putman
make run        # start a development build
make install    # build and install the app
```

## Contributing

Bug reports and pull requests are welcome in [Issues](https://github.com/4kpt7w4dpw-hash/Putman/issues). Please report security problems as described in [SECURITY.md](SECURITY.md).

## License

[MIT](LICENSE). PutMan builds on MIT-licensed work by h3ma209.

PutMan is an independent project. It is not affiliated with or endorsed by Postman, Inc.
