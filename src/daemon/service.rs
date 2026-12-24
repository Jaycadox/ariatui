//! systemd units that keep the daemon running.

use std::{fs, path::Path, process::Command};

use color_eyre::eyre::{Context, Result, bail};

use super::AppContext;

pub const SERVICE_NAME: &str = "ariatui-daemon.service";

/// Which systemd instance manages the unit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scope {
    /// `systemctl --user`: runs while the user has a session (or lingers).
    User,
    /// A system unit running as this user: starts at boot.
    System,
}

impl Scope {
    pub fn label(self) -> &'static str {
        match self {
            Self::User => "user",
            Self::System => "system",
        }
    }

    pub fn unit_path(self, app: &AppContext) -> &Path {
        match self {
            Self::User => &app.paths.user_service_file,
            Self::System => &app.paths.system_service_file,
        }
    }

    fn systemctl(self, args: &[&str]) -> Command {
        let mut command = match self {
            Self::User => {
                let mut command = Command::new("systemctl");
                command.arg("--user");
                command
            }
            Self::System => {
                let mut command = Command::new("sudo");
                command.arg("systemctl");
                command
            }
        };
        command.args(args);
        command
    }

    pub fn install(self, app: &AppContext) -> Result<()> {
        let path = self.unit_path(app);
        let unit = unit_file(app, self)?;
        match self {
            Self::User => {
                if let Some(parent) = path.parent() {
                    fs::create_dir_all(parent)?;
                }
                fs::write(path, unit)
                    .wrap_err_with(|| format!("failed to write {}", path.display()))?;
            }
            Self::System => {
                let temp =
                    std::env::temp_dir().join(format!("{SERVICE_NAME}.{}", std::process::id()));
                fs::write(&temp, unit)?;
                let result = run(Command::new("sudo").args([
                    "install",
                    "-m",
                    "0644",
                    &temp.display().to_string(),
                    &path.display().to_string(),
                ]));
                let _ = fs::remove_file(&temp);
                result?;
            }
        }
        run(&mut self.systemctl(&["daemon-reload"]))?;
        println!("Installed {}", path.display());
        Ok(())
    }

    pub fn uninstall(self, app: &AppContext) -> Result<()> {
        let path = self.unit_path(app);
        let _ = run(&mut self.systemctl(&["disable", "--now", SERVICE_NAME]));
        if path.exists() {
            match self {
                Self::User => fs::remove_file(path)?,
                Self::System => {
                    run(Command::new("sudo").args(["rm", "-f", &path.display().to_string()]))?
                }
            }
        }
        run(&mut self.systemctl(&["daemon-reload"]))?;
        println!("Removed {}", path.display());
        Ok(())
    }

    pub fn enable_now(self) -> Result<()> {
        run(&mut self.systemctl(&["enable", "--now", SERVICE_NAME]))
    }

    pub fn start(self) -> Result<()> {
        run(&mut self.systemctl(&["start", SERVICE_NAME]))
    }

    pub fn restart(self) -> Result<()> {
        run(&mut self.systemctl(&["restart", SERVICE_NAME]))
    }

    pub fn is_active(self) -> bool {
        let mut command = Command::new("systemctl");
        if self == Self::User {
            command.arg("--user");
        }
        command
            .args(["is-active", "--quiet", SERVICE_NAME])
            .status()
            .is_ok_and(|status| status.success())
    }

    /// The build the installed unit was written for, if any.
    pub fn installed_build(self, app: &AppContext) -> Option<String> {
        let unit = fs::read_to_string(self.unit_path(app)).ok()?;
        unit.lines()
            .find_map(|line| line.strip_prefix("Environment=ARIATUI_BUILD_ID="))
            .map(|value| value.trim().to_string())
    }
}

pub fn systemd_available() -> bool {
    Path::new("/run/systemd/system").exists() && which::which("systemctl").is_ok()
}

fn unit_file(app: &AppContext, scope: Scope) -> Result<String> {
    let exec = app.executable.display();
    let build = &app.build_id;
    Ok(match scope {
        Scope::User => format!(
            "[Unit]\nDescription=AriaTUI daemon\nAfter=network-online.target\n\n\
             [Service]\nEnvironment=ARIATUI_BUILD_ID={build}\nExecStart={exec} daemon\n\
             Restart=always\nRestartSec=2\n\n[Install]\nWantedBy=default.target\n"
        ),
        Scope::System => {
            let home = std::env::var("HOME").wrap_err("HOME is not set")?;
            let user = std::env::var("USER").wrap_err("USER is not set")?;
            // SAFETY: getuid has no preconditions.
            let uid = unsafe { libc::getuid() };
            format!(
                "[Unit]\nDescription=AriaTUI daemon\n\
                 After=network-online.target user-runtime-dir@{uid}.service\n\
                 Requires=user-runtime-dir@{uid}.service\n\n\
                 [Service]\nUser={user}\nEnvironment=HOME={home}\n\
                 Environment=XDG_CONFIG_HOME={home}/.config\n\
                 Environment=XDG_STATE_HOME={home}/.local/state\n\
                 Environment=XDG_RUNTIME_DIR=/run/user/{uid}\n\
                 Environment=ARIATUI_BUILD_ID={build}\nExecStart={exec} daemon\n\
                 Restart=always\nRestartSec=2\n\n[Install]\nWantedBy=multi-user.target\n"
            )
        }
    })
}

fn run(command: &mut Command) -> Result<()> {
    let status = command
        .status()
        .wrap_err_with(|| format!("failed to run {command:?}"))?;
    if !status.success() {
        bail!("{command:?} failed with {status}");
    }
    Ok(())
}
