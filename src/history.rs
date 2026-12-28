//! What every app has used so far: the App history page. Counted while this program is open and
//! kept in `app-history.json`.
//!
//! Linux keeps no such history itself. Its counters only grow, so each sample adds how much they
//! grew since the last one. The last readings are saved too: whatever still runs when this
//! program opens again is counted on from there, also for the time in between.

use crate::{
    apps::{Group, Kind},
    sampler::{Snapshot, read},
    settings,
};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    fs, io,
    os::unix::fs::{MetadataExt as _},
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

const SAVE_EVERY: Duration = Duration::from_secs(60);

/// Containers and one-off services bring new names every day; those used least make room.
const MOST: usize = 1000;

const CGROUPS: &str = "/sys/fs/cgroup";

#[derive(Clone, Debug, PartialEq)]
pub struct App {
    /// The same for every start of the app, unlike the key of its `Group`.
    pub key: Arc<str>,
    pub title: Arc<str>,
    pub icon: Option<Arc<Path>>,
    /// Was seen as an app, not only as a background or system process.
    pub app: bool,
    /// Processor time in microseconds.
    pub cpu: u64,
    /// Bytes received and sent. `None` until they could be measured.
    pub network: Option<u64>,
    /// The part of them that went through a connection with a data limit.
    pub metered: Option<u64>,
}

/// The totals as the page shows them.
#[derive(Clone, Default)]
pub struct Usage {
    /// Seconds since 1970. 0 before the first sample.
    pub since: u64,
    pub apps: Vec<App>,
}

pub struct History {
    file: PathBuf,
    /// Counters start again with the system, so readings are only good for one start of it.
    boot: String,
    /// Whether Linux counts for whole groups, with the processes that have ended.
    cgroups: bool,
    since: u64,
    apps: BTreeMap<Arc<str>, App>,
    /// The last reading of each counter, in microseconds.
    counted: HashMap<String, u64>,
    saved: Option<Instant>,
}

/// The key and title of an app in the history: what stays the same when it is started again.
fn identity(group: &Group) -> (String, &str) {
    if let Some(id) = group.entry.as_deref().and_then(Path::file_stem) {
        return (format!("entry:{}", id.to_string_lossy()), &group.title);
    }
    if group.key.starts_with("app:") {
        return (format!("app:{}", group.title), &group.title);
    }
    if group.key.starts_with("unit:") {
        // Instances of a service, such as `getty@tty1`, count together.
        let first = |name: &'_ str| name.split('@').next().unwrap_or(name).len();
        return (group.key[..first(&group.key)].to_string(), &group.title[..first(&group.title)]);
    }
    (group.key.to_string(), &group.title)
}

pub fn file() -> PathBuf {
    settings::dir().join("app-history.json")
}

pub fn key(group: &Group) -> String {
    identity(group).0
}

/// The counter of a whole group: its name, unique until the system restarts, and its value.
fn group_time(dir: &str) -> Option<(String, u64)> {
    let path = format!("{CGROUPS}{dir}");
    let text = read(format!("{path}/cpu.stat"))?;
    let time = text.lines().find_map(|l| l.strip_prefix("usage_usec "))?.trim().parse().ok()?;
    Some((format!("{dir}#{}", fs::metadata(path).ok()?.ino()), time))
}

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(1, |t| t.as_secs())
}

impl History {
    pub fn load(file: PathBuf) -> Self {
        let boot = read("/proc/sys/kernel/random/boot_id").unwrap_or_default().trim().to_string();
        let text = fs::read_to_string(&file).unwrap_or_default();
        let cgroups = Path::new(CGROUPS).join("cgroup.controllers").exists();
        Self { file, cgroups, ..Self::parse(&text, boot) }
    }

    fn parse(text: &str, boot: String) -> Self {
        let v: Value = serde_json::from_str(text).unwrap_or_default();
        let app = |v: &Value| {
            let key: Arc<str> = v["key"].as_str()?.into();
            let app = App {
                key: key.clone(),
                title: v["title"].as_str()?.into(),
                // An app that was removed or updated may have left without it.
                icon: v["icon"].as_str().map(Path::new).filter(|p| p.exists()).map(Into::into),
                app: v["app"].as_bool()?,
                cpu: v["cpu"].as_u64()?,
                network: v["network"].as_u64(),
                metered: v["metered"].as_u64(),
            };
            Some((key, app))
        };
        let counted = v["counted"].as_object().filter(|_| v["boot"] == *boot);
        Self {
            file: PathBuf::new(),
            cgroups: false,
            since: v["since"].as_u64().unwrap_or(0),
            apps: v["apps"].as_array().into_iter().flatten().filter_map(app).collect(),
            counted: counted.into_iter().flatten().filter_map(|(k, v)| Some((k.clone(), v.as_u64()?))).collect(),
            boot,
            saved: None,
        }
    }

    fn to_json(&self) -> String {
        let apps: Vec<_> = self
            .apps
            .values()
            .map(|a| {
                json!({
                    "key": *a.key, "title": *a.title, "icon": a.icon.as_ref().map(|p| p.to_string_lossy()),
                    "app": a.app, "cpu": a.cpu, "network": a.network, "metered": a.metered,
                })
            })
            .collect();
        json!({ "since": self.since, "boot": self.boot, "apps": apps, "counted": self.counted }).to_string()
    }

    /// Does nothing before the first sample, when there is nothing to keep.
    pub fn save(&mut self) -> io::Result<()> {
        if self.since == 0 {
            return Ok(());
        }
        self.saved = Some(Instant::now());
        // It tells what somebody uses, so only that user may read it.
        settings::write_private(&self.file, &self.to_json())
    }

    /// Forgets everything counted so far. Readings stay, so old use doesn't come back.
    pub fn clear(&mut self) -> io::Result<()> {
        self.apps.clear();
        if self.since > 0 {
            self.since = now();
        }
        self.save()
    }

    /// Adds what was used since the last sample, and saves now and then.
    pub fn record(&mut self, s: &Snapshot) {
        self.add(s, group_time);
        if self.saved.is_none_or(|t| t.elapsed() >= SAVE_EVERY) {
            self.counted.retain(|name, _| match name.rsplit_once('#') {
                Some((dir, _)) => Path::new(&format!("{CGROUPS}{dir}")).exists(),
                None => true,
            });
            // Not worth a message: the next one tries again.
            self.save().ok();
        }
    }

    fn add(&mut self, s: &Snapshot, group_time: impl Fn(&str) -> Option<(String, u64)>) {
        // What was used before the history began is not part of it.
        let first = self.since == 0;
        if first {
            self.since = now();
        }
        let (mut groups, mut procs) = (HashSet::new(), HashSet::new());
        for p in &s.procs {
            let (key, title) = identity(&p.group);
            // One counter for each group, or for each process that has no group of its own.
            let reading = match p.group.cgroup.as_deref().filter(|_| self.cgroups) {
                Some(dir) if groups.insert(dir) => group_time(dir),
                Some(_) => None,
                None => {
                    let name = format!("{}:{}", p.id.pid, p.id.start);
                    // Once ended, a process may no longer tell which group had counted it.
                    let ended = matches!(p.state, 'Z' | 'X') && !self.counted.contains_key(&name);
                    if !ended {
                        procs.insert(name.clone());
                    }
                    (!ended).then_some((name, p.cpu_ms * 1000))
                }
            };
            if let Some((name, time)) = reading {
                let app = self.apps.entry(key.as_str().into()).or_insert_with_key(|key| App {
                    key: key.clone(),
                    title: title.into(),
                    icon: None,
                    app: false,
                    cpu: 0,
                    network: None,
                    metered: None,
                });
                if *app.title != *title {
                    app.title = title.into();
                }
                if p.group.icon.is_some() {
                    app.icon = p.group.icon.clone();
                }
                app.app |= p.group.kind == Kind::App;
                let before = self.counted.insert(name, time).unwrap_or(if first { time } else { 0 });
                app.cpu += time.saturating_sub(before);
            }
            if let Some(bytes) = p.net_bytes
                && let Some(app) = self.apps.get_mut(key.as_str())
            {
                *app.network.get_or_insert(0) += bytes;
                if let Some(metered) = s.metered {
                    *app.metered.get_or_insert(0) += if metered { bytes } else { 0 };
                }
            }
        }
        // A group can be empty for a moment and go on with the same counter, so `record` forgets those.
        self.counted.retain(|name, _| name.contains('#') || procs.contains(name));
        if self.apps.len() > MOST {
            let mut times: Vec<_> = self.apps.values().map(|a| a.cpu).collect();
            times.sort_unstable_by(|a, b| b.cmp(a));
            let least = times[MOST];
            self.apps.retain(|_, a| a.cpu > least);
        }
    }

    pub fn usage(&self) -> Arc<Usage> {
        Arc::new(Usage { since: self.since, apps: self.apps.values().cloned().collect() })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{proc, snapshot};

    fn empty() -> History {
        History { cgroups: true, ..History::parse("", "boot".into()) }
    }

    /// Saves and opens again, perhaps after the system was restarted.
    fn reopened(h: &History, boot: &str) -> History {
        History { cgroups: true, ..History::parse(&h.to_json(), boot.into()) }
    }

    /// A sample with one process of `group` that has used so many milliseconds.
    fn sample(pid: i32, group: &str, ms: u64) -> Snapshot {
        let mut p = proc(pid, "x", group);
        p.cpu_ms = ms;
        snapshot(vec![p])
    }

    fn none(_: &str) -> Option<(String, u64)> {
        None
    }

    fn cpu(h: &History) -> Vec<(&str, u64)> {
        h.apps.values().map(|a| (&*a.title, a.cpu / 1000)).collect()
    }

    fn change(s: &mut Snapshot, change: impl Fn(&mut Group)) {
        for p in &mut s.procs {
            let mut group = (*p.group).clone();
            change(&mut group);
            p.group = group.into();
        }
    }

    #[test]
    fn time_counts_from_the_start_of_the_history_and_only_once() {
        let mut h = empty();
        h.add(&sample(10, "A", 5000), none);
        assert_eq!(cpu(&h), [("A", 0)], "used before the history began");
        h.add(&sample(10, "A", 5300), none);
        assert_eq!(cpu(&h), [("A", 300)]);
        // Closed for a while: A went on, and B started meanwhile.
        let mut h = reopened(&h, "boot");
        let mut s = sample(10, "A", 6000);
        s.procs.extend(sample(11, "B", 40).procs);
        h.add(&s, none);
        assert_eq!(cpu(&h), [("A", 1000), ("B", 40)]);
        // Another process may get the old number after a restart.
        let mut h = reopened(&h, "other");
        h.add(&sample(10, "A", 7000), none);
        assert_eq!(cpu(&h), [("A", 8000), ("B", 40)]);
    }

    #[test]
    fn deleting_starts_again_from_zero() {
        let dir = std::env::temp_dir().join(format!("task-manager-app-history-{}", std::process::id()));
        let mut h = History { file: dir.join("h.json"), ..empty() };
        h.save().unwrap();
        assert!(!h.file.exists(), "nothing to keep yet");
        h.add(&sample(10, "A", 100), none);
        h.add(&sample(10, "A", 900), none);
        h.clear().unwrap();
        assert!(h.usage().apps.is_empty() && h.usage().since > 0);
        assert_eq!(fs::metadata(&h.file).unwrap().mode() & 0o777, 0o600);
        let mut h = History::parse(&fs::read_to_string(&h.file).unwrap(), "boot".into());
        h.add(&sample(10, "A", 950), none);
        assert_eq!(cpu(&h), [("A", 50)]);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_group_counts_as_a_whole_with_what_has_ended_in_it() {
        let mut h = empty();
        h.add(&snapshot(vec![]), none);
        let mut s = sample(10, "app:app-x-1.scope", 10);
        s.procs.extend(sample(11, "app:app-x-1.scope", 20).procs);
        change(&mut s, |g| g.cgroup = Some("/x-1".into()));
        h.add(&s, |dir| Some((format!("{dir}#7"), 9_000_000)));
        assert_eq!(cpu(&h), [("app:app-x-1.scope", 9000)]);
        // It ends while it is being read: its processes must not count again.
        h.add(&s, none);
        assert_eq!(cpu(&h)[0].1, 9000);
        // A group that was empty for a while goes on where it was.
        h.add(&snapshot(vec![]), none);
        h.add(&s, |dir| Some((format!("{dir}#7"), 9_500_000)));
        assert_eq!(cpu(&h)[0].1, 9500);
        // What ended may not say any more where it belonged.
        let mut ended = sample(10, "name:x", 10);
        ended.procs[0].state = 'Z';
        h.add(&ended, none);
        assert_eq!(cpu(&h).len(), 1);
        // Without groups, processes count one by one.
        h.cgroups = false;
        h.add(&s, none);
        assert_eq!(cpu(&h)[0].1, 9530);
    }

    #[test]
    fn every_start_of_an_app_is_the_same_app() {
        let group = |key: &str, title: &str, entry: Option<&str>| {
            let mut g = (*proc(1, "x", key).group).clone();
            (g.title, g.entry) = (title.into(), entry.map(|e| Path::new(e).into()));
            g
        };
        let same = |a: Group, b: Group| assert_eq!(identity(&a), identity(&b));
        let entry = Some("/usr/share/applications/firefox.desktop");
        same(group("app:app-firefox@1.service", "Firefox", entry), group("app:app-firefox-2.scope", "Firefox", entry));
        same(group("app:app-x-1.scope", "x", None), group("app:app-x-2.scope", "x", None));
        same(group("unit:0:getty@tty1.service", "getty@tty1", None), group("unit:0:getty@tty2.service", "getty@tty2", None));
        assert_eq!(identity(&group("name:0:bash", "bash", None)), ("name:0:bash".into(), "bash"));
    }

    #[test]
    fn network_is_unknown_until_measured_and_split_by_connection() {
        let mut h = empty();
        let mut s = sample(10, "A", 0);
        let figures = |h: &History| h.apps.values().map(|a| (a.network, a.metered)).collect::<Vec<_>>();
        h.add(&s, none);
        assert_eq!(figures(&h), [(None, None)]);
        s.procs[0].net_bytes = Some(100);
        h.add(&s, none);
        assert_eq!(figures(&h), [(Some(100), None)], "nobody tells whether it is metered");
        for (metered, all, part) in [(false, 200, 0), (true, 300, 100)] {
            s.metered = Some(metered);
            h.add(&s, none);
            assert_eq!(figures(&h), [(Some(all), Some(part))]);
        }
        s.procs[0].net_bytes = None;
        h.add(&s, none);
        assert_eq!(figures(&reopened(&h, "boot")), [(Some(300), Some(100))]);
    }

    #[test]
    fn garbage_starts_a_new_history_and_a_long_one_is_cut() {
        for text in ["", "garbage", "[]", r#"{"since":"x","apps":[7,{"key":"a"}],"counted":3}"#] {
            let h = History::parse(text, "boot".into());
            assert!(h.since == 0 && h.apps.is_empty() && h.counted.is_empty(), "{text}");
        }
        let mut h = empty();
        h.add(&snapshot(vec![]), none);
        let many = (0..MOST as i32 + 5).map(|i| sample(i + 10, &format!("app {i}"), i as u64 + 1).procs.remove(0));
        h.add(&snapshot(many.collect()), none);
        assert!(h.apps.len() == MOST && !h.apps.contains_key("app 4") && h.apps.contains_key("app 5"));
    }
}
