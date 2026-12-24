//! What `ariatui` with no arguments does before opening the TUI: make sure a
//! daemon from this build is running, offering to set one up if not.

use std::{
    io::{IsTerminal, Write},
    process::Stdio,
    time::Duration,
};

use color_eyre::eyre::{Context, Result, bail};

use crate::{
    client::DaemonClient,
    daemon::{
        AppContext, lock,
        service::{self, Scope},
    },
};

/// Returns whether to go on and open the TUI.
pub async fn prepare(app: &AppContext) -> Result<bool> {
    if let Some(running) = lock::running(&app.paths.daemon_lock_file)
        && running.build_id == app.build_id
    {
        return Ok(true);
    }
    if !std::io::stdin().is_terminal() {
        return Ok(true);
    }
    let client = DaemonClient::new(&app.paths.socket_path, Duration::from_millis(800));
    if client.request(crate::api::Request::Ping).await.is_ok() {
        let build = client
            .snapshot()
            .await
            .map(|s| s.daemon.build_id)
            .unwrap_or_default();
        if build != app.build_id {
            update_outdated(app).await?;
        }
        return Ok(true);
    }
    start_missing(app).await
}

async fn update_outdated(app: &AppContext) -> Result<()> {
    println!("The running AriaTUI daemon is from a different build than this one.");
    let installed = [Scope::User, Scope::System]
        .into_iter()
        .filter(|scope| scope.unit_path(app).exists())
        .collect::<Vec<_>>();
    if installed.is_empty() {
        println!("It is not managed by systemd; restart it yourself to pick up this build.");
        return Ok(());
    }
    let mut options = installed
        .iter()
        .map(|scope| {
            let key = scope.label().chars().next().unwrap_or('u');
            (
                key,
                format!("update the {} service and restart it", scope.label()),
            )
        })
        .collect::<Vec<_>>();
    options.push(('k', "keep the running daemon".into()));
    let choice = prompt(&options)?;
    let Some(scope) = installed
        .into_iter()
        .find(|scope| scope.label().starts_with(choice))
    else {
        return Ok(());
    };
    scope.install(app)?;
    scope.restart()?;
    wait_for_daemon(app).await
}

async fn start_missing(app: &AppContext) -> Result<bool> {
    println!("The AriaTUI daemon is not running.");
    let mut options = Vec::new();
    if service::systemd_available() {
        for scope in [Scope::User, Scope::System] {
            let key = scope.label().chars().next().unwrap_or('u');
            let action = match (scope.unit_path(app).exists(), scope.installed_build(app)) {
                (true, Some(build)) if build == app.build_id => "start the installed",
                (true, _) => "update and start the installed",
                (false, _) => "install and start a",
            };
            options.push((key, format!("{action} {} service", scope.label())));
        }
    }
    options.extend([
        ('d', "run a daemon in the background until logout".into()),
        ('c', "continue without a daemon".into()),
        ('q', "quit".into()),
    ]);
    match prompt(&options)? {
        'q' => return Ok(false),
        'c' => return Ok(true),
        'd' => spawn_background(app)?,
        key => {
            let scope = if key == 's' {
                Scope::System
            } else {
                Scope::User
            };
            if scope.installed_build(app).as_deref() != Some(app.build_id.as_str()) {
                scope.install(app)?;
            }
            scope.enable_now()?;
        }
    }
    wait_for_daemon(app).await?;
    Ok(true)
}

fn spawn_background(app: &AppContext) -> Result<()> {
    let log = app.paths.state_dir.join("daemon.log");
    let file = std::fs::File::create(&log)
        .wrap_err_with(|| format!("failed to create {}", log.display()))?;
    let mut command = std::process::Command::new(&app.executable);
    command
        .arg("daemon")
        .stdin(Stdio::null())
        .stdout(file.try_clone()?)
        .stderr(file);
    // SAFETY: setsid is async-signal-safe; it detaches the daemon from this
    // terminal so closing it does not stop downloads.
    unsafe {
        std::os::unix::process::CommandExt::pre_exec(&mut command, || {
            libc::setsid();
            Ok(())
        });
    }
    command.spawn().wrap_err("failed to start the daemon")?;
    println!("Started the daemon; its log is {}", log.display());
    Ok(())
}

async fn wait_for_daemon(app: &AppContext) -> Result<()> {
    for _ in 0..40 {
        if lock::running(&app.paths.daemon_lock_file).is_some_and(|d| d.build_id == app.build_id) {
            return Ok(());
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
    bail!("the daemon did not start; check `journalctl --user -u ariatui-daemon` or the daemon log")
}

fn prompt(options: &[(char, String)]) -> Result<char> {
    for (key, label) in options {
        println!("  [{key}] {label}");
    }
    let keys = options.iter().map(|(key, _)| *key).collect::<String>();
    loop {
        print!("Choice [{keys}]: ");
        std::io::stdout().flush()?;
        let mut input = String::new();
        if std::io::stdin().read_line(&mut input)? == 0 {
            bail!("no choice made");
        }
        if let Some(choice) = input.trim().chars().next().map(|c| c.to_ascii_lowercase())
            && keys.contains(choice)
        {
            return Ok(choice);
        }
    }
}
