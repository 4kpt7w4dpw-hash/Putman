use std::{env, path::PathBuf, process::ExitCode};

use putman_server::{has_accounts, open, random_code, reset_password, router, Config, Signup};

const HELP: &str = "putman-server: sync server for the PutMan API client

Usage:
  putman-server                          Start the server
  putman-server reset-password <email>   Set a new random password and sign out all devices
  putman-server healthcheck              Exit 0 when the local server answers

Environment:
  PUTMAN_LISTEN        Address to listen on (default 127.0.0.1:8787)
  PUTMAN_DATA_DIR      Where accounts and workspaces are stored (default ./data)
  PUTMAN_SIGNUP        invite (default) or open
  PUTMAN_SETUP_CODE    Code for the first account (default: random, printed at start)
  PUTMAN_MAX_PUSH_MB   Largest single sync in MB (default 256)";

fn setting(name: &str, default: &str) -> String {
    env::var(name).ok().filter(|v| !v.trim().is_empty()).unwrap_or_else(|| default.to_string())
}

fn config() -> Result<Config, String> {
    let signup = match setting("PUTMAN_SIGNUP", "invite").as_str() {
        "invite" => Signup::Invite,
        "open" => Signup::Open,
        other => return Err(format!("PUTMAN_SIGNUP must be invite or open, not \"{other}\"")),
    };
    let max_mb: u64 = setting("PUTMAN_MAX_PUSH_MB", "256")
        .parse()
        .map_err(|_| "PUTMAN_MAX_PUSH_MB must be a whole number".to_string())?;
    Ok(Config {
        data_dir: PathBuf::from(setting("PUTMAN_DATA_DIR", "data")),
        signup,
        setup_code: env::var("PUTMAN_SETUP_CODE")
            .ok()
            .map(|c| c.trim().to_string())
            .filter(|c| !c.is_empty())
            .unwrap_or_else(|| random_code(16)),
        max_push_bytes: max_mb.clamp(1, 4096) * 1024 * 1024,
    })
}

async fn serve() -> Result<(), Box<dyn std::error::Error>> {
    let config = config()?;
    let setup_code = config.setup_code.clone();
    let app = open(config)?;
    let listener = tokio::net::TcpListener::bind(setting("PUTMAN_LISTEN", "127.0.0.1:8787")).await?;
    println!("putman-server {} on http://{}", env!("CARGO_PKG_VERSION"), listener.local_addr()?);
    if !has_accounts(&app).await {
        println!("No accounts yet. Setup code for the first account: {setup_code}");
    }
    axum::serve(listener, router(app)).with_graceful_shutdown(stop_signal()).await?;
    Ok(())
}

async fn stop_signal() {
    let interrupt = async {
        let _ = tokio::signal::ctrl_c().await;
    };
    #[cfg(unix)]
    {
        use tokio::signal::unix::{signal, SignalKind};
        if let Ok(mut term) = signal(SignalKind::terminate()) {
            tokio::select! {
                _ = interrupt => {}
                _ = term.recv() => {}
            }
            return;
        }
    }
    interrupt.await;
}

async fn healthcheck() -> Result<(), Box<dyn std::error::Error>> {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let listen = setting("PUTMAN_LISTEN", "127.0.0.1:8787");
    let port = listen.rsplit(':').next().unwrap_or("8787");
    let mut stream = tokio::net::TcpStream::connect(format!("127.0.0.1:{port}")).await?;
    stream.write_all(b"GET /healthz HTTP/1.0\r\nHost: localhost\r\n\r\n").await?;
    let mut reply = String::new();
    stream.read_to_string(&mut reply).await?;
    if reply.lines().next().is_some_and(|l| l.contains(" 200 ")) {
        return Ok(());
    }
    Err("the server is not healthy".into())
}

#[tokio::main]
async fn main() -> ExitCode {
    let args: Vec<String> = env::args().skip(1).collect();
    let result = match args.iter().map(String::as_str).collect::<Vec<_>>().as_slice() {
        [] => serve().await,
        ["healthcheck"] => healthcheck().await,
        ["reset-password", email] => reset(email).await,
        ["help" | "--help" | "-h"] => {
            println!("{HELP}");
            Ok(())
        }
        _ => Err(format!("unknown command\n\n{HELP}").into()),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::FAILURE
        }
    }
}

async fn reset(email: &str) -> Result<(), Box<dyn std::error::Error>> {
    match reset_password(&open(config()?)?, email).await? {
        Some(password) => {
            println!("New password for {email}: {password}");
            Ok(())
        }
        None => Err(format!("no account with the email {email}").into()),
    }
}
