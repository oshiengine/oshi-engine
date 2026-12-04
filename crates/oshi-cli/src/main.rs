//! `oshi`: set up, run and manage an Oshi Engine instance from the terminal.

mod chat;
mod client;
mod commands;
mod contacts;
mod init;
mod logging;
mod logs;
mod novel;
mod serve;
mod travel;

use std::path::PathBuf;

use clap::{Parser, Subcommand};
use oshi_core::paths::DataPaths;

#[derive(Parser)]
#[command(
    name = "oshi",
    version,
    about = "Self-hosted runtime for a persistent AI character"
)]
struct Cli {
    /// Data directory (default: $OSHI_HOME or ~/.local/share/oshi)
    #[arg(long, global = true, env = "OSHI_HOME")]
    home: Option<PathBuf>,
    /// API base URL of a running engine (default: server.bind from oshi.toml and env)
    #[arg(long, global = true, env = "OSHI_URL")]
    url: Option<String>,
    /// API key (default: <home>/cli.key)
    #[arg(long, global = true, env = "OSHI_KEY", hide_env_values = true)]
    key: Option<String>,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Create a new instance: config, personality template, owner user and key
    Init(init::InitArgs),
    /// Run the engine under a supervisor that restarts it and rolls back failed updates
    Serve {
        /// Run the engine directly, without the supervising launcher
        #[arg(long)]
        no_supervise: bool,
    },
    /// The engine process itself (started by `oshi serve`)
    #[command(hide = true)]
    Daemon,
    /// What she is doing, how she feels, what is connected
    Status,
    /// Chat with her in the terminal as the owner
    Chat,
    /// Check config, database and model connections
    Doctor,
    /// Exit 0 when the engine answers /health (for container health checks)
    Health,
    /// API keys
    #[command(subcommand)]
    Key(commands::KeyCmd),
    /// Usernames and passwords for the web UI
    #[command(subcommand)]
    Login(commands::LoginCmd),
    /// Users, linked accounts and per-user features
    #[command(subcommand)]
    User(commands::UserCmd),
    /// The people she knows: users and the people of her life
    #[command(subcommand)]
    Contact(contacts::ContactCmd),
    /// Personality and profile
    #[command(subcommand)]
    Character(commands::CharacterCmd),
    /// Short memory, long memory and opinions
    #[command(subcommand)]
    Memory(commands::MemoryCmd),
    /// Her simulated day
    #[command(subcommand)]
    Life(commands::LifeCmd),
    /// Novel mode places
    #[command(subcommand)]
    Scene(novel::SceneCmd),
    /// Her avatar in novel mode (Live2D or Spine) and the runtimes that draw it
    #[command(subcommand, alias = "live2d")]
    Avatar(novel::AvatarCmd),
    /// Places she knows: her home, work, people's homes, made-up places
    #[command(subcommand)]
    Place(travel::PlaceCmd),
    /// Travel times between places
    #[command(subcommand)]
    Travel(travel::TravelCmd),
    /// Install and manage modules from the store
    #[command(subcommand)]
    Module(commands::ModuleCmd),
    /// Engine updates and backups
    #[command(subcommand)]
    Update(commands::UpdateCmd),
    /// Show where things are
    #[command(subcommand)]
    Config(commands::ConfigCmd),
    /// Every message in and out, on every platform
    #[command(subcommand)]
    Log(logs::LogCmd),
    /// Debug mode: prompts, answers, tool calls and her decisions (owner only)
    #[command(subcommand)]
    Debug(logs::DebugCmd),
}

fn main() -> std::process::ExitCode {
    let cli = Cli::parse();
    let paths = DataPaths::new(cli.home.clone().unwrap_or_else(DataPaths::default_root));
    let locale = oshi_core::config::EngineConfig::load_effective(&paths)
        .map(|c| c.locale.default)
        .unwrap_or_else(|_| "en".into());
    oshi_i18n::init(&locale);

    let rt = match tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
    {
        Ok(rt) => rt,
        Err(e) => {
            eprintln!(
                "{}",
                oshi_i18n::ta("cli-runtime-failed", &[("error", &e.to_string())])
            );
            return std::process::ExitCode::FAILURE;
        }
    };
    let result = rt.block_on(run(cli, paths));
    match result {
        Ok(code) => std::process::ExitCode::from(code),
        Err(e) => {
            eprintln!(
                "{}",
                oshi_i18n::ta("cli-error", &[("error", &format!("{e:#}"))])
            );
            std::process::ExitCode::FAILURE
        }
    }
}

/// 0 when `/health` answers within 4 seconds, else 1. A wildcard bind
/// address is reached through loopback.
async fn health(paths: &DataPaths, url: Option<String>) -> u8 {
    let base = url.unwrap_or_else(|| {
        let bind = oshi_core::config::EngineConfig::load_effective(paths)
            .map(|c| c.server.bind)
            .unwrap_or_else(|_| "127.0.0.1:7420".into());
        let bind = bind
            .replace("0.0.0.0", "127.0.0.1")
            .replace("[::]", "[::1]");
        format!("http://{bind}")
    });
    let client = reqwest::Client::new();
    let ok = client
        .get(format!("{}/health", base.trim_end_matches('/')))
        .timeout(std::time::Duration::from_secs(4))
        .send()
        .await
        .is_ok_and(|r| r.status().is_success());
    if ok { 0 } else { 1 }
}

async fn run(cli: Cli, paths: DataPaths) -> anyhow::Result<u8> {
    let api = || client::Api::new(&paths, cli.url.clone(), cli.key.clone());
    match cli.command {
        Command::Init(args) => init::run(&paths, args).map(|_| 0),
        Command::Serve { no_supervise } => {
            if std::env::var("OSHI_AUTO_INIT").is_ok_and(|v| matches!(v.trim(), "1" | "true")) {
                init::auto(&paths)?;
            }
            if no_supervise {
                serve::daemon(&paths).await
            } else {
                serve::launcher(&paths).await
            }
        }
        Command::Daemon => serve::daemon(&paths).await,
        Command::Status => commands::status(&api()?).await.map(|_| 0),
        Command::Chat => chat::run(&api()?).await.map(|_| 0),
        Command::Doctor => commands::doctor(&paths, cli.url.clone(), cli.key.clone())
            .await
            .map(|_| 0),
        Command::Health => Ok(health(&paths, cli.url.clone()).await),
        Command::Key(c) => commands::key(&api()?, c).await.map(|_| 0),
        Command::Login(c) => commands::login(&api()?, c).await.map(|_| 0),
        Command::User(c) => commands::user(&api()?, c).await.map(|_| 0),
        Command::Contact(c) => contacts::contact(&api()?, c).await.map(|_| 0),
        Command::Character(c) => commands::character(&paths, &api()?, c).await.map(|_| 0),
        Command::Memory(c) => commands::memory(&paths, &api()?, c).await.map(|_| 0),
        Command::Life(c) => commands::life(&api()?, c).await.map(|_| 0),
        Command::Scene(c) => novel::scene(&api()?, c).await.map(|_| 0),
        Command::Avatar(c) => novel::avatar(&api()?, c).await.map(|_| 0),
        Command::Place(c) => travel::place(&api()?, c).await.map(|_| 0),
        Command::Travel(c) => travel::travel(&api()?, c).await.map(|_| 0),
        Command::Module(c) => commands::module(&api()?, c).await.map(|_| 0),
        Command::Update(c) => commands::update(&paths, &api()?, c).await.map(|_| 0),
        Command::Config(c) => commands::config(&paths, c).map(|_| 0),
        Command::Log(c) => logs::log(&api()?, c).await.map(|_| 0),
        Command::Debug(c) => logs::debug(&api()?, c).await.map(|_| 0),
    }
}
