//! Device-local, publisher relay binary payload meter. Never used for billing.
//! UTC calendar buckets; checkpoints are cumulative, so restarts never replay a delta.
#[cfg(any(target_os = "android", test))]
use super::nonce;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    fs::{self, OpenOptions},
    io::{self, Read, Write},
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::Path,
    sync::{Arc, Mutex},
    time::{SystemTime, UNIX_EPOCH},
};

#[cfg(target_os = "android")]
use std::{path::PathBuf, time::Duration};

const FILE: &str = "relay-traffic-v1.json";
const MAX_BYTES: u64 = 2 * 1024 * 1024;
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
    limited: bool,
    days: BTreeMap<u64, BTreeMap<String, Bytes>>,
}
impl Ledger {
    fn new(at: u64) -> Self {
        Self {
            version: 1,
            first_seen: at,
            updated_at: at,
            limited: false,
            days: BTreeMap::new(),
        }
    }
    fn valid(&self) -> bool {
        self.version == 1
            && self.first_seen > 0
            && self.updated_at >= self.first_seen
            && self.days.len() <= KEEP_DAYS as usize
            && self
                .days
                .values()
                .flat_map(|r| r.keys())
                .filter(|r| r.as_str() != "(other)")
                .collect::<std::collections::BTreeSet<_>>()
                .len()
                <= MAX_ROUTES
            && self.days.iter().all(|(day, routes)| {
                month(*day).is_some()
                    && *day >= self.first_seen / 86400
                    && *day <= self.updated_at / 86400
                    && routes.len() <= MAX_ROUTES + 1
                    && routes.keys().all(|k| k == "(other)" || safe_route(k))
            })
    }
    fn record(&mut self, at: u64, route: &str, up: bool, amount: usize) {
        let day = at / 86400;
        if day > 2_932_896 || at < self.first_seen {
            self.limited = true;
            return;
        }
        let newest = self
            .days
            .keys()
            .next_back()
            .copied()
            .unwrap_or(day)
            .max(day);
        let floor = newest.saturating_sub(KEEP_DAYS - 1);
        if self.days.keys().next().is_some_and(|old| *old < floor) {
            self.days.retain(|d, _| *d >= floor);
        }
        if day < floor {
            self.limited = true;
            return;
        }
        let known = self.days.get(&day).is_some_and(|r| r.contains_key(route)) || {
            let unique: std::collections::BTreeSet<_> = self
                .days
                .values()
                .flat_map(|r| r.keys())
                .filter(|r| r.as_str() != "(other)")
                .collect();
            unique.contains(&route.to_owned()) || unique.len() < MAX_ROUTES
        };
        let routes = self.days.entry(day).or_default();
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
        self.updated_at = self.updated_at.max(at);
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
        for (day, values) in &self.days {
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
            "checkpoint_seconds":CHECKPOINT,"limited":self.limited,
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
fn save(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let parent = path
        .parent()
        .ok_or_else(|| io::Error::other("missing ledger parent"))?;
    let temp = parent.join(format!(
        ".traffic-{}",
        nonce().map_err(|_| io::Error::other("random source unavailable"))?
    ));
    let result = (|| {
        let mut f = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&temp)?;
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
#[cfg(any(target_os = "android", test))]
#[derive(Clone)]
pub(super) struct Meter(Arc<Mutex<(Ledger, bool)>>);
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
        let meter = Self(Arc::new(Mutex::new((ledger, true))));
        let worker = meter.clone();
        std::thread::Builder::new()
            .name("relay-traffic-checkpoint".into())
            .spawn(move || {
                let _lock = lock;
                loop {
                    worker.checkpoint(&path);
                    std::thread::sleep(Duration::from_secs(CHECKPOINT));
                }
            })
            .ok()?;
        Some(meter)
    }
    fn checkpoint(&self, path: &Path) {
        let snapshot = {
            let Ok(mut l) = self.0.lock() else {
                return;
            };
            if !l.1 {
                return;
            }
            l.1 = false;
            l.0.clone()
        };
        // Snapshot is cumulative and one worker owns writes. On failure, retain dirty state.
        if serde_json::to_vec(&snapshot)
            .ok()
            .filter(|b| b.len() as u64 <= MAX_BYTES)
            .is_none_or(|b| save(path, &b).is_err())
        {
            if let Ok(mut l) = self.0.lock() {
                l.1 = true;
            }
        }
    }
    pub(super) fn record(&self, route: &str, up: bool, amount: usize) {
        if let Ok(mut l) = self.0.lock() {
            l.0.record(now(), route, up, amount);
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
        let m = Meter(Arc::new(Mutex::new((Ledger::new(now()), true))));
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
        let m = Meter(Arc::new(Mutex::new((restored, false))));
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
