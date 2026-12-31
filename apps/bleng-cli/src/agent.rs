//! The macOS launchd declaration for the desktop daemon.
//!
//! Why a launchd agent at all: the daemon must be the process macOS attributes the
//! Bluetooth (TCC) permission to, and it should exist after a reboot. A process a
//! terminal started is neither — its grant belongs to the terminal, and it dies with
//! the shell. A per-user LaunchAgent fixes both, and the plist is the whole
//! declaration.
//!
//! This module owns **writing that declaration**. It never runs `launchctl`: loading
//! a login item is a human action (the same rule as signing, keychain and TCC), so
//! the caller prints the exact command instead. Writing the plist is itself explicit
//! (`bleng-desktop agent install`) and reversible (`bleng-desktop agent uninstall`).

use std::path::{Path, PathBuf};

/// Reverse-DNS label, also the plist filename and the `launchctl` job name.
pub const LABEL: &str = "dev.blengine.desktop";

/// `sockaddr_un.sun_path` is 104 bytes on Darwin/Linux, terminator included.
pub const MAX_SOCKET_PATH_BYTES: usize = 103;

/// Everything one agent needs. Paths are absolute: launchd does not run a shell, so
/// nothing here may depend on a working directory, `PATH` or an exported variable.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AgentPlan {
    /// Where the plist is written (`~/Library/LaunchAgents/<label>.plist`).
    pub plist_path: PathBuf,
    /// The `bleng-desktop` binary the job execs.
    pub program: PathBuf,
    /// `serve --backend <backend>`: recorded at install time, not read from the job's
    /// environment, so a restart cannot silently switch backends.
    pub backend: String,
    /// The socket the daemon owns. Pinned and explicit: a `$TMPDIR` default would make
    /// the agent's socket depend on how launchd and the terminal each computed it.
    pub socket: PathBuf,
    /// launchd redirects the job's stdout/stderr here (it has no terminal).
    pub stdout_log: PathBuf,
    pub stderr_log: PathBuf,
}

impl AgentPlan {
    /// Builds the plan for one user directory layout.
    pub fn for_home(home: &Path, program: PathBuf, backend: String) -> Self {
        Self {
            plist_path: home
                .join("Library")
                .join("LaunchAgents")
                .join(format!("{LABEL}.plist")),
            program,
            backend,
            socket: socket_path(home),
            stdout_log: log_path(home, "stdout"),
            stderr_log: log_path(home, "stderr"),
        }
    }

    /// The plist body.
    ///
    /// `KeepAlive` is `SuccessfulExit: false`: a crashed or killed daemon is restarted,
    /// a clean `SIGTERM` exit is not, so stopping the job does not fight launchd.
    /// `ProcessType Interactive` keeps launchd from throttling the process as
    /// background work, which would delay Bluetooth callbacks.
    pub fn plist(&self) -> String {
        let arguments = [
            self.program.as_os_str().to_string_lossy().to_string(),
            "serve".to_owned(),
            "--backend".to_owned(),
            self.backend.clone(),
            "--socket".to_owned(),
            self.socket.as_os_str().to_string_lossy().to_string(),
        ];
        let mut body = String::from(
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
             <!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \
             \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n\
             <plist version=\"1.0\">\n\
             <dict>\n",
        );
        body.push_str(&format!(
            "  <key>Label</key>\n  <string>{}</string>\n",
            LABEL
        ));
        body.push_str("  <key>ProgramArguments</key>\n  <array>\n");
        for argument in arguments {
            body.push_str(&format!("    <string>{}</string>\n", xml_escape(&argument)));
        }
        body.push_str("  </array>\n");
        body.push_str("  <key>RunAtLoad</key>\n  <true/>\n");
        body.push_str("  <key>KeepAlive</key>\n  <dict>\n    <key>SuccessfulExit</key>\n    <false/>\n  </dict>\n");
        body.push_str("  <key>ProcessType</key>\n  <string>Interactive</string>\n");
        body.push_str(&format!(
            "  <key>StandardOutPath</key>\n  <string>{}</string>\n",
            xml_escape(&self.stdout_log.as_os_str().to_string_lossy())
        ));
        body.push_str(&format!(
            "  <key>StandardErrorPath</key>\n  <string>{}</string>\n",
            xml_escape(&self.stderr_log.as_os_str().to_string_lossy())
        ));
        body.push_str("</dict>\n</plist>\n");
        body
    }

    /// Writes the plist, creating the directories it needs (`0755`), and tightens the
    /// socket's parent to `0700` — that directory is what keeps other users out of the
    /// socket, exactly as `bind` does for a terminal-launched daemon.
    pub fn write(&self) -> Result<(), String> {
        use std::os::unix::fs::PermissionsExt;

        self.validate()?;
        if let Some(parent) = self
            .plist_path
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
        {
            std::fs::create_dir_all(parent)
                .map_err(|error| format!("cannot create {}: {error}", parent.display()))?;
        }
        for log in [&self.stdout_log, &self.stderr_log] {
            if let Some(parent) = log.parent().filter(|parent| !parent.as_os_str().is_empty())
                && !parent.exists()
            {
                std::fs::create_dir_all(parent)
                    .map_err(|error| format!("cannot create {}: {error}", parent.display()))?;
                let _ = std::fs::set_permissions(parent, std::fs::Permissions::from_mode(0o700));
            }
        }
        if let Some(parent) = self
            .socket
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
            && !parent.exists()
        {
            std::fs::create_dir_all(parent)
                .map_err(|error| format!("cannot create {}: {error}", parent.display()))?;
            std::fs::set_permissions(parent, std::fs::Permissions::from_mode(0o700))
                .map_err(|error| format!("cannot restrict {}: {error}", parent.display()))?;
        }
        std::fs::write(&self.plist_path, self.plist())
            .map_err(|error| format!("cannot write {}: {error}", self.plist_path.display()))?;
        std::fs::set_permissions(&self.plist_path, std::fs::Permissions::from_mode(0o644)).map_err(
            |error| {
                format!(
                    "cannot set permissions on {}: {error}",
                    self.plist_path.display()
                )
            },
        )
    }

    /// Refuses a socket path the kernel cannot represent.
    ///
    /// `sockaddr_un.sun_path` holds 104 bytes including the terminator, and a
    /// LaunchAgent's socket is under the user's home — a long account name can make the
    /// obvious path unbindable. Finding that out at install time (with the fix in the
    /// message) beats emitting a plist whose job can never start.
    pub fn validate(&self) -> Result<(), String> {
        use std::os::unix::ffi::OsStrExt;

        if !self.socket.is_absolute() {
            return Err(format!(
                "the socket path must be absolute so launchd can bind it regardless of working directory: {}; pass an absolute path to --socket",
                self.socket.display()
            ));
        }
        let bytes = self.socket.as_os_str().as_bytes();
        if bytes.iter().any(|&byte| byte < 0x20 || byte == 0x7f) {
            return Err(format!(
                "the socket path must not contain control characters: {:?}",
                self.socket
            ));
        }
        let length = bytes.len();
        if length > MAX_SOCKET_PATH_BYTES {
            return Err(format!(
                "the socket path is {length} bytes but a Unix socket address holds at most \
                 {MAX_SOCKET_PATH_BYTES}: {}; pass --socket with a shorter path",
                self.socket.display()
            ));
        }
        Ok(())
    }

    /// `launchctl` commands a person runs, with the plist path quoted for a shell.
    pub fn human_commands(&self) -> String {
        let path = self.plist_path.display();
        format!(
            "launchctl bootstrap gui/$(id -u) \"{path}\"\n\
             launchctl bootout gui/$(id -u)/{LABEL}"
        )
    }
}

/// `~/Library/Application Support/bleng-desktop/desktop.sock`.
///
/// Not `$TMPDIR`: launchd and a terminal can compute different temp directories (an ssh
/// session differs), and a daemon whose socket moves is a daemon CLI clients cannot
/// find. This path is stable for a user and readable only by them (`0700` parent).
pub fn socket_path(home: &Path) -> PathBuf {
    home.join("Library")
        .join("Application Support")
        .join("bleng-desktop")
        .join("desktop.sock")
}

/// `~/Library/Logs/bleng-desktop/<stream>.log`, where launchd puts a job's output.
pub fn log_path(home: &Path, stream: &str) -> PathBuf {
    home.join("Library")
        .join("Logs")
        .join("bleng-desktop")
        .join(format!("{stream}.log"))
}

/// The plist, escaped for XML text nodes. A home directory may contain `&` or `<`.
fn xml_escape(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

/// Reads the plist back if it exists. `None` means "not installed".
pub fn installed_plist(path: &Path) -> Option<String> {
    std::fs::read_to_string(path).ok()
}

fn xml_unescape(value: &str) -> String {
    value
        .replace("&quot;", "\"")
        .replace("&gt;", ">")
        .replace("&lt;", "<")
        .replace("&amp;", "&")
}

/// Extracts the `--socket` argument recorded in an installed launchd plist, if present.
pub(crate) fn socket_from_plist(body: &str) -> Option<PathBuf> {
    let mut lines = body.lines().map(str::trim);
    while let Some(line) = lines.next() {
        if line == "<string>--socket</string>" {
            let next = lines.next()?;
            let raw = next.strip_prefix("<string>")?.strip_suffix("</string>")?;
            let path = xml_unescape(raw);
            return (!path.is_empty()).then(|| PathBuf::from(path));
        }
    }
    None
}

/// Removes the plist. `Ok(false)` means there was nothing to remove.
pub fn remove(path: &Path) -> Result<bool, String> {
    match std::fs::remove_file(path) {
        Ok(()) => Ok(true),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(format!("cannot remove {}: {error}", path.display())),
    }
}

#[derive(clap::Args)]
pub(crate) struct AgentArgs {
    #[command(subcommand)]
    action: AgentAction,
}

#[derive(clap::Subcommand)]
enum AgentAction {
    /// Write the launchd plist (does not load it; prints the command a person runs)
    Install(AgentInstallArgs),
    /// Report the plist and whether a daemon answers on its socket
    Status(AgentStatusArgs),
    /// Remove the plist (a running daemon is left alone)
    Uninstall(AgentUninstallArgs),
}

#[derive(clap::Args)]
struct AgentInstallArgs {
    /// Backend the agent's daemon serves; recorded in the plist, not read at run time
    #[arg(long, value_parser = bleng::BackendChoice::parse, default_value = "apple")]
    backend: bleng::BackendChoice,
    /// Socket the agent's daemon owns
    #[arg(long)]
    socket: Option<PathBuf>,
    /// Directory to write the plist into
    #[arg(long)]
    directory: Option<PathBuf>,
    #[arg(long)]
    json: bool,
}

#[derive(clap::Args)]
struct AgentStatusArgs {
    /// Socket the agent's daemon is expected to own
    #[arg(long)]
    socket: Option<PathBuf>,
    /// Directory the plist was written into
    #[arg(long)]
    directory: Option<PathBuf>,
    #[arg(long)]
    json: bool,
}

#[derive(clap::Args)]
struct AgentUninstallArgs {
    /// Directory the plist was written into
    #[arg(long)]
    directory: Option<PathBuf>,
    #[arg(long)]
    json: bool,
}

fn agent_plan(
    program: PathBuf,
    backend: bleng::BackendChoice,
    socket: Option<PathBuf>,
    directory: Option<PathBuf>,
) -> Result<AgentPlan, crate::CliError> {
    let home = std::env::var_os("HOME").map(PathBuf::from).ok_or_else(|| {
        crate::CliError::Serve("HOME is not set; cannot locate ~/Library".to_owned())
    })?;
    let mut plan = AgentPlan::for_home(&home, program, backend.label().to_owned());
    if let Some(directory) = directory {
        plan.plist_path = directory.join(format!("{LABEL}.plist"));
    }
    if let Some(socket) = socket {
        plan.socket = socket;
    }
    Ok(plan)
}

pub(crate) async fn cmd_agent(args: AgentArgs) -> Result<(), crate::CliError> {
    if !cfg!(target_os = "macos") {
        return Err(crate::CliError::Usage(
            "`agent` manages launchd jobs, which exist only on macOS".to_owned(),
        ));
    }
    match args.action {
        AgentAction::Install(args) => {
            let program = std::env::current_exe().map_err(|error| {
                crate::CliError::Serve(format!("cannot resolve the running binary: {error}"))
            })?;
            // An absolute, symlink-free path: the job is exec'd by launchd, not by a shell.
            let program = std::fs::canonicalize(&program).unwrap_or(program);
            let plan = agent_plan(program, args.backend, args.socket, args.directory)?;
            plan.write().map_err(crate::CliError::Serve)?;
            if args.json {
                println!(
                    "{}",
                    serde_json::json!({
                        "label": LABEL,
                        "plist": plan.plist_path,
                        "program": plan.program,
                        "backend": plan.backend,
                        "socket": plan.socket,
                        "stdout": plan.stdout_log,
                        "stderr": plan.stderr_log,
                        "loaded": false,
                    })
                );
                return Ok(());
            }
            println!("agent: label {LABEL}");
            println!("agent: wrote {}", plan.plist_path.display());
            println!(
                "agent: program {} (backend {})",
                plan.program.display(),
                plan.backend
            );
            println!("agent: socket {}", plan.socket.display());
            println!(
                "agent: logs {} + {}",
                plan.stdout_log.display(),
                plan.stderr_log.display()
            );
            if plan.program.to_string_lossy().contains("/.work/") {
                println!(
                    "agent: note: that binary is a build artifact under .work; re-run \
                     `bleng-desktop agent install` from the build you want to keep (a release build, \
                     or after `pixi run just work-clean`)"
                );
            }
            println!(
                "agent: reach that daemon from a shell with\n        export BLENG_DESKTOP_SOCKET=\"{}\"",
                plan.socket.display()
            );
            println!(
                "agent: not loaded yet — launchd reads ~/Library/LaunchAgents at login, or load \
                 it now (human step, this command never runs launchctl):"
            );
            for line in plan.human_commands().lines() {
                println!("        {line}");
            }
            println!(
                "agent: the first start asks macOS for Bluetooth permission — the terminal's \
                 grant does not carry over to a launchd job. Answer the prompt (or add \
                 `bleng-desktop` in System Settings → Privacy & Security → Bluetooth); until \
                 then the job fails \
                 closed and launchd retries it."
            );
            Ok(())
        }
        AgentAction::Status(args) => {
            let program =
                std::env::current_exe().unwrap_or_else(|_| PathBuf::from("bleng-desktop"));
            let program = std::fs::canonicalize(&program).unwrap_or(program);
            let explicit_socket = args.socket.is_some();
            let mut plan = agent_plan(
                program,
                bleng::BackendChoice::InMemory,
                args.socket,
                args.directory,
            )?;
            let plist_body = installed_plist(&plan.plist_path);
            let installed = plist_body.is_some();
            if !explicit_socket
                && let Some(recorded) = plist_body.as_deref().and_then(socket_from_plist)
            {
                plan.socket = recorded;
            }
            let owner = bleng_server::serve::probe_owner(&plan.socket).await;
            if args.json {
                println!(
                    "{}",
                    serde_json::json!({
                        "label": LABEL,
                        "plist": plan.plist_path,
                        "installed": installed,
                        "socket": plan.socket,
                        "owner": owner,
                    })
                );
                return Ok(());
            }
            println!("agent: label {LABEL}");
            println!(
                "agent: plist {} ({})",
                plan.plist_path.display(),
                if installed { "installed" } else { "missing" }
            );
            match &owner {
                Some(owner) => println!(
                    "agent: socket {} (answering: {owner})",
                    plan.socket.display()
                ),
                None => {
                    println!(
                        "agent: socket {} (no daemon answers)",
                        plan.socket.display()
                    );
                    if installed {
                        // The plist exists but nothing is listening: the job's own output is
                        // the only place that says why (a backend that is not linked into
                        // the binary, a port/path clash, a crash loop).
                        println!(
                            "agent: the job's output is in {} (and `launchctl print \
                             gui/$(id -u)/{}` shows its state)",
                            plan.stderr_log.display(),
                            LABEL
                        );
                    }
                }
            }
            Ok(())
        }
        AgentAction::Uninstall(args) => {
            let program =
                std::env::current_exe().unwrap_or_else(|_| PathBuf::from("bleng-desktop"));
            let plan = agent_plan(
                program,
                bleng::BackendChoice::InMemory,
                None,
                args.directory,
            )?;
            let removed = remove(&plan.plist_path).map_err(crate::CliError::Serve)?;
            if args.json {
                println!(
                    "{}",
                    serde_json::json!({"plist": plan.plist_path, "removed": removed})
                );
                return Ok(());
            }
            if removed {
                println!("agent: removed {}", plan.plist_path.display());
            } else {
                println!("agent: no plist at {}", plan.plist_path.display());
            }
            println!(
                "agent: a job loaded in this login session keeps running; a person stops it \
                 with: launchctl bootout gui/$(id -u)/{}",
                LABEL
            );
            Ok(())
        }
    }
}

#[cfg(test)]
#[path = "agent_tests.rs"]
mod tests;
