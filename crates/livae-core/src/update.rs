//! Livae's updates: every push to main publishes a GitHub release with `latest.json` (scripts/release.sh), Livae reads
//! that one small file when it starts and every hour, and offers what is newer than itself. Nothing is downloaded or
//! replaced before a click. A download must have the size and SHA-256 the release names, and the new program must
//! start and give the release's own version before it takes the old one's place; the old one is kept beside it.
//!
//! The apps draw the offer, sign (Mac) and start the new copy; everything else happens here, off the main thread,
//! with the system's own curl and unzipper, as for the currency rates.

use std::collections::BTreeMap;
use std::fmt;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

/// Where the releases are; a download from anywhere else is refused.
const REPO: &str = "https://github.com/futureissustainable/livae";
/// This system's entry in a release's `assets`.
pub const TARGET: &str = if cfg!(windows) {
    "windows-x86_64"
} else if cfg!(target_arch = "aarch64") {
    "macos-aarch64"
} else {
    "macos-x86_64"
};
/// What the zip holds, and the program in it.
const PAYLOAD: &str = if cfg!(windows) { "Livae/livae.exe" } else { "Livae.app" };
const PROGRAM: &str = if cfg!(windows) { "" } else { "Contents/MacOS/Livae" };
const MEMORY: &str = "update.json";
const MAX_MANIFEST: u64 = 256 * 1024;
const MAX_DOWNLOAD: u64 = 200 * 1024 * 1024;

/// A version as shown and compared: "0.2.0 (49)", 49 being the number of commits it was built from. Pushes that keep
/// the version number still differ by their build.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct Tag {
    pub version: [u32; 3],
    /// 0: built without git, so unknown.
    pub build: u32,
}

impl Tag {
    pub fn parse(version: &str, build: u32) -> Option<Tag> {
        let mut parts = version.trim().split('.').map(|p| p.parse().ok());
        let tag = Tag { version: [parts.next()??, parts.next()??, parts.next()??], build };
        parts.next().is_none().then_some(tag)
    }
}

impl fmt::Display for Tag {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        let [a, b, c] = self.version;
        write!(f, "{a}.{b}.{c}")?;
        if self.build > 0 { write!(f, " ({})", self.build) } else { Ok(()) }
    }
}

/// This build's version and the commit it was made from (see build.rs).
pub fn current() -> (Tag, &'static str) {
    let tag = Tag::parse(env!("CARGO_PKG_VERSION"), env!("LIVAE_BUILD").parse().unwrap_or(0)).expect("a plain x.y.z version");
    (tag, env!("LIVAE_COMMIT"))
}

/// What `livae --version` prints; a downloaded copy must print its release's own line.
pub fn version_line() -> String {
    let (tag, commit) = current();
    line_for(tag, commit)
}

fn line_for(tag: Tag, commit: &str) -> String {
    format!("Livae {tag} {commit}").trim_end().to_string()
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Error {
    /// No network, or GitHub did not answer (also when it asks for fewer requests).
    Offline,
    /// There is no release with a manifest.
    NoRelease,
    /// latest.json is not what Livae expects.
    Manifest,
    /// The download does not have the release's size or SHA-256.
    Damaged,
    /// The downloaded program does not start here, or is another version.
    Program,
    /// Livae's own place cannot be changed.
    Place,
    /// The new app could not be signed with this Mac's own certificate.
    Sign,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str(match self {
            Error::Offline => "GitHub did not answer",
            Error::NoRelease => "no release yet",
            Error::Manifest => "the release could not be read",
            Error::Damaged => "the download was damaged",
            Error::Program => "the new version does not start",
            Error::Place => "Livae cannot replace itself here",
            Error::Sign => "the new version could not be signed",
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct Asset {
    pub url: String,
    pub sha256: String,
    pub size: u64,
}

/// `latest.json` as published.
#[derive(Deserialize)]
struct Manifest {
    version: String,
    build: u32,
    commit: String,
    #[serde(default)]
    page: String,
    #[serde(default)]
    notes: String,
    assets: BTreeMap<String, Asset>,
}

/// A release that fits this system.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Release {
    pub tag: Tag,
    pub commit: String,
    /// Its page on GitHub.
    pub page: String,
    pub notes: String,
    pub asset: Asset,
}

/// Where releases come from: GitHub, or a check's own server or folder (test copies only).
#[derive(Clone, Debug)]
pub struct Source {
    manifest: String,
    /// What a download's address must start with.
    prefix: String,
    /// The protocols curl may use, redirects included.
    proto: &'static str,
}

impl Source {
    pub fn github() -> Source {
        // GitHub answers this address from the newest release's files: no API, so no API request limit.
        Source { manifest: format!("{REPO}/releases/latest/download/latest.json"), prefix: format!("{REPO}/releases/download/"), proto: "=https" }
    }

    /// `LIVAE_UPDATE_URL` in a test copy: a latest.json anywhere, its files next to it.
    pub fn test(manifest: &str) -> Source {
        let folder = manifest.rfind('/').map_or(manifest, |i| &manifest[..=i]);
        Source { manifest: manifest.to_string(), prefix: folder.to_string(), proto: "=https,http,file" }
    }
}

/// The release in a manifest for `target`; None when it has no build for this system.
fn parse(json: &[u8], target: &str, source: &Source) -> Result<Option<Release>, Error> {
    let m: Manifest = serde_json::from_slice(json).map_err(|_| Error::Manifest)?;
    let hex = |s: &str, len: usize| s.len() == len && s.bytes().all(|b| b.is_ascii_hexdigit());
    let tag = Tag::parse(&m.version, m.build).ok_or(Error::Manifest)?;
    if !hex(&m.commit, 40) {
        return Err(Error::Manifest);
    }
    let Some(asset) = m.assets.get(target).cloned() else { return Ok(None) };
    if !hex(&asset.sha256, 64) || asset.size == 0 || asset.size > MAX_DOWNLOAD || !asset.url.starts_with(&source.prefix) || asset.url.contains("..") {
        return Err(Error::Manifest);
    }
    let page = if m.page.starts_with(&format!("{REPO}/")) { m.page } else { format!("{REPO}/releases/latest") };
    Ok(Some(Release { tag, commit: m.commit, page, notes: m.notes, asset }))
}

/// `release` is newer than the build `tag` made from `commit`. A build that does not know its number (0) only takes
/// a higher version; a copy built ahead of the release is never taken back.
fn is_newer(release: &Release, tag: Tag, commit: &str) -> bool {
    let higher = release.tag.version > tag.version;
    release.commit != commit && (higher || (release.tag.version == tag.version && tag.build > 0 && release.tag.build > tag.build))
}

/// A system program that never opens a console window.
pub(crate) fn quiet(program: impl AsRef<std::ffi::OsStr>) -> Command {
    let mut cmd = Command::new(program);
    cmd.stdin(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    cmd
}

/// Windows' own copy of `name`, never one from the current folder or PATH.
#[cfg(windows)]
fn system32(name: &str) -> PathBuf {
    PathBuf::from(std::env::var_os("SystemRoot").unwrap_or_else(|| "C:\\Windows".into())).join("System32").join(name)
}

/// The system's own curl, for everything Livae fetches: silent, following redirects, failing on an HTTP error.
pub(crate) fn curl() -> Command {
    #[cfg(windows)]
    let mut cmd = quiet(system32("curl.exe"));
    #[cfg(not(windows))]
    let mut cmd = quiet("/usr/bin/curl");
    // -q first: the user's own curl settings stay out of it.
    cmd.args(["-q", "-fsSL"]);
    cmd
}

fn request(source: &Source, url: &str, seconds: u32, max: u64) -> Command {
    let mut cmd = curl();
    cmd.args(["--proto", source.proto, "--proto-redir", source.proto, "--connect-timeout", "15", "--max-redirs", "5"]);
    cmd.args(["--max-time", &seconds.to_string(), "--max-filesize", &max.to_string(), "-A", "Livae"]).arg(url);
    cmd
}

/// curl's failure: a 404 says there is nothing there; anything else (no network, a busy GitHub, a limit) passes.
fn curl_error(out: &std::process::Output) -> Error {
    if out.status.code() == Some(22) && String::from_utf8_lossy(&out.stderr).contains("404") { Error::NoRelease } else { Error::Offline }
}

/// The newest release for this system, if it is newer than the build `tag` made from `commit`.
fn check(source: &Source, target: &str, tag: Tag, commit: &str) -> Result<Option<Release>, Error> {
    let out = request(source, &source.manifest, 20, MAX_MANIFEST).output().map_err(|_| Error::Offline)?;
    if !out.status.success() {
        return match curl_error(&out) {
            // Releases from before the updater have no manifest: nothing newer to offer.
            Error::NoRelease => Ok(None),
            e => Err(e),
        };
    }
    Ok(parse(&out.stdout, target, source)?.filter(|r| is_newer(r, tag, commit)))
}

/// `file` has the size and SHA-256 it should.
pub(crate) fn verify(file: &Path, expected: u64, sha256: &str) -> Result<(), Error> {
    let mut f = std::fs::File::open(file).map_err(|_| Error::Damaged)?;
    let (mut hash, mut buf, mut size) = (Sha256::new(), vec![0u8; 64 * 1024], 0u64);
    loop {
        let n = f.read(&mut buf).map_err(|_| Error::Damaged)?;
        if n == 0 {
            break;
        }
        size += n as u64;
        hash.update(&buf[..n]);
    }
    let hex: String = hash.finalize().iter().map(|b| format!("{b:02x}")).collect();
    if size == expected && hex.eq_ignore_ascii_case(sha256) { Ok(()) } else { Err(Error::Damaged) }
}

fn download(source: &Source, asset: &Asset, to: &Path) -> Result<(), Error> {
    let out = request(source, &asset.url, 600, asset.size).arg("-o").arg(to).output().map_err(|_| Error::Offline)?;
    if !out.status.success() {
        return Err(curl_error(&out));
    }
    verify(to, asset.size, &asset.sha256)
}

fn unpack(zip: &Path, into: &Path) -> Result<(), Error> {
    #[cfg(windows)]
    let mut cmd = quiet(system32("tar.exe"));
    #[cfg(windows)]
    cmd.arg("-xf").arg(zip).arg("-C").arg(into);
    #[cfg(not(windows))]
    let mut cmd = quiet("/usr/bin/ditto");
    #[cfg(not(windows))]
    cmd.args(["-x", "-k"]).arg(zip).arg(into);
    let done = cmd.stdout(Stdio::null()).stderr(Stdio::null()).status().is_ok_and(|s| s.success());
    if done { Ok(()) } else { Err(Error::Damaged) }
}

/// The program starts on this system and is the release: it prints `expect` for `--version`, within 20 s.
fn starts(program: &Path, expect: &str) -> Result<(), Error> {
    let mut child = quiet(program).arg("--version").stdout(Stdio::piped()).stderr(Stdio::null()).spawn().map_err(|_| Error::Program)?;
    let since = Instant::now();
    let ok = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status.success(),
            Ok(None) if since.elapsed() < Duration::from_secs(20) => std::thread::sleep(Duration::from_millis(50)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                break false;
            }
        }
    };
    let mut said = String::new();
    if let Some(mut out) = child.stdout.take().filter(|_| ok) {
        let _ = out.read_to_string(&mut said);
    }
    if ok && said.trim() == expect { Ok(()) } else { Err(Error::Program) }
}

/// The folder beside Livae where the next copy is made ready and the replaced one is kept: the same disk, so each
/// swap is one rename.
fn staging(installed: &Path) -> PathBuf {
    installed.with_file_name(".livae-update")
}

/// Download, check, unpack, sign and try the release; returns the new copy, ready to take Livae's place.
fn prepare(source: &Source, release: &Release, installed: &Path, sign: Sign) -> Result<PathBuf, Error> {
    let stage = staging(installed);
    let (zip, new) = (stage.join("update.zip"), stage.join("new"));
    let _ = std::fs::remove_dir_all(&new);
    std::fs::create_dir_all(&new).map_err(|_| Error::Place)?;
    let fresh = new.join(PAYLOAD);
    let program = if PROGRAM.is_empty() { fresh.clone() } else { fresh.join(PROGRAM) };
    let ready = download(source, &release.asset, &zip)
        .and_then(|()| unpack(&zip, &new))
        .and_then(|()| sign(&fresh))
        .and_then(|()| starts(&program, &line_for(release.tag, &release.commit)));
    let _ = std::fs::remove_file(&zip);
    if ready.is_err() {
        remove(&new);
    }
    ready.map(|()| fresh)
}

fn remove(path: &Path) {
    let _ = if path.is_dir() { std::fs::remove_dir_all(path) } else { std::fs::remove_file(path) };
}

/// Put `fresh` where `installed` is and keep the old copy as `.livae-update/previous`. If anything fails, the old copy
/// is back where it was. A running program keeps running from its renamed file, on both systems.
fn swap(installed: &Path, fresh: &Path) -> Result<(), Error> {
    let stage = staging(installed);
    let mut previous = stage.join("previous");
    for old in std::fs::read_dir(&stage).into_iter().flatten().flatten().filter(|e| e.file_name().to_string_lossy().starts_with("previous")) {
        remove(&old.path());
    }
    if previous.exists() {
        // Still running somewhere (Windows): leave it, the next update clears it.
        previous = stage.join(format!("previous-{}", unix_now()));
    }
    std::fs::rename(installed, &previous).map_err(|_| Error::Place)?;
    if std::fs::rename(fresh, installed).is_err() {
        let _ = std::fs::rename(&previous, installed);
        return Err(Error::Place);
    }
    remove(&stage.join("new"));
    Ok(())
}

/// When to look: soon after the start, then every hour. After a failure later and later, up to every six hours, so
/// a machine without network, or a GitHub that asks for fewer requests, is left in peace.
#[derive(Clone, Copy, Debug)]
struct Schedule {
    next: i64,
    failures: u32,
}

const FIRST: i64 = 15;
const EVERY: i64 = 3600;
const RETRY: i64 = 5 * 60;
const SLOWEST: i64 = 6 * 3600;

impl Schedule {
    fn new(now: i64) -> Schedule {
        Schedule { next: now + FIRST, failures: 0 }
    }

    fn due(&self, now: i64) -> bool {
        // A wait longer than any Livae sets: the clock was set back.
        now >= self.next || self.next - now > SLOWEST
    }

    fn checked(&mut self, now: i64, ok: bool) {
        self.failures = if ok { 0 } else { self.failures + 1 };
        let wait = if ok { EVERY } else { (RETRY << (self.failures - 1).min(10)).min(SLOWEST) };
        self.next = now + wait;
    }
}

/// What Livae remembers between starts.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct Memory {
    /// "Skip this version": this one and older are not offered; the next one is.
    skipped: Option<Tag>,
    /// Shown once by itself; after that it waits in the menu.
    announced: Option<Tag>,
    /// Put in place; the next start says so.
    installing: Option<Tag>,
}

impl Memory {
    fn load(dir: &Path) -> Memory {
        std::fs::read(dir.join(MEMORY)).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
    }

    fn save(&self, dir: &Path) {
        if let Ok(json) = serde_json::to_vec(self) {
            let _ = crate::write_atomic(&dir.join(MEMORY), &json);
        }
    }

    fn offers(&self, tag: Tag) -> bool {
        self.skipped.is_none_or(|s| tag > s)
    }

    fn announces(&self, tag: Tag) -> bool {
        self.offers(tag) && self.announced.is_none_or(|a| tag > a)
    }
}

#[derive(Clone, Debug, PartialEq)]
enum Status {
    /// Not looked yet.
    Idle,
    Checking,
    Checked,
    CheckFailed(Error),
    Installing,
    /// The new copy is ready here and takes Livae's place as soon as nothing is open.
    Prepared(PathBuf),
    InstallFailed(Error),
}

/// Sign the new copy the way this machine's own was (Mac); does nothing where there is nothing to sign with.
pub type Sign = fn(&Path) -> Result<(), Error>;

/// What each app gives the updater.
#[derive(Clone)]
pub struct Setup {
    /// Where `update.json` is kept.
    pub dir: PathBuf,
    /// Livae.app or livae.exe, what an update replaces; None when Livae does not run from one.
    pub installed: Option<PathBuf>,
    pub source: Source,
    pub sign: Sign,
    /// Something to show changed; called on any thread.
    pub changed: fn(),
}

struct Updater {
    setup: Setup,
    memory: Memory,
    schedule: Schedule,
    release: Option<Release>,
    status: Status,
    /// It was said that the restart waits for a note.
    waits_said: bool,
}

impl Updater {
    /// A look at GitHub came back.
    fn looked(&mut self, found: Result<Option<Release>, Error>, now: i64) {
        self.schedule.checked(now, found.is_ok());
        if self.status != Status::Checking {
            return; // "Update" was pressed meanwhile: that install goes on, with the release it was given
        }
        match found {
            Ok(release) => {
                self.release = release;
                self.status = Status::Checked;
            }
            // What was found before stays on offer.
            Err(e) => self.status = Status::CheckFailed(e),
        }
    }

    /// The release to get ready, unless one is on its way. A look at GitHub going on is no reason to wait: the apps
    /// already say "Installing", and nothing would ever take that back.
    fn begin(&mut self) -> Option<Release> {
        if matches!(self.status, Status::Installing | Status::Prepared(_)) {
            return None;
        }
        let release = self.release.clone()?;
        self.status = Status::Installing;
        Some(release)
    }
}

static UPDATER: Mutex<Option<Updater>> = Mutex::new(None);

fn with<R>(f: impl FnOnce(&mut Updater) -> R) -> Option<R> {
    UPDATER.lock().ok()?.as_mut().map(f)
}

fn unix_now() -> i64 {
    chrono::Utc::now().timestamp()
}

/// Start the updater. Returns the version just installed, when this is the first start after an update.
pub fn start(setup: Setup) -> Option<Tag> {
    let mut memory = Memory::load(&setup.dir);
    let updated = memory.installing.take();
    if updated.is_some() {
        memory.save(&setup.dir);
    }
    let updater = Updater { setup, memory, schedule: Schedule::new(unix_now()), release: None, status: Status::Idle, waits_said: false };
    *UPDATER.lock().ok()? = Some(updater);
    updated.filter(|t| *t == current().0)
}

/// Every few seconds, from the app: look when it is time. Off in Settings: never by itself.
pub fn tick(enabled: bool) {
    if enabled && with(|u| u.schedule.due(unix_now())).unwrap_or(false) {
        look();
    }
}

/// "Check now": look at once; a version skipped or shown before counts as new.
pub fn check_now() {
    with(|u| {
        if u.memory.skipped.take().or(u.memory.announced.take()).is_some() {
            u.memory.save(&u.setup.dir);
        }
    });
    look();
}

fn look() {
    let source = with(|u| {
        if matches!(u.status, Status::Checking | Status::Installing | Status::Prepared(_)) {
            return None;
        }
        u.status = Status::Checking;
        Some((u.setup.source.clone(), u.setup.changed))
    });
    let Some(Some((source, changed))) = source else { return };
    changed();
    std::thread::spawn(move || {
        let (tag, commit) = current();
        let found = check(&source, TARGET, tag, commit);
        with(|u| u.looked(found, unix_now()));
        changed();
    });
}

/// The new version to offer, if there is one that is not skipped.
pub fn available() -> Option<Release> {
    with(|u| u.release.clone().filter(|r| u.memory.offers(r.tag))).flatten()
}

/// The new version to show by itself now, once: Livae remembers it, and from then on it waits in the menu.
pub fn announce() -> Option<Release> {
    with(|u| {
        let release = u.release.clone().filter(|r| u.status == Status::Checked && u.memory.announces(r.tag))?;
        u.memory.announced = Some(release.tag);
        u.memory.save(&u.setup.dir);
        Some(release)
    })
    .flatten()
}

/// "Skip this version".
pub fn skip() {
    let changed = with(|u| {
        if let Some(r) = &u.release {
            u.memory.skipped = Some(r.tag);
            u.memory.save(&u.setup.dir);
        }
        u.setup.changed
    });
    if let Some(changed) = changed {
        changed();
    }
}

/// A look at GitHub is on its way.
pub fn checking() -> bool {
    with(|u| u.status == Status::Checking).unwrap_or(false)
}

/// The update is on its way: downloading, or waiting for a quiet moment to restart.
pub fn installing() -> bool {
    with(|u| matches!(u.status, Status::Installing | Status::Prepared(_))).unwrap_or(false)
}

/// Only the restart is left, and a note that is put away holds it back: what to say about that, once.
pub fn waits_for_note() -> Option<&'static str> {
    let first = with(|u| matches!(u.status, Status::Prepared(_)) && !std::mem::replace(&mut u.waits_said, true));
    first.unwrap_or(false).then_some("Livae updates once your note is saved")
}

/// Why the last install did not happen, until the next try.
pub fn failure() -> Option<Error> {
    with(|u| match &u.status {
        Status::InstallFailed(e) => Some(e.clone()),
        _ => None,
    })
    .flatten()
}

/// "Update": get the offered version ready in the background; `apply` then puts it in place.
pub fn install() {
    let job = with(|u| u.begin().map(|release| (u.setup.clone(), release)));
    let Some(Some((setup, release))) = job else { return };
    (setup.changed)();
    std::thread::spawn(move || {
        let ready = setup.installed.as_deref().ok_or(Error::Place).and_then(|at| prepare(&setup.source, &release, at, setup.sign));
        with(|u| u.status = ready.map_or_else(Status::InstallFailed, Status::Prepared));
        (setup.changed)();
    });
}

/// Put a prepared update in Livae's place. Returns where it now is: the app starts it and quits. The app calls this
/// only while nothing of Livae's is open, so an update never closes a note being written.
pub fn apply() -> Option<PathBuf> {
    with(|u| {
        let Status::Prepared(fresh) = &u.status else { return None };
        let (installed, release) = (u.setup.installed.clone()?, u.release.clone()?);
        match swap(&installed, fresh) {
            Ok(()) => {
                u.memory.installing = Some(release.tag);
                u.memory.save(&u.setup.dir);
                u.status = Status::Checked;
                Some(installed)
            }
            Err(e) => {
                u.status = Status::InstallFailed(e);
                None
            }
        }
    })
    .flatten()
}

/// Where Livae stands, in one line: "Livae 0.2.0 (48), up to date".
pub fn status_line() -> String {
    let (tag, _) = current();
    let offered = available().map(|r| r.tag);
    let status = with(|u| u.status.clone()).unwrap_or(Status::Idle);
    describe(tag, offered, &status)
}

fn describe(tag: Tag, offered: Option<Tag>, status: &Status) -> String {
    match (status, offered) {
        (Status::Installing | Status::Prepared(_), Some(new)) => format!("Installing {new}\u{2026}"),
        (Status::InstallFailed(e), Some(new)) => format!("{new} is not installed: {e}"),
        (_, Some(new)) => format!("{new} is out, you have {tag}"),
        (Status::Checking, _) => format!("Livae {tag}, checking\u{2026}"),
        (Status::Checked, _) => format!("Livae {tag}, up to date"),
        (Status::CheckFailed(e), _) => format!("Livae {tag}, {e}"),
        _ => format!("Livae {tag}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    const COMMIT: &str = "525b709af27f9413986d3a9d45fc489cc9662bc5";
    const OTHER: &str = "219a7fa0000000000000000000000000000000aa";

    fn tag(version: [u32; 3], build: u32) -> Tag {
        Tag { version, build }
    }

    fn manifest(version: &str, build: u32, url: &str, sha256: &str, size: u64) -> String {
        format!(
            r#"{{"version":"{version}","build":{build},"commit":"{OTHER}","date":"2026-12-02","page":"{REPO}/releases/tag/build-{build}",
            "notes":"- One thing","assets":{{"windows-x86_64":{{"url":"{url}","sha256":"{sha256}","size":{size}}}}}}}"#
        )
    }

    fn good_url() -> String {
        format!("{REPO}/releases/download/build-49/Livae-0.2.0-windows-x64.zip")
    }

    fn release(version: [u32; 3], build: u32) -> Release {
        let [a, b, c] = version;
        let json = manifest(&format!("{a}.{b}.{c}"), build, &good_url(), &"a".repeat(64), 10);
        parse(json.as_bytes(), "windows-x86_64", &Source::github()).unwrap().unwrap()
    }

    /// Answers every request with `response`, on this machine.
    fn serve(response: &'static str) -> String {
        let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let at = server.local_addr().unwrap();
        std::thread::spawn(move || {
            for stream in server.incoming() {
                let Ok(mut s) = stream else { continue };
                let _ = s.read(&mut [0; 2048]);
                let _ = s.write_all(response.as_bytes());
            }
        });
        format!("http://{at}/latest.json")
    }

    #[test]
    fn newer_by_version_then_build_and_never_back() {
        let here = tag([0, 2, 0], 48);
        assert!(is_newer(&release([0, 2, 0], 49), here, COMMIT));
        assert!(is_newer(&release([0, 10, 0], 49), here, COMMIT), "0.10 is after 0.2");
        assert!(!is_newer(&release([0, 2, 0], 48), here, COMMIT));
        assert!(!is_newer(&release([0, 2, 0], 47), here, COMMIT), "a copy built ahead of the release stays");
        assert!(!is_newer(&release([0, 1, 9], 99), here, COMMIT));
        assert!(!is_newer(&release([0, 3, 0], 49), here, OTHER), "the same commit is the same build");
        // Built without git: only a higher version counts.
        let unknown = tag([0, 2, 0], 0);
        assert!(!is_newer(&release([0, 2, 0], 49), unknown, ""));
        assert!(is_newer(&release([0, 2, 1], 49), unknown, ""));
        assert_eq!((here.to_string(), unknown.to_string()), ("0.2.0 (48)".into(), "0.2.0".into()));
        assert_eq!(Tag::parse("1.2", 0), None);
        assert_eq!(Tag::parse("1.2.3-beta", 0), None);
    }

    #[test]
    fn the_manifest_is_read_strictly() {
        let github = Source::github();
        let read = |json: &str, target: &str| parse(json.as_bytes(), target, &github);
        let sha = "b".repeat(64);
        let good = manifest("0.2.0", 49, &good_url(), &sha, 10);
        let r = read(&good, "windows-x86_64").unwrap().unwrap();
        assert_eq!((r.tag, r.commit.as_str(), r.notes.as_str()), (tag([0, 2, 0], 49), OTHER, "- One thing"));
        assert_eq!(r.page, format!("{REPO}/releases/tag/build-49"));
        // No build for this system is not an error.
        assert_eq!(read(&good, "macos-x86_64"), Ok(None));
        for bad in [
            "<html>rate limited</html>".to_string(),
            "{}".into(),
            manifest("latest", 49, &good_url(), &sha, 10),
            manifest("0.2.0", 49, "https://example.com/livae.zip", &sha, 10),
            manifest("0.2.0", 49, &format!("{REPO}/releases/download/../../../../other/livae.zip"), &sha, 10),
            manifest("0.2.0", 49, &good_url(), "abc", 10),
            manifest("0.2.0", 49, &good_url(), &sha, 0),
            manifest("0.2.0", 49, &good_url(), &sha, MAX_DOWNLOAD + 1),
            good.replace(OTHER, "main"),
        ] {
            assert_eq!(read(&bad, "windows-x86_64"), Err(Error::Manifest), "{bad}");
        }
        // A page elsewhere is not opened.
        let r = read(&good.replace("/releases/tag/build-49", "evil"), "windows-x86_64").unwrap().unwrap();
        assert_eq!(r.page, format!("{REPO}/releases/latest"));
    }

    #[test]
    fn a_download_must_match_its_hash_and_size() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("livae.zip"), "abc").unwrap();
        let source = Source::test(&format!("file://{}/latest.json", dir.path().display()));
        let abc = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
        let asset = |sha: &str, size| Asset { url: format!("{}livae.zip", source.prefix), sha256: sha.into(), size };
        let to = dir.path().join("got.zip");
        assert_eq!(download(&source, &asset(abc, 3), &to), Ok(()));
        assert_eq!(std::fs::read(&to).unwrap(), b"abc");
        assert_eq!(download(&source, &asset(&abc.to_uppercase(), 3), &to), Ok(()));
        assert_eq!(download(&source, &asset(&abc.replace('b', "c"), 3), &to), Err(Error::Damaged));
        assert_eq!(download(&source, &asset(abc, 4), &to), Err(Error::Damaged), "cut short");
        assert!(download(&source, &asset(abc, 2), &to).is_err(), "longer than it says");
    }

    #[test]
    fn network_trouble_is_quiet() {
        let here = tag([0, 2, 0], 48);
        let look = |url: &str| check(&Source::test(url), "windows-x86_64", here, COMMIT);
        // Nothing listens there.
        assert_eq!(look("http://127.0.0.1:1/latest.json"), Err(Error::Offline));
        // A release without a manifest (0.2.0) is no news; a limit or a broken server is tried again later.
        assert_eq!(look(&serve("HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")), Ok(None));
        assert_eq!(look(&serve("HTTP/1.1 429 Too Many Requests\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")), Err(Error::Offline));
        assert_eq!(look(&serve("HTTP/1.1 200 OK\r\nContent-Length: 5\r\nConnection: close\r\n\r\nhello")), Err(Error::Manifest));
        // GitHub's own source never leaves https.
        let mut github = Source::github();
        github.manifest = serve("HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}");
        assert_eq!(check(&github, TARGET, here, COMMIT), Err(Error::Offline));
    }

    #[test]
    fn looks_hourly_and_backs_off() {
        let mut s = Schedule::new(1000);
        assert!(!s.due(1000) && s.due(1000 + FIRST));
        s.checked(2000, true);
        assert!(!s.due(2000 + EVERY - 1) && s.due(2000 + EVERY));
        let waits: Vec<i64> = (0..9)
            .map(|_| {
                s.checked(5000, false);
                s.next - 5000
            })
            .collect();
        assert_eq!(waits, [300, 600, 1200, 2400, 4800, 9600, 19200, SLOWEST, SLOWEST]);
        s.checked(5000, true);
        assert_eq!(s.next, 5000 + EVERY);
        // A clock set back by a day does not silence it for a day.
        assert!(s.due(5000 - 86400));
    }

    /// The hourly look can take 20 seconds; "Update" pressed in them did nothing, with "Installing" left on screen.
    #[test]
    fn update_pressed_during_a_look_still_installs() {
        let known = release([0, 2, 0], 49);
        let setup = Setup { dir: PathBuf::new(), installed: None, source: Source::github(), sign: |_| Ok(()), changed: || {} };
        let mut u = Updater { setup, memory: Memory::default(), schedule: Schedule::new(0), release: Some(known.clone()), status: Status::Checking, waits_said: false };
        assert_eq!(u.begin(), Some(known.clone()));
        assert_eq!(u.begin(), None, "a second press starts nothing");
        // The look ends: the install stays, with the release it is getting ready.
        u.looked(Ok(Some(release([0, 2, 0], 50))), 100);
        assert_eq!((&u.status, u.release.as_ref(), u.schedule.next), (&Status::Installing, Some(&known), 100 + EVERY));
        // With nothing pressed, the look's answer counts.
        u.status = Status::Checking;
        u.looked(Ok(None), 200);
        assert_eq!((&u.status, u.release.as_ref()), (&Status::Checked, None));
    }

    #[test]
    fn a_version_is_shown_once_and_skipped_for_good() {
        let dir = tempfile::tempdir().unwrap();
        let (old, new) = (tag([0, 2, 0], 49), tag([0, 2, 0], 50));
        let mut m = Memory::load(dir.path());
        assert!(m.offers(old) && m.announces(old));
        m.announced = Some(old);
        assert!(m.offers(old) && !m.announces(old), "still in the menu, not on screen again");
        assert!(m.announces(new));
        m.skipped = Some(old);
        m.save(dir.path());
        let m = Memory::load(dir.path());
        assert!(!m.offers(old) && m.offers(new), "kept over a restart; the next version counts again");
        std::fs::write(dir.path().join(MEMORY), "{").unwrap();
        assert_eq!(Memory::load(dir.path()), Memory::default());
    }

    #[test]
    fn the_swap_keeps_the_old_copy_and_undoes_itself() {
        let dir = tempfile::tempdir().unwrap();
        let installed = dir.path().join("Livae.app");
        let fresh = staging(&installed).join("new/Livae.app");
        let put = |at: &Path, text: &str| {
            std::fs::create_dir_all(at).unwrap();
            std::fs::write(at.join("what"), text).unwrap();
        };
        let what = |at: &Path| std::fs::read_to_string(at.join("what")).unwrap_or_default();
        put(&installed, "one");
        for (new, old) in [("two", "one"), ("three", "two")] {
            put(&fresh, new);
            assert_eq!(swap(&installed, &fresh), Ok(()));
            assert_eq!((what(&installed).as_str(), what(&staging(&installed).join("previous")).as_str()), (new, old));
            assert!(!fresh.exists());
        }
        // The new copy is gone (a cleaner, a full disk): Livae stays.
        assert_eq!(swap(&installed, &fresh), Err(Error::Place));
        assert_eq!(what(&installed), "three");
    }

    #[cfg(unix)]
    #[test]
    fn the_new_program_must_start_and_be_the_release() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let program = |name: &str, body: &str| {
            let at = dir.path().join(name);
            std::fs::write(&at, format!("#!/bin/sh\n{body}\n")).unwrap();
            std::fs::set_permissions(&at, std::fs::Permissions::from_mode(0o755)).unwrap();
            at
        };
        let line = line_for(tag([0, 2, 0], 49), OTHER);
        assert_eq!(line, format!("Livae 0.2.0 (49) {OTHER}"));
        let good = program("good", &format!("[ \"$1\" = --version ] && echo '{line}'"));
        let other = program("other", "echo 'Livae 0.2.0 (12) x'");
        let crash = program("crash", &format!("echo '{line}'; exit 1"));
        // Other tests start programs meanwhile; a file one of them still holds open for writing cannot run.
        std::thread::sleep(Duration::from_millis(200));
        assert_eq!(starts(&good, &line), Ok(()));
        assert_eq!(starts(&other, &line), Err(Error::Program));
        assert_eq!(starts(&crash, &line), Err(Error::Program));
        assert_eq!(starts(&dir.path().join("missing"), &line), Err(Error::Program));
    }

    #[test]
    fn one_line_says_where_livae_stands() {
        let (here, new) = (tag([0, 2, 0], 48), tag([0, 2, 0], 49));
        let say = |offered, status| describe(here, offered, &status);
        assert_eq!(say(None, Status::Checked), "Livae 0.2.0 (48), up to date");
        assert_eq!(say(None, Status::CheckFailed(Error::Offline)), "Livae 0.2.0 (48), GitHub did not answer");
        assert_eq!(say(Some(new), Status::CheckFailed(Error::Offline)), "0.2.0 (49) is out, you have 0.2.0 (48)");
        assert_eq!(say(Some(new), Status::Installing), "Installing 0.2.0 (49)\u{2026}");
        assert_eq!(say(Some(new), Status::InstallFailed(Error::Damaged)), "0.2.0 (49) is not installed: the download was damaged");
    }
}
