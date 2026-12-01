//! Opening Herdr Core from Finder or Spotlight (fork issue 478): the launcher
//! app install copies to ~/Applications, or the core bundle when no holder
//! runs (a running holder is that bundle to LaunchServices). The app
//! has no window: it checks in with AppKit so Finder sees a finished launch,
//! starts the core if none runs, posts one notification that names the
//! version, and exits.

use std::ffi::{OsString, c_void};
use std::sync::atomic::{AtomicI8, Ordering};
use std::time::{Duration, Instant};

use serde_json::json;

use super::macos_objc::{GlobalBlock, Id, Runtime, Sel};

const IDENTIFIER: &str = env!("HC_MACOS_IDENTIFIER");
const NAME: &str = env!("HC_MACOS_NAME");
const THIS_VERSION: &str = env!("CARGO_PKG_VERSION");
/// The first open asks for permission to notify; the answer can take a while.
const AUTHORIZATION_WAIT: Duration = Duration::from_secs(30);
const DELIVERY_WAIT: Duration = Duration::from_secs(5);
/// A core that accepts the connection but does not answer within this is
/// reported as not answering; the open never starts a second one beside it.
const PROBE_TIMEOUT: Duration = Duration::from_secs(5);
const UN_AUTHORIZATION_ALERT: usize = 1 << 2;

/// Whether LaunchServices opened this process as the app: no arguments
/// (or only an old `-psn_` one), launchd as the parent, and LaunchServices'
/// own markers for this bundle. A terminal `hc` with no arguments has a shell
/// as its parent, and the core's own launchd jobs carry arguments.
pub(super) fn opened_by_launch_services(
    args: &[OsString],
    parent: u32,
    service: Option<&str>,
    bundle_id: Option<&str>,
) -> bool {
    let no_args = match args {
        [] => true,
        [only] => only.to_str().is_some_and(|a| a.starts_with("-psn_")),
        _ => false,
    };
    let marked = service
        .is_some_and(|s| s.strip_prefix("application.").is_some_and(|r| r.starts_with(&format!("{IDENTIFIER}."))))
        || bundle_id == Some(IDENTIFIER)
        || bundle_id == Some(super::macos_bundle::LAUNCHER_ID);
    no_args && parent == 1 && marked
}

/// What the open found, for its one notification.
#[derive(Debug, PartialEq)]
pub(super) enum Found {
    Running { version: String, terminals: u64 },
    NotAnswering(String),
    Starting,
    Failed(String),
}

/// The notification's text: it always names the version (ac, 2026-12-01).
pub(super) fn message(found: &Found) -> String {
    match found {
        Found::Running { version, terminals } => {
            let word = if *terminals == 1 { "terminal" } else { "terminals" };
            let app = if version == THIS_VERSION { String::new() } else { format!(" (this app: {THIS_VERSION})") };
            format!("{NAME} {version} is running · {terminals} {word}{app}")
        }
        Found::NotAnswering(why) => format!("{NAME} is not answering (this app: {THIS_VERSION}): {why}"),
        Found::Starting => format!("{NAME} {THIS_VERSION} is starting…"),
        Found::Failed(why) => format!("{NAME} {THIS_VERSION} could not start: {why}"),
    }
}

/// Run before anything else: a Finder or Spotlight open never reaches the CLI.
pub fn startup() {
    let args: Vec<OsString> = std::env::args_os().skip(1).collect();
    // SAFETY: getppid has no preconditions.
    let parent = unsafe { libc::getppid() } as u32;
    let service = std::env::var("XPC_SERVICE_NAME").ok();
    let bundle_id = std::env::var("__CFBundleIdentifier").ok();
    if !opened_by_launch_services(&args, parent, service.as_deref(), bundle_id.as_deref()) {
        return;
    }
    open();
    std::process::exit(0);
}

fn open() {
    let runtime = match Runtime::load(&[
        c"/System/Library/Frameworks/AppKit.framework/AppKit",
        c"/System/Library/Frameworks/UserNotifications.framework/UserNotifications",
    ]) {
        Ok(runtime) => runtime,
        Err(error) => {
            eprintln!("hc: {error}");
            return;
        }
    };
    check_in(&runtime);
    let notifier = Notifier::authorize(&runtime);
    match running() {
        Some(found) => notifier.post(&runtime, &message(&found)),
        None => {
            notifier.post(&runtime, &message(&Found::Starting));
            let started = core_to_start().and_then(|exe| super::macos_login::start_core_from_login_shell(&exe));
            if let Err(error) = started {
                notifier.post(&runtime, &message(&Found::Failed(error.to_string())));
            }
        }
    }
}

/// The installed core, or this bundle when it is the core bundle. The
/// launcher never starts a core of its own: its holders would carry the
/// launcher's identity and turn it into another activation-only app.
fn core_to_start() -> std::io::Result<std::path::PathBuf> {
    if let Some(exe) = super::macos_bundle::installed_core_executable() {
        return Ok(exe);
    }
    let exe = super::macos_login::current_bundle_exe()?;
    if super::macos_bundle::is_launcher_executable(&exe) {
        return Err(std::io::Error::new(
            std::io::ErrorKind::NotFound,
            "Herdr Core is not installed; install it with hc update",
        ));
    }
    Ok(exe)
}

/// The default core's status, without starting one; `None` when nobody listens.
fn running() -> Option<Found> {
    let paths = crate::paths::Paths::from_env().ok()?;
    let stream = crate::client::connect_existing(&paths)?;
    Some(probe(&stream, PROBE_TIMEOUT))
}

/// Asks a connected core for its status, waiting at most `limit` for it.
fn probe(stream: &crate::platform::Stream, limit: Duration) -> Found {
    let bounded = stream.set_read_timeout(Some(limit)).and_then(|()| stream.set_write_timeout(Some(limit)));
    if let Err(error) = bounded {
        return Found::NotAnswering(error.to_string());
    }
    match crate::client::call(stream, "server.status", json!({})) {
        Ok(status) => Found::Running {
            version: status["version"].as_str().unwrap_or(THIS_VERSION).to_string(),
            terminals: status["live"].as_u64().unwrap_or(0),
        },
        Err(error) => Found::NotAnswering(error.message),
    }
}

/// An accessory app that finished launching: LaunchServices then treats the
/// exit as a normal quit, not the "is not open anymore" failure.
fn check_in(runtime: &Runtime) {
    // SAFETY: sharedApplication, setActivationPolicy: and finishLaunching have
    // these signatures; NSApplication exists once AppKit is loaded.
    unsafe {
        let object: unsafe extern "C" fn(Id, Sel) -> Id = runtime.send();
        let policy: unsafe extern "C" fn(Id, Sel, isize) -> i8 = runtime.send();
        let finish: unsafe extern "C" fn(Id, Sel) = runtime.send();
        let class = runtime.class(c"NSApplication");
        if class.is_null() {
            return;
        }
        let app = object(class, runtime.sel(c"sharedApplication"));
        if app.is_null() {
            return;
        }
        policy(app, runtime.sel(c"setActivationPolicy:"), 1);
        finish(app, runtime.sel(c"finishLaunching"));
    }
}

/// -1 while waiting; then 1 granted or delivered, 0 denied or failed.
static AUTHORIZED: AtomicI8 = AtomicI8::new(-1);
static DELIVERED: AtomicI8 = AtomicI8::new(-1);

unsafe extern "C" fn authorized(_block: *mut c_void, granted: i8, _error: Id) {
    AUTHORIZED.store(i8::from(granted != 0), Ordering::SeqCst);
}

unsafe extern "C" fn delivered(_block: *mut c_void, error: Id) {
    DELIVERED.store(i8::from(error.is_null()), Ordering::SeqCst);
}

type AuthorizedFn = unsafe extern "C" fn(*mut c_void, i8, Id);
type DeliveredFn = unsafe extern "C" fn(*mut c_void, Id);

fn wait(flag: &AtomicI8, limit: Duration) -> i8 {
    let deadline = Instant::now() + limit;
    while flag.load(Ordering::SeqCst) < 0 && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(20));
    }
    flag.load(Ordering::SeqCst)
}

/// `UNUserNotificationCenter`, once authorization was asked for.
struct Notifier {
    center: Id,
    allowed: bool,
}

impl Notifier {
    fn authorize(runtime: &Runtime) -> Self {
        let class = runtime.class(c"UNUserNotificationCenter");
        let Ok(block) = GlobalBlock::leak(authorized as AuthorizedFn) else {
            return Self { center: std::ptr::null_mut(), allowed: false };
        };
        if class.is_null() {
            return Self { center: std::ptr::null_mut(), allowed: false };
        }
        // SAFETY: currentNotificationCenter and requestAuthorizationWithOptions:
        // completionHandler: have these signatures; the block is global and
        // leaked, so the center may call it on any queue at any time.
        let center = unsafe {
            let object: unsafe extern "C" fn(Id, Sel) -> Id = runtime.send();
            let request: unsafe extern "C" fn(Id, Sel, usize, *mut GlobalBlock<AuthorizedFn>) = runtime.send();
            let center = object(class, runtime.sel(c"currentNotificationCenter"));
            if !center.is_null() {
                request(
                    center,
                    runtime.sel(c"requestAuthorizationWithOptions:completionHandler:"),
                    UN_AUTHORIZATION_ALERT,
                    block,
                );
            }
            center
        };
        let allowed = !center.is_null() && wait(&AUTHORIZED, AUTHORIZATION_WAIT) == 1;
        Self { center, allowed }
    }

    fn post(&self, runtime: &Runtime, text: &str) {
        eprintln!("hc: {text}");
        if !self.allowed {
            return;
        }
        let Ok(block) = GlobalBlock::leak(delivered as DeliveredFn) else {
            return;
        };
        DELIVERED.store(-1, Ordering::SeqCst);
        // SAFETY: setTitle:, requestWithIdentifier:content:trigger: and
        // addNotificationRequest:withCompletionHandler: have these signatures;
        // a nil trigger delivers at once; the block is global and leaked.
        unsafe {
            let set: unsafe extern "C" fn(Id, Sel, Id) = runtime.send();
            let make: unsafe extern "C" fn(Id, Sel, Id, Id, Id) -> Id = runtime.send();
            let add: unsafe extern "C" fn(Id, Sel, Id, *mut GlobalBlock<DeliveredFn>) = runtime.send();
            let content = runtime.new_object(c"UNMutableNotificationContent");
            let class = runtime.class(c"UNNotificationRequest");
            if content.is_null() || class.is_null() {
                return;
            }
            set(content, runtime.sel(c"setTitle:"), runtime.string(text));
            let request = make(
                class,
                runtime.sel(c"requestWithIdentifier:content:trigger:"),
                runtime.string(&format!("{IDENTIFIER}.open")),
                content,
                std::ptr::null_mut(),
            );
            if request.is_null() {
                return;
            }
            add(self.center, runtime.sel(c"addNotificationRequest:withCompletionHandler:"), request, block);
        }
        wait(&DELIVERED, DELIVERY_WAIT);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(list: &[&str]) -> Vec<OsString> {
        list.iter().map(OsString::from).collect()
    }

    #[test]
    fn only_a_launch_services_open_of_this_bundle_counts() {
        let service = format!("application.{IDENTIFIER}.123.456");
        assert!(opened_by_launch_services(&[], 1, Some(&service), None));
        assert!(opened_by_launch_services(&[], 1, None, Some(IDENTIFIER)));
        let launcher = super::super::macos_bundle::LAUNCHER_ID;
        assert!(opened_by_launch_services(&[], 1, None, Some(launcher)));
        assert!(opened_by_launch_services(&[], 1, Some(&format!("application.{launcher}.7.8")), None));
        assert!(opened_by_launch_services(&args(&["-psn_0_12345"]), 1, Some(&service), None));
        // A terminal `hc` (shell parent), the core's own launchd jobs (arguments),
        // another app's open and a bare launchd job do not.
        assert!(!opened_by_launch_services(&[], 4242, Some(&service), Some(IDENTIFIER)));
        assert!(!opened_by_launch_services(&args(&["--hc-launchd"]), 1, Some(&service), None));
        assert!(!opened_by_launch_services(&args(&["server", "start"]), 1, None, Some(IDENTIFIER)));
        assert!(!opened_by_launch_services(&[], 1, Some("application.com.other.app.1.2"), None));
        assert!(!opened_by_launch_services(&[], 1, Some(&format!("{IDENTIFIER}.login")), None));
        assert!(!opened_by_launch_services(&[], 1, None, None));
    }

    #[test]
    fn every_message_names_the_version() {
        let running = message(&Found::Running { version: THIS_VERSION.into(), terminals: 51 });
        assert_eq!(running, format!("{NAME} {THIS_VERSION} is running · 51 terminals"));
        assert_eq!(
            message(&Found::Running { version: THIS_VERSION.into(), terminals: 1 }),
            format!("{NAME} {THIS_VERSION} is running · 1 terminal")
        );
        assert_eq!(
            message(&Found::Running { version: "0.1.21".into(), terminals: 3 }),
            format!("{NAME} 0.1.21 is running · 3 terminals (this app: {THIS_VERSION})")
        );
        assert_eq!(message(&Found::Starting), format!("{NAME} {THIS_VERSION} is starting…"));
        assert!(message(&Found::NotAnswering("timed out".into())).contains(&format!("(this app: {THIS_VERSION})")));
        assert!(
            message(&Found::Failed("no shell".into())).starts_with(&format!("{NAME} {THIS_VERSION} could not start"))
        );
    }

    #[test]
    fn a_core_that_never_answers_is_reported_in_bounded_time() {
        let (ours, _silent) = std::os::unix::net::UnixStream::pair().unwrap();
        let started = Instant::now();
        let found = probe(&ours, Duration::from_millis(200));
        assert!(matches!(found, Found::NotAnswering(_)), "{found:?}");
        assert!(started.elapsed() < Duration::from_secs(3), "took {:?}", started.elapsed());
    }

    #[test]
    fn a_core_that_answers_reports_its_version_and_terminals() {
        let (ours, theirs) = std::os::unix::net::UnixStream::pair().unwrap();
        let core = std::thread::spawn(move || {
            let mut line = String::new();
            std::io::BufRead::read_line(&mut std::io::BufReader::new(&theirs), &mut line).unwrap();
            let reply = json!({"jsonrpc": "2.0", "id": 1, "result": {"version": "9.9.9", "live": 4}});
            std::io::Write::write_all(&mut &theirs, format!("{reply}\n").as_bytes()).unwrap();
        });
        assert_eq!(probe(&ours, Duration::from_secs(5)), Found::Running { version: "9.9.9".into(), terminals: 4 });
        core.join().unwrap();
    }
}
