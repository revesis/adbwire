use adbwire_config::{self as config, Config};
use adbwire_identity as identity;
use clap::{Parser, Subcommand, ValueEnum};
use serde_json::json;
use std::{
    fs::File,
    io::{self, Read},
    path::PathBuf,
    process::ExitCode,
};

#[derive(Parser)]
#[command(version, about = "adbwire local control plane")]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Generate or validate configuration without network access.
    #[command(subcommand)]
    Config(ConfigCommand),
    /// Create or inspect a local Ed25519 node identity.
    Identity {
        action: IdentityAction,
        #[arg(long)]
        role: Role,
        /// Private directory (0700) for role-specific keys.
        #[arg(long)]
        dir: PathBuf,
        #[arg(long)]
        json: bool,
    },
    /// Start the local management service (no relay listeners).
    Server {
        #[arg(long)]
        config: PathBuf,
        /// Private socket directory. Defaults to $XDG_RUNTIME_DIR/adbwire.
        #[arg(long)]
        runtime_dir: Option<PathBuf>,
        /// Private persistent directory for SQLite.
        #[arg(long)]
        data_dir: PathBuf,
    },
    /// Query a local management service.
    #[command(subcommand)]
    Admin(AdminCommand),
}

#[derive(Subcommand)]
enum AdminCommand {
    /// Read local service health, not relay connectivity.
    Status {
        #[arg(long)]
        runtime_dir: Option<PathBuf>,
        #[arg(long)]
        json: bool,
    },
}

#[derive(Subcommand)]
enum ConfigCommand {
    /// Print a TOML template to stdout. No files are modified.
    Example { role: Role },
    /// Validate TOML from a path or '-' for stdin.
    Check {
        file: PathBuf,
        /// Require a specific role.
        #[arg(long)]
        role: Option<Role>,
        /// Emit one JSON object, including on validation failure.
        #[arg(long)]
        json: bool,
    },
}

#[derive(Clone, Copy, ValueEnum)]
enum IdentityAction {
    Init,
    Show,
}

#[derive(Clone, Copy, ValueEnum)]
enum Role {
    Server,
    Bridge,
}

impl Role {
    fn name(self) -> &'static str {
        match self {
            Self::Server => "server",
            Self::Bridge => "bridge",
        }
    }
}

struct Failure(&'static str, String);

fn validate(input: impl Read, role: Option<Role>) -> Result<Config, Failure> {
    const MAX_BYTES: u64 = 65536;
    let mut bytes = Vec::new();
    input
        .take(MAX_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| Failure("io", e.to_string()))?;
    if bytes.len() as u64 > MAX_BYTES {
        return Err(Failure("size", "configuration exceeds 64 KiB".into()));
    }
    let text = std::str::from_utf8(&bytes)
        .map_err(|_| Failure("encoding", "configuration must be UTF-8".into()))?;
    let config = config::parse(text).map_err(|e| Failure(e.code(), e.to_string()))?;
    if let Some(expected) = role
        && config.role_name() != expected.name()
    {
        return Err(Failure(
            "role",
            format!("expected a {} configuration", expected.name()),
        ));
    }
    Ok(config)
}

fn runtime_path(dir: Option<PathBuf>) -> Result<PathBuf, Failure> {
    dir.or_else(|| {
        std::env::var_os("XDG_RUNTIME_DIR")
            .filter(|v| !v.is_empty())
            .map(|v| PathBuf::from(v).join("adbwire"))
    })
    .ok_or_else(|| Failure("runtime_dir", "set --runtime-dir or XDG_RUNTIME_DIR".into()))
}

fn run(cmd: Command) -> Result<(), Failure> {
    match cmd {
        Command::Identity {
            action,
            role,
            dir,
            json,
        } => {
            let kind = match role {
                Role::Server => identity::Role::Server,
                Role::Bridge => identity::Role::Bridge,
            };
            let public = match action {
                IdentityAction::Init => identity::init(&dir, kind),
                IdentityAction::Show => identity::show(&dir, kind),
            }
            .map_err(|err| Failure(err.code(), err.to_string()))?;
            if json {
                println!(
                    "{}",
                    json!({"ok":true,"role":role.name(),"node_id":public.node_id,
                    "fingerprint":public.fingerprint})
                );
            } else {
                println!(
                    "Role: {}\nNode ID: {}\nFingerprint: {}",
                    role.name(),
                    public.node_id,
                    public.fingerprint
                );
            }
            Ok(())
        }
        Command::Server {
            config,
            runtime_dir,
            data_dir,
        } => {
            let file = File::open(config).map_err(|e| Failure("io", e.to_string()))?;
            let cfg = validate(file, Some(Role::Server))?;
            let config::Role::Server(server) = cfg.role else {
                unreachable!()
            };
            adbwire_server::serve(server, cfg.mode, &runtime_path(runtime_dir)?, &data_dir)
                .map_err(|e| Failure("server", e.to_string()))
        }
        Command::Admin(AdminCommand::Status { runtime_dir, json }) => {
            let status = adbwire_server::status(&runtime_path(runtime_dir)?)
                .map_err(|e| Failure("admin", e.to_string()))?;
            if json {
                println!("{}", json!({"ok":true, "status":status}));
            } else {
                println!(
                    "Local management: ready\nRelay: inactive\nPID: {}\nUptime: {}s\nStarts: {}",
                    status.pid, status.uptime_secs, status.starts
                );
            }
            Ok(())
        }
        Command::Config(ConfigCommand::Example { role }) => {
            print!(
                "{}",
                match role {
                    Role::Server => config::SERVER_EXAMPLE,
                    Role::Bridge => config::BRIDGE_EXAMPLE,
                }
            );
            Ok(())
        }
        Command::Config(ConfigCommand::Check { file, role, json }) => {
            let cfg = if file.as_os_str() == "-" {
                validate(io::stdin().lock(), role)?
            } else {
                let file = File::open(file).map_err(|e| Failure("io", e.to_string()))?;
                validate(file, role)?
            };
            if json {
                println!(
                    "{}",
                    json!({"ok":true, "version":config::VERSION, "role":cfg.role_name(), "mode":cfg.mode})
                );
            } else {
                println!(
                    "Valid {} configuration (v{}).",
                    cfg.role_name(),
                    config::VERSION
                );
            }
            Ok(())
        }
    }
}

fn main() -> ExitCode {
    let cmd = Cli::parse().command;
    let json_output = matches!(
        cmd,
        Command::Identity { json: true, .. }
            | Command::Admin(AdminCommand::Status { json: true, .. })
            | Command::Config(ConfigCommand::Check { json: true, .. })
    );
    let server = matches!(cmd, Command::Server { .. });
    match run(cmd) {
        Ok(()) => ExitCode::SUCCESS,
        Err(Failure(code, message)) => {
            let error = json!({"ok":false,"error":code,"message":message});
            if json_output {
                println!("{error}");
            } else if server {
                eprintln!("{error}");
            } else {
                eprintln!("adbwire: {code}: {message}");
            }
            ExitCode::FAILURE
        }
    }
}
