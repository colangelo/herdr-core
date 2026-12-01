//! Opening Herdr Core from Finder or Spotlight (fork issue 478): the launcher
//! app install copies to ~/Applications, or the core bundle when no holder
//! runs (a running holder is that bundle to LaunchServices). The app
//! has no window: it checks in with AppKit so Finder sees a finished launch,
//! starts the core if none runs, reports what it found in a notification
//! that names the version, and exits. When notifications are not allowed or
//! do not arrive, the same text shows in a small alert: an open is never
//! silent.

use std::ffi::{OsString, c_void};
use std::sync::Mutex;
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
const OPEN_LOG_LIMIT: u64 = 64 * 1024;
/// `NSModalPanelWindowLevel`.
const MODAL_PANEL_LEVEL: isize = 8;
/// `UNNotificationSettingEnabled`, and `UNAlertStyleNone`.
const UN_SETTING_ENABLED: isize = 2;
const UN_ALERT_STYLE_NONE: isize = 0;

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
    Running {
        version: String,
        terminals: u64,
    },
    NotAnswering(String),
    Starting,
    /// The start succeeded but the launcher cannot see the core: the login
    /// shell may point it at another endpoint (`HC_SOCKET`, `XDG_*`).
    Started,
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
        Found::Started => format!("{NAME} started (this app: {THIS_VERSION})"),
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
    let found = running().unwrap_or_else(|| {
        notifier.progress(&runtime, &message(&Found::Starting));
        match core_to_start().and_then(|exe| super::macos_login::start_core_from_login_shell(&exe)) {
            Ok(()) => running().unwrap_or(Found::Started),
            Err(error) => Found::Failed(error.to_string()),
        }
    });
    notifier.report(&runtime, &message(&found));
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

/// Shows `text` in an alert with an OK button and waits for it. The open
/// is ac's own click, so the app activates; the alert also sits at the
/// modal panel level, so it shows above other apps even if activation is
/// refused after a slow start.
fn alert(runtime: &Runtime, text: &str) {
    let alert = runtime.new_object(c"NSAlert");
    let class = runtime.class(c"NSApplication");
    if alert.is_null() || class.is_null() {
        return;
    }
    // SAFETY: sharedApplication, respondsToSelector:, activate,
    // activateIgnoringOtherApps:, setMessageText:, addButtonWithTitle:,
    // window, setLevel: and runModal have these signatures; this runs on the
    // main thread.
    unsafe {
        let object: unsafe extern "C" fn(Id, Sel) -> Id = runtime.send();
        let responds: unsafe extern "C" fn(Id, Sel, Sel) -> i8 = runtime.send();
        let plain: unsafe extern "C" fn(Id, Sel) = runtime.send();
        let flag: unsafe extern "C" fn(Id, Sel, i8) = runtime.send();
        let set: unsafe extern "C" fn(Id, Sel, Id) = runtime.send();
        let button: unsafe extern "C" fn(Id, Sel, Id) -> Id = runtime.send();
        let modal: unsafe extern "C" fn(Id, Sel) -> isize = runtime.send();
        let level: unsafe extern "C" fn(Id, Sel, isize) = runtime.send();
        let app = object(class, runtime.sel(c"sharedApplication"));
        if !app.is_null() {
            let activate = runtime.sel(c"activate");
            if responds(app, runtime.sel(c"respondsToSelector:"), activate) != 0 {
                plain(app, activate);
            } else {
                flag(app, runtime.sel(c"activateIgnoringOtherApps:"), 1);
            }
        }
        set(alert, runtime.sel(c"setMessageText:"), runtime.string(text));
        button(alert, runtime.sel(c"addButtonWithTitle:"), runtime.string("OK"));
        let window = object(alert, runtime.sel(c"window"));
        if !window.is_null() {
            level(window, runtime.sel(c"setLevel:"), MODAL_PANEL_LEVEL);
        }
        modal(alert, runtime.sel(c"runModal"));
    }
}

/// Appends `text` to `open.log` in the core's state directory: stderr goes
/// nowhere when LaunchServices starts the app, and the unified log hides an
/// app's own lines as `<private>`. Kept under `OPEN_LOG_LIMIT`.
fn log(text: &str) {
    eprintln!("hc: {text}");
    let Ok(paths) = crate::paths::Paths::from_env() else {
        return;
    };
    if super::private_dir(&paths.state).is_err() {
        return;
    }
    let path = paths.state.join("open.log");
    let full = std::fs::metadata(&path).is_ok_and(|meta| meta.len() > OPEN_LOG_LIMIT);
    let file = std::os::unix::fs::OpenOptionsExt::mode(
        std::fs::OpenOptions::new().create(true).append(!full).write(true).truncate(full),
        0o600,
    )
    .open(&path);
    // An older file may predate the mode: what the shell printed is private.
    let _ = std::fs::set_permissions(&path, std::os::unix::fs::PermissionsExt::from_mode(0o600));
    let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
    if let Ok(mut file) = file {
        let _ = std::io::Write::write_all(&mut file, format!("{secs} {text}\n").as_bytes());
    }
}

/// One completion handler's answer: -1 while waiting, then 1 (granted,
/// visible or delivered) or 0, and its `NSError` as "domain code:
/// description". Each request has its own, so a late answer to one is never
/// read as the answer to another.
struct Reply {
    state: AtomicI8,
    error: Mutex<Option<String>>,
}

impl Reply {
    const fn new() -> Self {
        Self { state: AtomicI8::new(-1), error: Mutex::new(None) }
    }

    /// Records the answer, and logs its error at once: it may arrive after
    /// the waiter gave up.
    fn answer(&self, what: &str, ok: bool, error: Id) {
        let error = error_text(error);
        if let Some(error) = &error {
            log(&format!("{what}: {error}"));
        }
        if let Ok(mut slot) = self.error.lock() {
            *slot = error;
        }
        self.state.store(i8::from(ok), Ordering::SeqCst);
    }

    fn error(&self) -> Option<String> {
        self.error.lock().ok().and_then(|slot| slot.clone())
    }
}

static AUTHORIZED: Reply = Reply::new();
static VISIBLE: Reply = Reply::new();
static PROGRESS_DELIVERED: Reply = Reply::new();
static REPORT_DELIVERED: Reply = Reply::new();

/// An `NSError` as "domain code: description". Runs on the center's queue,
/// so it loads its own handle to the (already loaded) runtime.
fn error_text(error: Id) -> Option<String> {
    if error.is_null() {
        return None;
    }
    let Ok(runtime) = Runtime::load(&[]) else {
        return Some("an error the runtime cannot read".into());
    };
    // SAFETY: domain and code are NSError's accessors, with these signatures.
    let (domain, code) = unsafe {
        let object: unsafe extern "C" fn(Id, Sel) -> Id = runtime.send();
        let integer: unsafe extern "C" fn(Id, Sel) -> isize = runtime.send();
        (runtime.text(object(error, runtime.sel(c"domain"))), integer(error, runtime.sel(c"code")))
    };
    Some(format!("{domain} {code}: {}", runtime.text(error)))
}

unsafe extern "C" fn authorized(_block: *mut c_void, granted: i8, error: Id) {
    AUTHORIZED.answer("notification authorization error", granted != 0, error);
}

/// Whether an allowed notification would show: alerts on, in a style other
/// than None. Scheduling succeeds either way.
unsafe extern "C" fn settings(_block: *mut c_void, settings: Id) {
    let visible = !settings.is_null()
        && Runtime::load(&[]).is_ok_and(|runtime| {
            // SAFETY: alertSetting and alertStyle are UNNotificationSettings'
            // NSInteger accessors.
            unsafe {
                let integer: unsafe extern "C" fn(Id, Sel) -> isize = runtime.send();
                integer(settings, runtime.sel(c"alertSetting")) == UN_SETTING_ENABLED
                    && integer(settings, runtime.sel(c"alertStyle")) != UN_ALERT_STYLE_NONE
            }
        });
    VISIBLE.answer("notification settings error", visible, std::ptr::null_mut());
}

unsafe extern "C" fn progress_delivered(_block: *mut c_void, error: Id) {
    PROGRESS_DELIVERED.answer("notification failed", error.is_null(), error);
}

unsafe extern "C" fn report_delivered(_block: *mut c_void, error: Id) {
    REPORT_DELIVERED.answer("notification failed", error.is_null(), error);
}

type AuthorizedFn = unsafe extern "C" fn(*mut c_void, i8, Id);
type SettingsFn = unsafe extern "C" fn(*mut c_void, Id);
type DeliveredFn = unsafe extern "C" fn(*mut c_void, Id);

fn wait(reply: &Reply, limit: Duration) -> i8 {
    let deadline = Instant::now() + limit;
    while reply.state.load(Ordering::SeqCst) < 0 && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(20));
    }
    reply.state.load(Ordering::SeqCst)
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
        let answer = if center.is_null() { 0 } else { wait(&AUTHORIZED, AUTHORIZATION_WAIT) };
        if answer != 1 {
            let why = match (answer, AUTHORIZED.error()) {
                (_, Some(error)) => error,
                (0, None) => "denied".into(),
                _ => format!("no answer within {} s", AUTHORIZATION_WAIT.as_secs()),
            };
            log(&format!("notifications not authorized: {why}"));
            return Self { center, allowed: false };
        }
        let visible = Self::visible(runtime, center);
        if !visible {
            log("notifications are allowed but would not show (alerts off or style None)");
        }
        Self { center, allowed: visible }
    }

    /// Whether the center's settings let a notification show.
    fn visible(runtime: &Runtime, center: Id) -> bool {
        let Ok(block) = GlobalBlock::leak(settings as SettingsFn) else {
            return false;
        };
        // SAFETY: getNotificationSettingsWithCompletionHandler: has this
        // signature; the block is global and leaked.
        unsafe {
            let get: unsafe extern "C" fn(Id, Sel, *mut GlobalBlock<SettingsFn>) = runtime.send();
            get(center, runtime.sel(c"getNotificationSettingsWithCompletionHandler:"), block);
        }
        wait(&VISIBLE, DELIVERY_WAIT) == 1
    }

    /// A step on the way (the core is starting): a notification when allowed,
    /// never an alert, which would hold the start until it is dismissed.
    fn progress(&self, runtime: &Runtime, text: &str) {
        log(text);
        if self.allowed {
            self.post(runtime, text, &PROGRESS_DELIVERED, progress_delivered);
        }
    }

    /// What the open found: a notification, or an alert when that cannot be
    /// shown.
    fn report(&self, runtime: &Runtime, text: &str) {
        log(text);
        if self.allowed && self.post(runtime, text, &REPORT_DELIVERED, report_delivered) {
            return;
        }
        alert(runtime, text);
    }

    /// Whether the center accepted the notification; `reply` and `handler`
    /// belong to this one request.
    fn post(&self, runtime: &Runtime, text: &str, reply: &Reply, handler: DeliveredFn) -> bool {
        let Ok(block) = GlobalBlock::leak(handler) else {
            return false;
        };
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
                return false;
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
                return false;
            }
            add(self.center, runtime.sel(c"addNotificationRequest:withCompletionHandler:"), request, block);
        }
        let delivered = wait(reply, DELIVERY_WAIT) == 1;
        if !delivered && reply.error().is_none() {
            log(&format!("notification not accepted within {} s", DELIVERY_WAIT.as_secs()));
        }
        delivered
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
        assert_eq!(message(&Found::Started), format!("{NAME} started (this app: {THIS_VERSION})"));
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
