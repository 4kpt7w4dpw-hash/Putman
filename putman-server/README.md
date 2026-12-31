# putman-server

Sync server for PutMan. It replaces GitHub: collections and environments are stored in Git repositories on your own machine, and PutMan sends and receives changes by itself.

It has accounts, workspaces, invites, roles (Owner, Editor, Viewer) and an activity log.

## Deploy with Docker

You need a machine with Docker, a domain that points to it, and ports 80 and 443 open.

1. Copy this folder to the machine.
2. Create the settings file and set `PUTMAN_DOMAIN`:

   ```bash
   cp .env.example .env
   ```

3. Start:

   ```bash
   docker compose up -d --build
   ```

4. Read the setup code for the first account:

   ```bash
   docker compose logs putman
   ```

Caddy gets the HTTPS certificate for the domain. If you already have a reverse proxy, remove the `caddy` service and send traffic to port 8787 of `putman`. Allow request bodies as large as `PUTMAN_MAX_PUSH_MB`.

## Connect PutMan

1. In PutMan, click the account button at the top right.
2. Choose **Create account**. Enter `https://your-domain`, your details and the setup code.
3. Create a workspace. You can start with a copy of what is open now.
4. For each teammate, open **Invites** and create a code. They choose **Create account** and enter that code.

"My Workspace" stays on your computer and is never uploaded. Saving a server workspace sends it after about a second, and changes from others arrive within 15 seconds.

Never uploaded: the Vault, the "Local" environment, and variables whose names look like passwords, tokens or keys. A secret typed directly into a URL, header or body is uploaded with the request, so put it in the Vault.

## Run without Docker

You need Rust and `git` on the machine.

```bash
cargo build --release
```

```bash
PUTMAN_DATA_DIR=/var/lib/putman ./target/release/putman-server
```

It listens on `127.0.0.1:8787`. Put a reverse proxy with HTTPS in front. PutMan accepts plain `http://` only for addresses on a private network or this computer.

## Settings

| Variable | Default | Meaning |
|---|---|---|
| `PUTMAN_LISTEN` | `127.0.0.1:8787` | Address and port. The Docker image uses `0.0.0.0:8787`. |
| `PUTMAN_DATA_DIR` | `./data` | Database and repositories. `/data` in Docker. |
| `PUTMAN_SIGNUP` | `invite` | `open` lets anyone who reaches the server create an account. |
| `PUTMAN_SETUP_CODE` | random | Code for the first account. |
| `PUTMAN_MAX_PUSH_MB` | `256` | Largest single upload. |

## Look after it

**Back up** the whole data folder. Stop the server first so the database and repositories match:

```bash
docker compose stop putman
```

```bash
docker compose cp putman:/data ./putman-backup
```

```bash
docker compose start putman
```

**Reset a password.** Prints a new password and signs the person out everywhere:

```bash
docker compose exec putman putman-server reset-password person@example.com
```

**Deleted workspaces** disappear from PutMan, but their repository stays in the data folder.

## Develop

```bash
cargo test
```

```bash
cargo clippy --all-targets -- -D warnings
```
