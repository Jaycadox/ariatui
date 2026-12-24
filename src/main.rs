mod api;
mod binary_info;
mod bootstrap;
mod cli;
mod client;
mod config;
mod control;
mod daemon;
mod eta;
mod history;
mod links;
mod list_view;
mod paths;
mod persist;
mod qbt;
mod routing;
mod schedule;
mod servers;
mod speed;
mod starlink;
mod state;
mod torrent_engine;
mod tui;
mod units;
mod web;
mod webhook;

use std::sync::Arc;

use clap::Parser;
use color_eyre::eyre::Result;

use crate::{
    cli::{Cli, Commands, ServiceCommands},
    config::AppConfig,
    daemon::{AppContext, service::Scope},
    paths::AppPaths,
};

#[tokio::main]
async fn main() -> Result<()> {
    color_eyre::install()?;
    let cli = Cli::parse();
    let default_filter = if cli.verbose {
        "ariatui=debug"
    } else {
        "ariatui=info"
    };
    tracing_subscriber::fmt()
        .with_writer(std::io::stderr)
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| default_filter.into()),
        )
        .init();

    let mut paths = AppPaths::discover()?;
    paths.ensure_dirs()?;
    let config = AppConfig::load_or_create(&paths.config_file)?;
    config.apply_to(&mut paths);

    let command = cli.command.clone().unwrap_or(Commands::Ui);
    if control::is_control_command(&command) {
        if let Err(error) = control::run(&cli, &paths, command).await {
            std::process::exit(control::report_error(&cli, &error));
        }
        return Ok(());
    }

    let app = AppContext {
        paths,
        config,
        executable: binary_info::current_executable()?,
        build_id: binary_info::BUILD_ID.to_string(),
    };
    match command {
        Commands::Daemon => daemon::run(app).await,
        Commands::Ui => {
            let app = Arc::new(app);
            let server = match &cli.server {
                Some(input) => Some(control::find_server(&app.paths, input).await?),
                // Only this machine's own daemon may need starting.
                None if cli.command.is_none() && !bootstrap::prepare(&app).await? => {
                    return Ok(());
                }
                None => None,
            };
            tui::run(app, server).await
        }
        Commands::Service { command } => {
            let scope = |system: bool| if system { Scope::System } else { Scope::User };
            match command {
                ServiceCommands::Install(target) => {
                    let scope = scope(target.system);
                    scope.install(&app)?;
                    scope.enable_now()
                }
                ServiceCommands::Uninstall(target) => scope(target.system).uninstall(&app),
                ServiceCommands::Start(target) => scope(target.system).start(),
                ServiceCommands::Restart(target) => scope(target.system).restart(),
                ServiceCommands::Status => {
                    for scope in [Scope::User, Scope::System] {
                        println!(
                            "{} service: {}, {}",
                            scope.label(),
                            if scope.unit_path(&app).exists() {
                                "installed"
                            } else {
                                "not installed"
                            },
                            if scope.is_active() {
                                "active"
                            } else {
                                "inactive"
                            },
                        );
                    }
                    Ok(())
                }
            }
        }
        _ => unreachable!("control commands return early"),
    }
}
