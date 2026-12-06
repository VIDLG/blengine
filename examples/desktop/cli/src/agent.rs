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
        if let Some(parent) = self.plist_path.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|error| format!("cannot create {}: {error}", parent.display()))?;
        }
        for log in [&self.stdout_log, &self.stderr_log] {
            if let Some(parent) = log.parent()
                && !parent.exists()
            {
                std::fs::create_dir_all(parent)
                    .map_err(|error| format!("cannot create {}: {error}", parent.display()))?;
                let _ = std::fs::set_permissions(parent, std::fs::Permissions::from_mode(0o700));
            }
        }
        if let Some(parent) = self.socket.parent()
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

        let length = self.socket.as_os_str().as_bytes().len();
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

/// Removes the plist. `Ok(false)` means there was nothing to remove.
pub fn remove(path: &Path) -> Result<bool, String> {
    match std::fs::remove_file(path) {
        Ok(()) => Ok(true),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(format!("cannot remove {}: {error}", path.display())),
    }
}

#[cfg(test)]
#[path = "agent_tests.rs"]
mod tests;
