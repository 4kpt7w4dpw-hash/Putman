# Security Policy

PutMan is a **local-first** API client. It stores collections on disk, secrets in the **OS keychain** (when available), and runs a **stdio MCP server** so AI agents can call your APIs. This document describes how we handle security and how to report vulnerabilities.

## Supported Versions

| Version | Supported |
| ------- | --------- |
| Latest release on [GitHub Releases](https://github.com/4kpt7w4dpw-hash/Putman/releases) | Yes |
| `main` branch (commit at or after latest tag) | Yes, best-effort |
| Older releases | No |

## Reporting a Vulnerability

**Please do not open public GitHub issues for exploitable security bugs.**

1. Open a **[private GitHub security advisory](https://github.com/4kpt7w4dpw-hash/Putman/security/advisories/new)** (preferred), or email the maintainer via the contact listed on their GitHub profile with subject `PutMan Security`.
2. Include: affected version, platform (macOS / Linux / Windows), reproduction steps, and impact (local privilege, secret exfiltration, RCE, etc.).
3. We aim to acknowledge within **72 hours** and share a remediation timeline within **14 days** for confirmed issues.

We do not currently offer a paid bug bounty. Credit in release notes is given with your permission.

## Scope

### In scope

- PutMan desktop app and `putman` CLI from this repository
- Built-in MCP server (`putman mcp` / stdio JSON-RPC tools)
- OAuth flows, vault/keychain integration, collection/import parsers
- Local mock server and capture proxy bound to localhost by default

### Out of scope

- Vulnerabilities in **your** API backends, MCP clients (Cursor, Claude Desktop, etc.), or third-party Git remotes
- Social engineering, denial-of-service against arbitrary public URLs you configure in requests
- Issues that require physical access to an already-unlocked machine with an active PutMan session (treat as device compromise)

## Security Model (what PutMan does and does not do)

### Data location

- **Collections, environments, history** — JSON files under your user data directory (platform-specific; not uploaded to PutMan-operated servers).
- **Telemetry (opt-in, off by default)** — When enabled in Settings (`Send anonymous daily usage stats`), PutMan sends at most one anonymous daily ping (`https://eu.i.posthog.com/capture/`) containing a random local UUID, app version, OS, and CPU architecture. Set `PUTMAN_NO_TELEMETRY=1` to block it entirely. No requests, URLs, collections, secrets, usernames, or hardware IDs are ever collected.

### Secrets

- Sensitive values intended for vault storage use the OS keychain where supported (`PutMan ({account_id})` service naming; see `src/secrets/keychain.rs`).
- Set `PUTMAN_SECRETS=memory` only for CI/headless tests — secrets stay in-process and are **not** persisted.
- **You** are responsible for not committing secrets into Git-tracked collection JSON; use vault references and `.gitignore` as needed.

### MCP and AI agents

- The MCP server runs **locally** over stdio when enabled by you or your IDE config.
- Tools can **read and mutate** local collections, send HTTP requests using active environments, and access values available to the PutMan process — same trust boundary as using the GUI yourself.
- Only connect PutMan MCP to agents and machines you trust.

### Scripting sandbox

- Pre-request and test scripts run in an embedded JS engine (Boa) with a Postman-compatible API (`putman.*` / `pm.*`).
- Scripts can trigger sub-requests and read response data configured in your workspace. Import collections only from trusted sources.

### Distribution integrity

- Official binaries are published on [GitHub Releases](https://github.com/4kpt7w4dpw-hash/Putman/releases) from project CI.
- Releases are **not** Apple-notarized or Windows EV-signed yet. macOS Gatekeeper and Windows SmartScreen may warn on first launch; verify checksums from the release page before running.

## Secure Development

- CI builds from source in [`.github/workflows/build.yml`](.github/workflows/build.yml).
- Dependencies are pinned in `Cargo.lock`. Report supply-chain concerns through the same private advisory channel.

## Hardening Recommendations for Users

1. Install from tagged releases; verify SHA256 when downloading manually.
2. Keep PutMan updated to the latest release.
3. Restrict MCP configuration to local agents; do not expose the PutMan process on a network share.
4. Use OS keychain vault entries for tokens; avoid plain-text secrets in shared Git repos.
5. Review imported Postman/OpenAPI/HAR files before running scripts or MCP automation.

---

MIT licensed software — see [LICENSE](LICENSE). Security fixes are released as semver patch/minor versions when possible.
