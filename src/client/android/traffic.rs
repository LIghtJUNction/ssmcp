//! Device-local, publisher relay binary payload meter. Never used for billing.
//! UTC calendar buckets; checkpoints are cumulative, so restarts never replay a delta.
#[cfg(test)]
use super::nonce;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    fs::{self, OpenOptions},
    io::{self, Read, Write},
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
    sync::{Arc, Mutex, mpsc},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

#[cfg(target_os = "android")]
use std::sync::OnceLock;

const FILE: &str = "relay-traffic-v1.json";
const MAX_BYTES: u64 = 4 * 1024 * 1024;
const MAX_ROUTES: usize = 64;
const KEEP_DAYS: u64 = 62;
const CHECKPOINT: u64 = 5;

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |x| x.as_secs())
}

fn month(day: u64) -> Option<String> {
    let t: libc::time_t = day.checked_mul(86400)?.try_into().ok()?;
    let mut out = std::mem::MaybeUninit::<libc::tm>::uninit();
    // UTC is intentional, independent of system timezone changes.
    let result = unsafe { libc::gmtime_r(&t, out.as_mut_ptr()) };
    if result.is_null() {
        return None;
    }
    let tm = unsafe { out.assume_init() };
    let year = tm.tm_year.checked_add(1900)?;
    (1970..=9999)
        .contains(&year)
        .then(|| format!("{year:04}-{:02}", tm.tm_mon + 1))
}

fn safe_route(s: &str) -> bool {
    s.len() <= 256
        && !s.chars().any(char::is_control)
        && s.split_once('@')
            .is_some_and(|(a, b)| !a.is_empty() && !b.is_empty() && !b.contains('@'))
}
#[derive(Clone, Copy, Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Bytes {
    upload: u64,
    download: u64,
}
impl Bytes {
    fn add(&mut self, b: Self) {
        self.upload = self.upload.saturating_add(b.upload);
        self.download = self.download.saturating_add(b.download);
    }
}
#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Ledger {
    version: u8,
    first_seen: u64,
    updated_at: u64,
    #[serde(default)]
    checkpoint_at: u64,
    limited: bool,
    days: BTreeMap<u64, BTreeMap<String, Bytes>>,
    #[serde(default)]
    quarantine: BTreeMap<u64, BTreeMap<String, Bytes>>,
    #[serde(default)]
    frontier: Option<u64>,
}
impl Ledger {
    fn new(at: u64) -> Self {
        Self {
            version: 1,
            first_seen: at,
            updated_at: at,
            checkpoint_at: 0,
            limited: false,
            days: BTreeMap::new(),
            quarantine: BTreeMap::new(),
            frontier: None,
        }
    }
    fn valid(&self) -> bool {
        self.version == 1
            && self.first_seen > 0
            && self.updated_at >= self.first_seen
            && self.days.len() <= KEEP_DAYS as usize
            && self.quarantine.len() <= KEEP_DAYS as usize
            && self.frontier.is_none_or(|day| self.days.contains_key(&day))
            && self
                .days
                .values()
                .chain(self.quarantine.values())
                .flat_map(|r| r.keys())
                .filter(|r| r.as_str() != "(other)")
                .collect::<std::collections::BTreeSet<_>>()
                .len()
                <= MAX_ROUTES
            && self
                .days
                .iter()
                .chain(self.quarantine.iter())
                .all(|(day, routes)| {
                    month(*day).is_some()
                        && *day >= self.first_seen / 86400
                        && routes.len() <= MAX_ROUTES + 1
                        && routes.keys().all(|k| k == "(other)" || safe_route(k))
                })
    }
    fn record(&mut self, at: u64, route: &str, up: bool, amount: usize) {
        let day = at / 86400;
        if day > 2_932_896 || at == 0 {
            self.limited = true;
            return;
        }
        // On a corrected clock, the first observed time can move earlier. Never
        // permanently reject the corrected date due to an earlier bad timestamp.
        if at < self.updated_at {
            self.limited = true;
        }
        self.first_seen = self.first_seen.min(at);
        let frontier = self
            .frontier
            .or_else(|| self.days.keys().next_back().copied());
        // A discontinuity is measured separately. Consecutive days within this
        // untrusted range NEVER advance the normal pruning frontier, even after
        // process restarts. The clock alone cannot authenticate a remote gap.
        let quarantined = frontier.is_some_and(|f| day > f.saturating_add(1));
        let ledger = if quarantined {
            &self.quarantine
        } else {
            &self.days
        };
        let known = ledger.get(&day).is_some_and(|r| r.contains_key(route)) || {
            let unique: std::collections::BTreeSet<_> = self
                .days
                .values()
                .chain(self.quarantine.values())
                .flat_map(|r| r.keys())
                .filter(|r| r.as_str() != "(other)")
                .collect();
            unique.contains(&route.to_owned()) || unique.len() < MAX_ROUTES
        };
        let ledger = if quarantined {
            self.limited = true;
            &mut self.quarantine
        } else {
            &mut self.days
        };
        if !ledger.contains_key(&day) && ledger.len() >= KEEP_DAYS as usize {
            let oldest = *ledger.keys().next().expect("full ledger");
            // Only one bucket per new date can be retired; distant observations
            // never touch normal history. Do not drop a newer day on rollback.
            if oldest < day.saturating_sub(KEEP_DAYS - 1) {
                ledger.remove(&oldest);
            } else {
                self.limited = true;
                return;
            }
        }
        let routes = ledger.entry(day).or_default();
        if !quarantined {
            self.frontier = Some(day);
        }
        let route = if safe_route(route) && known {
            route
        } else {
            self.limited = true;
            "(other)"
        };
        if !routes.contains_key(route) {
            routes.insert(route.to_owned(), Bytes::default());
        }
        let b = routes.get_mut(route).expect("route was just inserted");
        if up {
            b.upload = b.upload.saturating_add(amount as u64);
        } else {
            b.download = b.download.saturating_add(amount as u64);
        }
        self.updated_at = at;
    }
    fn view(&self, at: u64) -> Value {
        if at < self.first_seen {
            return Value::Null;
        }
        let Some(period) = month(at / 86400) else {
            return Value::Null;
        };
        let mut total = Bytes::default();
        let mut routes = BTreeMap::<String, Bytes>::new();
        for (day, values) in self.days.iter().chain(self.quarantine.iter()) {
            if month(*day).as_deref() != Some(&period) {
                continue;
            }
            for (route, b) in values {
                total.add(*b);
                routes.entry(route.clone()).or_default().add(*b);
            }
        }
        json!({"version":1,"scope":"publisher_relay_ws_binary_payload","timezone":"UTC",
            "month":period,"first_seen":self.first_seen,"updated_at":self.updated_at,
            "checkpoint_seconds":CHECKPOINT,"checkpoint_at":self.checkpoint_at,
            "stale":self.checkpoint_at==0 || at.abs_diff(self.checkpoint_at)>CHECKPOINT*4,"limited":self.limited,
            "total":total,"relays":routes})
    }
}
fn load(path: &Path) -> io::Result<Ledger> {
    let f = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)?;
    let m = f.metadata()?;
    if !m.is_file()
        || m.uid() != unsafe { libc::geteuid() }
        || m.mode() & 0o777 != 0o600
        || m.nlink() != 1
        || m.len() > MAX_BYTES
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "invalid traffic ledger",
        ));
    }
    let mut buf = Vec::new();
    f.take(MAX_BYTES + 1).read_to_end(&mut buf)?;
    if buf.len() as u64 > MAX_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "oversized traffic ledger",
        ));
    }
    let ledger: Ledger = serde_json::from_slice(&buf)?;
    if !ledger.valid() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "invalid traffic ledger",
        ));
    }
    Ok(ledger)
}
fn private_state(state: &Path) -> bool {
    fs::symlink_metadata(state).is_ok_and(|m| {
        m.is_dir() && m.uid() == unsafe { libc::geteuid() } && m.mode() & 0o777 == 0o700
    })
}
pub(super) fn view(state: &Path) -> Value {
    if !private_state(state) {
        return Value::Null;
    }
    load(&state.join(FILE)).map_or(Value::Null, |l| l.view(now()))
}
// One fixed staging name under the exclusive meter writer lock. Only remove our
// own regular 0600 file; unknown files, links and directories fail closed.
fn save(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let parent = path
        .parent()
        .ok_or_else(|| io::Error::other("missing ledger parent"))?;
    let temp = parent.join(".relay-traffic-v1.pending");
    match fs::symlink_metadata(&temp) {
        Ok(m)
            if m.is_file()
                && m.uid() == unsafe { libc::geteuid() }
                && m.mode() & 0o777 == 0o600
                && m.nlink() == 1 =>
        {
            fs::remove_file(&temp)?
        }
        Ok(_) => return Err(io::Error::other("invalid traffic staging path")),
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => return Err(e),
    }
    let mut f = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&temp)?;
    let result = (|| {
        f.write_all(bytes)?;
        f.sync_all()?;
        fs::rename(&temp, path)?;
        fs::File::open(parent)?.sync_all()
    })();
    if result.is_err() {
        let _ = fs::remove_file(temp);
    }
    result
}

// A process-monotonic reference detects wall-clock discontinuities. UTC buckets
// remain unaffected by timezone changes; an inaccurate clock is marked limited.
struct Clock {
    wall: u64,
    monotonic: Instant,
}
impl Clock {
    fn new(wall: u64) -> Self {
        Self {
            wall,
            monotonic: Instant::now(),
        }
    }
    fn accepts(&self, wall: u64, elapsed: u64) -> bool {
        wall.abs_diff(self.wall.saturating_add(elapsed)) <= 300
    }
    fn current(&mut self, wall: u64) -> bool {
        let accepted = self.accepts(wall, self.monotonic.elapsed().as_secs());
        if !accepted {
            *self = Self::new(wall);
        }
        accepted
    }
}
#[cfg(target_os = "android")]
static FLUSH: OnceLock<mpsc::Sender<tokio::sync::oneshot::Sender<bool>>> = OnceLock::new();
#[cfg(target_os = "android")]
pub(super) async fn flush_active() {
    let Some(sender) = FLUSH.get() else {
        return;
    };
    if !request_flush(sender).await {
        eprintln!("ssmcp: traffic checkpoint incomplete at shutdown");
    }
}
async fn request_flush(sender: &mpsc::Sender<tokio::sync::oneshot::Sender<bool>>) -> bool {
    let (tx, rx) = tokio::sync::oneshot::channel();
    sender.send(tx).is_ok()
        && matches!(
            tokio::time::timeout(Duration::from_secs(3), rx).await,
            Ok(Ok(true))
        )
}
#[cfg(any(target_os = "android", test))]
#[derive(Clone)]
pub(super) struct Meter(Arc<Mutex<(Ledger, bool, Clock)>>);
#[cfg(any(target_os = "android", test))]
impl Meter {
    #[cfg(target_os = "android")]
    pub(super) fn open(state: PathBuf) -> Option<Self> {
        if !private_state(&state) {
            return None;
        }
        let lock = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(false)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(state.join("relay-traffic.lock"))
            .ok()?;
        let m = lock.metadata().ok()?;
        if !m.is_file()
            || m.uid() != unsafe { libc::geteuid() }
            || m.mode() & 0o777 != 0o600
            || m.nlink() != 1
            || lock.try_lock().is_err()
        {
            return None;
        }
        let path = state.join(FILE);
        let ledger = match load(&path) {
            Ok(l) => l,
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ledger::new(now()),
            Err(_) => return None, // preserve unexpected existing files
        };
        if !ledger.valid() {
            return None;
        }
        let meter = Self(Arc::new(Mutex::new((ledger, true, Clock::new(now())))));
        let (tx, rx) = mpsc::channel::<tokio::sync::oneshot::Sender<bool>>();
        let worker = meter.clone();
        std::thread::Builder::new()
            .name("relay-traffic-checkpoint".into())
            .spawn(move || {
                let _lock = lock;
                worker.run_worker(path, rx);
            })
            .ok()?;
        FLUSH.set(tx).ok()?;
        Some(meter)
    }
    fn run_worker(&self, path: PathBuf, rx: mpsc::Receiver<tokio::sync::oneshot::Sender<bool>>) {
        loop {
            self.checkpoint(&path);
            match rx.recv_timeout(Duration::from_secs(CHECKPOINT)) {
                Ok(ack) => {
                    let _ = ack.send(self.checkpoint(&path));
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
            }
        }
    }
    fn checkpoint(&self, path: &Path) -> bool {
        let snapshot = {
            let Ok(mut l) = self.0.lock() else {
                return false;
            };
            if !l.1 {
                return true;
            }
            l.1 = false;
            let mut snapshot = l.0.clone();
            snapshot.checkpoint_at = now();
            snapshot
        };
        // Snapshot is cumulative and one worker owns writes. On failure, retain dirty state.
        let ok = serde_json::to_vec(&snapshot)
            .ok()
            .filter(|b| b.len() as u64 <= MAX_BYTES)
            .is_some_and(|b| save(path, &b).is_ok());
        if !ok && let Ok(mut l) = self.0.lock() {
            l.1 = true;
        }
        ok
    }
    pub(super) fn record(&self, route: &str, up: bool, amount: usize) {
        if let Ok(mut l) = self.0.lock() {
            let wall = now();
            if l.2.current(wall) {
                l.0.record(wall, route, up, amount);
            } else {
                l.0.limited = true;
            }
            l.1 = true;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn month_boundary_and_restart_are_cumulative() {
        let dec = 1798761599; // 2026-12-31 23:59:59 UTC
        assert_eq!(month(dec / 86400).as_deref(), Some("2026-12"));
        let mut l = Ledger::new(dec);
        l.record(dec, "a@relay", true, 7);
        l.record(dec, "b@relay", false, 9);
        let bytes = serde_json::to_vec(&l).unwrap();
        let mut restored: Ledger = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(
            restored.view(dec)["total"],
            json!({"upload":7,"download":9})
        );
        restored.record(dec + 1, "a@relay", true, 2);
        restored.record(dec + 1, "a@relay", false, 3);
        assert_eq!(restored.view(dec + 1)["month"], "2027-01");
        assert_eq!(
            restored.view(dec + 1)["total"],
            json!({"upload":2,"download":3})
        );
        assert_eq!(restored.view(dec)["relays"]["b@relay"]["download"], 9);
    }
    #[test]
    fn concurrent_checkpoints_reload_without_double_count_and_reject_links() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("ssmcp-traffic-{}", nonce().unwrap()));
        fs::create_dir(&dir).unwrap();
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o700)).unwrap();
        let path = dir.join(FILE);
        let m = Meter(Arc::new(Mutex::new((
            Ledger::new(now()),
            true,
            Clock::new(now()),
        ))));
        let mut workers = vec![];
        for i in 0..8 {
            let m = m.clone();
            workers.push(std::thread::spawn(move || {
                for _ in 0..100 {
                    m.record(
                        if i % 2 == 0 { "a@relay" } else { "b@relay" },
                        i % 2 == 0,
                        17,
                    );
                }
            }));
        }
        for w in workers {
            w.join().unwrap();
        }
        m.checkpoint(&path);
        let restored = load(&path).unwrap();
        assert_eq!(
            restored.view(now())["total"],
            json!({"upload":6800,"download":6800})
        );
        let m = Meter(Arc::new(Mutex::new((restored, false, Clock::new(now())))));
        m.record("b@relay", false, 1);
        m.checkpoint(&path);
        m.checkpoint(&path);
        assert_eq!(view(&dir)["total"], json!({"upload":6800,"download":6801}));
        fs::rename(&path, dir.join("saved")).unwrap();
        std::os::unix::fs::symlink(dir.join("saved"), &path).unwrap();
        assert!(view(&dir).is_null());
        fs::remove_dir_all(dir).unwrap();
    }
    #[test]
    fn wall_clock_jump_and_correction_preserve_existing_days() {
        let mut l = Ledger::new(1798761599);
        let start = l.first_seen;
        for n in 0..62 {
            l.record(start + n * 86400, "a@relay", true, 1);
        }
        let before = l.days.clone();
        let current = start + 61 * 86400;
        let clock = Clock::new(current);
        assert!(!clock.accepts(current + 100 * 86400, 1));
        assert!(clock.accepts(current + 2, 2));
        // A persisted future gap cannot advance the trusted frontier on the
        // next future day. Both observations survive only in the isolated map.
        l.record(current + 100 * 86400, "a@relay", true, 99);
        let mut l: Ledger = serde_json::from_slice(&serde_json::to_vec(&l).unwrap()).unwrap();
        l.record(current + 101 * 86400, "a@relay", true, 100);
        assert!(l.limited);
        assert_eq!(l.days.len(), before.len());
        assert!(before.keys().all(|d| l.days.contains_key(d)));
        assert_eq!(l.quarantine.len(), 2);
        assert_eq!(l.frontier, Some(current / 86400));
        l.record(current, "a@relay", true, 1);
        assert_eq!(l.days[&(current / 86400)]["a@relay"].upload, 2);
        l.record(current + 86400, "a@relay", false, 2);
        assert_eq!(l.days.len(), 62);
        assert_eq!(l.days[&((current + 86400) / 86400)]["a@relay"].download, 2);
        assert!(l.valid());
    }
    #[test]
    fn restart_with_backward_clock_marks_measurement_limited() {
        let start = 1798761599;
        let mut l = Ledger::new(start);
        l.record(start, "a@relay", true, 1);
        l.record(start + 86400, "a@relay", false, 2);
        assert!(!l.limited);
        let mut restored: Ledger =
            serde_json::from_slice(&serde_json::to_vec(&l).unwrap()).unwrap();
        restored.record(start, "a@relay", true, 3);
        assert!(restored.limited);
        assert_eq!(restored.view(start)["total"]["upload"], 4);
        assert_eq!(restored.view(start + 86400)["total"]["download"], 2);
    }
    #[test]
    fn initially_wrong_future_clock_recovers_after_correction() {
        let correct = 1798761599;
        let future = correct + 100 * 86400;
        let mut ledger = Ledger::new(future);
        ledger.record(future, "a@relay", true, 100);
        let mut guard = Clock::new(future);
        assert!(!guard.current(correct));
        assert!(guard.current(correct));
        ledger.record(correct, "a@relay", true, 7);
        ledger.record(correct + 1, "a@relay", false, 9);
        assert_eq!(ledger.first_seen, correct);
        assert_eq!(ledger.updated_at, correct + 1);
        assert_eq!(ledger.view(correct)["total"]["upload"], 7);
        assert_eq!(ledger.view(correct + 1)["total"]["download"], 9);
        assert_eq!(ledger.frontier, Some((correct + 1) / 86400));
        assert!(ledger.valid());
        let previous = ledger.days.clone();
        ledger.record(future + 86400, "a@relay", true, 1);
        assert_eq!(ledger.days.len(), previous.len());
        assert_eq!(ledger.quarantine.len(), 1);
    }
    #[tokio::test]
    async fn shutdown_request_flushes_dirty_checkpoint_before_periodic_tick() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("ssmcp-traffic-shutdown-{}", nonce().unwrap()));
        fs::create_dir(&dir).unwrap();
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o700)).unwrap();
        let path = dir.join(FILE);
        let meter = Meter(Arc::new(Mutex::new((
            Ledger::new(now()),
            true,
            Clock::new(now()),
        ))));
        assert!(meter.checkpoint(&path));
        let (tx, rx) = mpsc::channel();
        let worker = meter.clone();
        let p = path.clone();
        let worker = std::thread::spawn(move || worker.run_worker(p, rx));
        meter.record("a@relay", true, 19);
        assert!(request_flush(&tx).await);
        assert_eq!(load(&path).unwrap().view(now())["total"]["upload"], 19);
        drop(tx);
        worker.join().unwrap();
        fs::remove_dir_all(dir).unwrap();
    }
    #[test]
    fn fixed_checkpoint_staging_recovery_and_failure_preserve_ledger() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("ssmcp-traffic-stage-{}", nonce().unwrap()));
        fs::create_dir(&dir).unwrap();
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o700)).unwrap();
        let path = dir.join(FILE);
        let pending = dir.join(".relay-traffic-v1.pending");
        let m = Meter(Arc::new(Mutex::new((
            Ledger::new(now()),
            true,
            Clock::new(now()),
        ))));
        m.record("a@relay", true, 1);
        assert!(m.checkpoint(&path));
        let original = fs::read(&path).unwrap();
        OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&pending)
            .unwrap()
            .write_all(b"crashed partial snapshot")
            .unwrap();
        m.record("a@relay", true, 2);
        assert!(m.checkpoint(&path));
        assert!(!pending.exists());
        assert_eq!(load(&path).unwrap().view(now())["total"]["upload"], 3);
        let latest = fs::read(&path).unwrap();
        assert_ne!(original, latest);
        std::os::unix::fs::symlink(&path, &pending).unwrap();
        m.record("a@relay", true, 4);
        assert!(!m.checkpoint(&path));
        assert_eq!(fs::read(&path).unwrap(), latest);
        assert!(pending.is_symlink());
        fs::remove_file(&pending).unwrap();
        assert!(m.checkpoint(&path));
        assert_eq!(load(&path).unwrap().view(now())["total"]["upload"], 7);
        assert!(
            dir.read_dir()
                .unwrap()
                .all(|e| e.unwrap().file_name() == FILE)
        );
        fs::remove_dir_all(dir).unwrap();
    }
    #[test]
    fn bounded_routes_and_days_and_saturating_total() {
        let mut l = Ledger::new(1798761599);
        for i in 0..80 {
            l.record(1798761599, &format!("a{i}@relay"), true, 1);
        }
        assert!(l.limited);
        assert_eq!(l.view(1798761599)["total"]["upload"], 80);
        for n in 1..100 {
            l.record(1798761599 + n * 86400, "a@relay", false, 1);
        }
        assert_eq!(l.days.len(), 62);
        assert!(l.valid());
    }
}
