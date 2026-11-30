//! The core as a named Login Item (fork issue 478): `hc server login-item`
//! registers the bundle's LaunchAgent with SMAppService, and at a graphical
//! login that agent runs `herdr-core --hc-login` once.
//!
//! `--hc-login` does what `hc server start` does, from the login shell so
//! terminals get the same settings as a core started from a terminal: it
//! connects to a running core or starts one, then exits. The agent is not
//! kept alive, so launchd never restarts or supervises the core, and the core
//! still detaches into its own launchd job (`macos_launchd`).

use std::ffi::{CStr, OsStr, OsString};
use std::io::{self, Read};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use super::LoginItem;
use super::macos_objc::{Id, Runtime, Sel};
use crate::rpc::RpcError;

const SENTINEL: &str = "--hc-login";
const PLIST: &str = concat!(env!("HC_MACOS_IDENTIFIER"), ".login.plist");
const START_TIMEOUT: Duration = Duration::from_secs(60);
/// What LaunchServices sets for an app it opens. A core started from such a
/// launch must not hand them to its terminals: an `hc` typed there would
/// otherwise look like another Finder open.
pub(super) const LAUNCH_SERVICES_VARS: [&str; 2] = ["__CFBundleIdentifier", "XPC_SERVICE_NAME"];

/// Run before anything else: `herdr-core --hc-login` starts the core and exits.
pub fn startup() {
    let args: Vec<OsString> = std::env::args_os().skip(1).collect();
    if args.len() != 1 || args[0] != SENTINEL {
        return;
    }
    let code = match current_bundle_exe().and_then(|exe| start_core_from_login_shell(&exe)) {
        Ok(()) => 0,
        Err(error) => {
            eprintln!("hc: login start failed: {error}");
            1
        }
    };
    std::process::exit(code);
}

/// The bundle's own executable, resolved through any `~/.local/bin` link.
pub(super) fn current_bundle_exe() -> io::Result<PathBuf> {
    std::env::current_exe()?.canonicalize()
}

/// The account's login shell, from the user database rather than `$SHELL`,
/// which a LaunchServices or launchd start may not carry.
fn login_shell() -> PathBuf {
    // SAFETY: getpwuid returns a record owned by libc or null; pw_shell is a
    // NUL-terminated string inside it, copied before any other libc call.
    let shell = unsafe {
        let record = libc::getpwuid(libc::getuid());
        if record.is_null() || (*record).pw_shell.is_null() {
            None
        } else {
            Some(OsStr::from_bytes(CStr::from_ptr((*record).pw_shell).to_bytes()).to_owned())
        }
    };
    shell.filter(|s| !s.is_empty()).map(PathBuf::from).unwrap_or_else(|| PathBuf::from("/bin/zsh"))
}

/// The command that starts (or finds) the core from a login shell: the shell
/// reads the login profile, so the core keeps that environment for terminals.
pub(super) fn login_start_command(shell: &Path, exe: &Path) -> Command {
    let mut cmd = Command::new(shell);
    cmd.arg("-l").arg("-c").arg(r#"exec "$0" server start --json"#).arg(exe);
    for var in LAUNCH_SERVICES_VARS {
        cmd.env_remove(var);
    }
    cmd.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::piped());
    cmd
}

/// `hc server start` through the login shell, bounded in time.
pub(super) fn start_core_from_login_shell(exe: &Path) -> io::Result<()> {
    let mut child = login_start_command(&login_shell(), exe).spawn()?;
    let mut stderr = child.stderr.take();
    let deadline = Instant::now() + START_TIMEOUT;
    let status = loop {
        if let Some(status) = child.try_wait()? {
            break status;
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            return Err(io::Error::new(io::ErrorKind::TimedOut, "the core did not start within 60 s"));
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    if status.success() {
        return Ok(());
    }
    let mut text = String::new();
    if let Some(stderr) = stderr.as_mut() {
        let _ = stderr.take(4096).read_to_string(&mut text);
    }
    let last = text.lines().rev().find(|line| !line.trim().is_empty()).unwrap_or("no message");
    Err(io::Error::other(format!("hc server start failed: {}", last.trim())))
}

/// `SMAppService.status`, as `hc server login-item status` names it.
pub(super) fn status_name(status: isize) -> &'static str {
    match status {
        0 => "off",
        1 => "on",
        2 => "needs_approval",
        3 => "not_found",
        _ => "unknown",
    }
}

pub fn login_item(action: LoginItem) -> Result<Value, RpcError> {
    reexec_from_bundle()?;
    let runtime = Runtime::load(&[c"/System/Library/Frameworks/ServiceManagement.framework/ServiceManagement"])
        .map_err(|e| RpcError::new("unsupported", format!("login items need ServiceManagement: {e}"), ""))?;
    let class = runtime.class(c"SMAppService");
    if class.is_null() {
        return Err(RpcError::new("unsupported", "login items need macOS 13 or newer", ""));
    }
    // SAFETY: agentServiceWithPlistName:, registerAndReturnError:,
    // unregisterAndReturnError: and status have these signatures (macOS 13+);
    // the error out-pointer is a local the call may fill.
    let (status, error) = unsafe {
        let service_of: unsafe extern "C" fn(Id, Sel, Id) -> Id = runtime.send();
        let change: unsafe extern "C" fn(Id, Sel, *mut Id) -> i8 = runtime.send();
        let status_of: unsafe extern "C" fn(Id, Sel) -> isize = runtime.send();
        let service = service_of(class, runtime.sel(c"agentServiceWithPlistName:"), runtime.string(PLIST));
        if service.is_null() {
            return Err(RpcError::new("not_found", format!("no {PLIST} in this bundle"), "reinstall Herdr Core"));
        }
        let mut error: Id = std::ptr::null_mut();
        let failed = match action {
            LoginItem::On => change(service, runtime.sel(c"registerAndReturnError:"), &mut error) == 0,
            LoginItem::Off => change(service, runtime.sel(c"unregisterAndReturnError:"), &mut error) == 0,
            LoginItem::Status => false,
        };
        (status_of(service, runtime.sel(c"status")), failed.then(|| runtime.text(error)))
    };
    let name = status_name(status);
    // Turning off what is already off is done, not an error.
    if let Some(message) = error.filter(|_| !(action == LoginItem::Off && name == "off")) {
        return Err(RpcError::new(
            "refused",
            format!("login item: {message}"),
            "see System Settings › General › Login Items",
        ));
    }
    let human = match name {
        "on" => "login item on: Herdr Max Core starts at login".to_string(),
        "off" => "login item off".to_string(),
        "needs_approval" => "login item needs approval in System Settings › General › Login Items".to_string(),
        other => format!("login item {other}"),
    };
    Ok(json!({"login_item": name, "human": human}))
}

/// SMAppService finds the agent in the main bundle, so a call made through
/// `~/.local/bin/herdr-core` runs again as the bundle's executable.
fn reexec_from_bundle() -> Result<(), RpcError> {
    let invoked = std::env::current_exe().map_err(|e| RpcError::new("io", e.to_string(), ""))?;
    let real = invoked.canonicalize().map_err(|e| RpcError::new("io", e.to_string(), ""))?;
    if invoked == real {
        return Ok(());
    }
    let error = Command::new(&real).args(std::env::args_os().skip(1)).exec();
    Err(RpcError::new("io", format!("cannot run {}: {error}", real.display()), ""))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_login_start_runs_server_start_in_a_login_shell_without_launch_services_vars() {
        let cmd = login_start_command(Path::new("/bin/zsh"), Path::new("/x/Herdr Core.app/Contents/MacOS/herdr-core"));
        let args: Vec<_> = cmd.get_args().collect();
        assert_eq!(cmd.get_program(), "/bin/zsh");
        assert_eq!(
            args,
            ["-l", "-c", r#"exec "$0" server start --json"#, "/x/Herdr Core.app/Contents/MacOS/herdr-core"]
        );
        let removed: Vec<_> = cmd.get_envs().filter(|(_, v)| v.is_none()).map(|(k, _)| k).collect();
        for var in LAUNCH_SERVICES_VARS {
            assert!(removed.contains(&OsStr::new(var)), "{var} is removed");
        }
    }

    #[test]
    fn the_login_shell_command_passes_a_path_with_spaces_as_one_word() {
        let dir = std::env::temp_dir().join(format!("hc-login {}", crate::platform::random_hex()));
        std::fs::create_dir_all(&dir).unwrap();
        let exe = dir.join("fake core");
        std::fs::write(&exe, "#!/bin/sh\nprintf '%s|' \"$@\" > \"$(dirname \"$0\")/args\"\n").unwrap();
        std::fs::set_permissions(&exe, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
        let status = login_start_command(Path::new("/bin/sh"), &exe).status().unwrap();
        assert!(status.success());
        assert_eq!(std::fs::read_to_string(dir.join("args")).unwrap(), "server|start|--json|");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn service_statuses_have_stable_names() {
        assert_eq!([0, 1, 2, 3, 9].map(status_name), ["off", "on", "needs_approval", "not_found", "unknown"]);
    }
}
