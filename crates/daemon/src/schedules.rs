//! Scheduled checks: a question the device asks one of its own agents now and
//! then ("check disks, failed services and updates"), in a read-only chat, so
//! it can only look. The agent ends with a status line; a problem notifies
//! the account's browsers and shows in the device's health ("Needs attention").
//! Set up by an admin (`schedule.*` RPCs); kept in `schedules.json`.

use std::path::Path;

use serde::{Deserialize, Serialize};
use serde_json::Value;

const FILE: &str = "schedules.json";
const MAX: usize = 20;

/// Added to every check's question, so its answer can be read without a person.
pub const STATUS_ASK: &str = "\n\nThis is a scheduled check: look, but don't change anything. End your reply with one line on its own: `STATUS: OK` if everything looks fine, or `STATUS: PROBLEM: <what needs attention, in one line>`.";

/// One finished run of a check.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Run {
    pub at: u64,
    pub result: String,
    pub summary: String,
    #[serde(default)]
    pub session: String,
}

/// Runs kept per check.
const HISTORY: usize = 20;

fn yes() -> bool {
    true
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Schedule {
    pub id: String,
    pub name: String,
    pub prompt: String,
    /// Agent id; empty: the device's first agent that's signed in.
    #[serde(default)]
    pub agent: String,
    /// Daily at this local time, `HH:MM`.
    #[serde(default)]
    pub at: Option<String>,
    /// Or every this many hours.
    #[serde(default)]
    pub every_hours: Option<u32>,
    /// Notify only when it finds a problem (else after every run).
    #[serde(default = "yes")]
    pub only_problems: bool,
    #[serde(default = "yes")]
    pub enabled: bool,
    /// Unix seconds: when it was added (nothing runs for times before that).
    #[serde(default)]
    pub created: u64,
    #[serde(default)]
    pub last_run: Option<u64>,
    /// The last runs, newest first.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub history: Vec<Run>,
    /// `ok`, `problem`, `unclear` or `failed`.
    #[serde(default)]
    pub last_result: Option<String>,
    #[serde(default)]
    pub last_summary: Option<String>,
    #[serde(default)]
    pub last_session: Option<String>,
}

/// The saved checks. An error means the file is there but can't be read, so it mustn't be overwritten.
pub fn load_checked(dir: &Path) -> Result<Vec<Schedule>, String> {
    match std::fs::read(dir.join(FILE)) {
        Ok(b) => serde_json::from_slice(&b).map_err(|e| format!("This device's scheduled checks file ({}) is damaged: {e}. Fix or delete it on the device.", dir.join(FILE).display())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(vec![]),
        Err(e) => Err(format!("The device couldn't read its scheduled checks: {e}")),
    }
}

pub fn load(dir: &Path) -> Vec<Schedule> {
    load_checked(dir).unwrap_or_default()
}

pub fn save(dir: &Path, all: &[Schedule]) -> Result<(), String> {
    let b = serde_json::to_vec_pretty(all).map_err(|e| e.to_string())?;
    // Written whole or not at all, and readable only by the device's user.
    crate::config::Paths::new(dir.to_owned()).write_secret(FILE, &b).map_err(|e| format!("The device couldn't save its scheduled checks: {e}"))
}

fn hhmm(at: &str) -> Option<(u64, u64)> {
    let (h, m) = at.split_once(':')?;
    let (h, m) = (h.parse::<u64>().ok()?, m.parse::<u64>().ok()?);
    (h < 24 && m < 60).then_some((h, m))
}

/// Seconds east of UTC here (0 where it can't be read).
pub fn local_offset() -> i64 {
    #[cfg(unix)]
    {
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs()) as libc::time_t;
        // SAFETY: localtime_r only writes into `tm`.
        let mut tm: libc::tm = unsafe { std::mem::zeroed() };
        if unsafe { !libc::localtime_r(&now, &mut tm).is_null() } {
            return tm.tm_gmtoff;
        }
    }
    #[cfg(windows)]
    {
        use std::sync::Mutex;
        static CACHE: Mutex<Option<(std::time::Instant, i64)>> = Mutex::new(None);
        let mut c = CACHE.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((at, offset)) = *c
            && at.elapsed() < std::time::Duration::from_secs(3600)
        {
            return offset;
        }
        let out = std::process::Command::new("powershell").args(["-NoProfile", "-NonInteractive", "-Command", "[int][TimeZoneInfo]::Local.GetUtcOffset([DateTime]::Now).TotalSeconds"]).output();
        if let Some(offset) = out.ok().and_then(|o| String::from_utf8_lossy(&o.stdout).trim().parse::<i64>().ok()) {
            *c = Some((std::time::Instant::now(), offset));
            return offset;
        }
    }
    0
}

#[cfg(test)]
/// Whether `s` should run at `now` (Unix seconds), with the clock `offset` seconds east of UTC.
pub fn due(s: &Schedule, now: u64, offset: i64) -> bool {
    due_since(s, now, offset).is_some()
}

/// If `s` should run now: since when (the time it was meant to run). A daily
/// check the device slept or was off through is still due when it's back.
pub fn due_since(s: &Schedule, now: u64, offset: i64) -> Option<u64> {
    if !s.enabled {
        return None;
    }
    let since = s.last_run.unwrap_or(0).max(s.created);
    if let Some((h, m)) = s.at.as_deref().and_then(hhmm) {
        let local = now as i64 + offset;
        let mut slot = local - local.rem_euclid(86_400) + (h * 3600 + m * 60) as i64 - offset;
        if slot > now as i64 {
            slot -= 86_400; // today's time hasn't come: the last one was yesterday's
        }
        return (slot >= 0 && (since as i64) < slot).then_some(slot as u64);
    }
    match s.every_hours {
        Some(n) if n > 0 => Some(since + u64::from(n) * 3600).filter(|at| now >= *at),
        _ => None,
    }
}

/// What the agent said, as a result and a one-line summary.
pub fn result_of(text: &str) -> (&'static str, String) {
    // It's asked for as the last line, so only one of the last two lines counts: a
    // "STATUS: OK" quoted earlier in the reply can't decide the result.
    let line = text.lines().map(str::trim).filter(|l| !l.is_empty()).rev().take(2).find(|l| l.to_ascii_uppercase().trim_start_matches(['*', '`', '_']).starts_with("STATUS:"));
    let Some(line) = line else { return ("unclear", "The check finished without saying whether everything is fine.".into()) };
    let rest = line.trim_matches(['*', '`', '_']).split_once(':').map_or("", |x| x.1).trim().trim_matches(['*', '`', '_']).trim();
    let up = rest.to_ascii_uppercase();
    if up.starts_with("OK") {
        ("ok", "Everything looks fine.".into())
    } else if up.starts_with("PROBLEM") {
        let what = rest[7..].trim_start_matches([':', ' ', '-']).trim();
        ("problem", if what.is_empty() { "Something needs attention.".into() } else { what.chars().take(200).collect() })
    } else {
        ("unclear", rest.chars().take(200).collect())
    }
}

/// A new or changed check, from an admin's browser.
pub fn upsert(dir: &Path, v: &Value, now: u64) -> Result<Schedule, String> {
    let mut s: Schedule = serde_json::from_value(v.clone()).map_err(|e| format!("That isn't a scheduled check: {e}"))?;
    s.name = s.name.trim().chars().take(80).collect();
    s.prompt = s.prompt.trim().chars().take(4000).collect();
    if s.name.is_empty() || s.prompt.is_empty() {
        return Err("A check needs a name and something to check.".into());
    }
    match (&s.at, s.every_hours) {
        (Some(a), _) if hhmm(a).is_none() => return Err("The time must look like 08:30.".into()),
        (None, None) | (None, Some(0)) => return Err("Say when it runs: a time each day, or every few hours.".into()),
        (None, Some(n)) if n > 24 * 7 => return Err("Every few hours means at most once a week (168 hours).".into()),
        _ => {}
    }
    let mut all = load_checked(dir)?;
    match all.iter_mut().find(|x| x.id == s.id && !s.id.is_empty()) {
        Some(old) => {
            // Keep what the device knows about its runs.
            s.created = old.created;
            s.last_run = old.last_run;
            s.last_result = old.last_result.clone();
            s.last_summary = old.last_summary.clone();
            s.last_session = old.last_session.clone();
            s.history = old.history.clone();
            *old = s.clone();
        }
        None => {
            if all.len() >= MAX {
                return Err(format!("A device keeps at most {MAX} scheduled checks."));
            }
            s.id = hex::encode(volery_core::new_id().map_err(|e| e.to_string())?);
            s.created = now;
            s.last_run = None;
            s.last_result = None;
            s.last_summary = None;
            s.last_session = None;
            s.history = vec![];
            all.push(s.clone());
        }
    }
    save(dir, &all)?;
    Ok(s)
}

pub fn remove(dir: &Path, id: &str) -> Result<(), String> {
    let mut all = load_checked(dir)?;
    all.retain(|s| s.id != id);
    save(dir, &all)
}

/// Records a run's outcome.
pub fn finished(dir: &Path, id: &str, at: u64, result: &str, summary: &str, session: &str) {
    let mut all = load(dir);
    if let Some(s) = all.iter_mut().find(|s| s.id == id) {
        s.last_run = Some(at);
        s.last_result = Some(result.into());
        s.last_summary = Some(summary.into());
        s.last_session = Some(session.into());
        s.history.insert(0, Run { at, result: result.into(), summary: summary.into(), session: session.into() });
        s.history.truncate(HISTORY);
        let _ = save(dir, &all);
    }
}

/// Marks a run as started (so a slow run isn't started twice).
pub fn started(dir: &Path, id: &str, at: u64) {
    let mut all = load(dir);
    if let Some(s) = all.iter_mut().find(|s| s.id == id) {
        s.last_run = Some(at);
        let _ = save(dir, &all);
    }
}

/// Checks whose last run found something, for the device's health.
pub fn problems(dir: &Path) -> Vec<volery_protocol::payload::CheckProblem> {
    load(dir)
        .into_iter()
        .filter(|s| s.enabled && matches!(s.last_result.as_deref(), Some("problem" | "unclear" | "failed")))
        .map(|s| volery_protocol::payload::CheckProblem {
            name: s.name,
            summary: s.last_summary.unwrap_or_default(),
            session: s.last_session.unwrap_or_default(),
            at: s.last_run.unwrap_or(0),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn check() -> Schedule {
        Schedule {
            id: "a".into(),
            name: "Daily".into(),
            prompt: "Check".into(),
            agent: String::new(),
            at: Some("08:30".into()),
            every_hours: None,
            only_problems: true,
            enabled: true,
            created: 0,
            last_run: None,
            last_result: None,
            last_summary: None,
            last_session: None,
            history: vec![],
        }
    }

    #[test]
    fn runs_once_a_day_at_its_local_time() {
        let day = 20_000 * 86_400; // some UTC midnight
        let s = Schedule { created: day, ..check() };
        // UTC: not before 08:30, then once.
        assert!(!due(&s, day + 8 * 3600, 0));
        assert!(due(&s, day + 8 * 3600 + 1800, 0));
        let ran = Schedule { last_run: Some(day + 8 * 3600 + 1800), ..s.clone() };
        assert!(!due(&ran, day + 20 * 3600, 0));
        assert!(due(&ran, day + 86_400 + 9 * 3600, 0), "the next day");
        // Eleven hours east of UTC: 08:30 there is 21:30 UTC the day before.
        assert!(due(&s, day + 86_400 - 2 * 3600, 11 * 3600));
        assert!(!due(&Schedule { enabled: false, ..s }, day + 9 * 3600, 0));
    }

    #[test]
    fn runs_every_few_hours_from_when_it_was_added() {
        let s = Schedule { at: None, every_hours: Some(6), created: 1000, ..check() };
        assert!(!due(&s, 1000 + 5 * 3600, 0));
        assert!(due(&s, 1000 + 6 * 3600, 0));
        let ran = Schedule { last_run: Some(1000 + 6 * 3600), ..s };
        assert!(!due(&ran, 1000 + 7 * 3600, 0));
    }

    #[test]
    fn a_missed_time_runs_when_the_device_is_back() {
        let day = 20_000 * 86_400;
        let s = Schedule { at: Some("23:30".into()), created: day, last_run: Some(day + 23 * 3600 + 1800), ..check() };
        // Off from before 23:30 until 01:00 the day after: the missed run is still due.
        assert_eq!(due_since(&s, day + 2 * 86_400 + 3600, 0), Some(day + 86_400 + 23 * 3600 + 1800));
        // And not before there has been a 23:30 since the check was added.
        assert!(!due(&Schedule { last_run: None, ..s }, day + 3600, 0));
    }

    #[test]
    fn a_damaged_file_is_not_overwritten() {
        let dir = std::env::temp_dir().join(format!("volery-sched-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(FILE), b"not json").unwrap();
        let r = upsert(&dir, &serde_json::json!({"id":"","name":"x","prompt":"y","every_hours":1}), 1);
        let kept = std::fs::read(dir.join(FILE)).unwrap();
        std::fs::remove_dir_all(&dir).ok();
        assert!(r.is_err());
        assert_eq!(kept, b"not json");
    }

    #[test]
    fn reads_the_status_line() {
        assert_eq!(result_of("Disks fine.\nSTATUS: OK").0, "ok");
        assert_eq!(result_of("STATUS: OK\nthe agent then kept talking\nand talking\nuntil the end").0, "unclear");
        assert_eq!(result_of("Root is 96% full.\n**STATUS: PROBLEM: / is 96% full**"), ("problem", "/ is 96% full".into()));
        assert_eq!(result_of("`STATUS: PROBLEM - nginx failed`").1, "nginx failed");
        assert_eq!(result_of("All good I think").0, "unclear");
    }
}
