//! Messages this device has already acted on. Envelopes are signed, but a
//! server could deliver an old one again: a command, or the first message of a
//! chat that has ended. Their ids are kept on disk for as long as an envelope
//! is accepted at all, and anything older is refused outright.

use std::{collections::HashMap, io::Write, path::Path};

use volery_protocol::{
    Id,
    envelope::{Header, Kind},
};

const FILE: &str = "seen.json";
const HOUR: u64 = 3_600_000;
/// How long a message may wait for a device that's off.
const MAX_AGE_MS: u64 = 30 * 24 * HOUR;
/// A command is answered while someone waits for it, so it can't be old. The
/// margin is for clocks that disagree.
const RPC_MAX_AGE_MS: u64 = 12 * HOUR;

#[derive(Default)]
pub struct Seen {
    ids: HashMap<String, u64>,
    path: std::path::PathBuf,
    started_ms: u64,
}

impl Seen {
    pub fn load(dir: &Path, now_ms: u64) -> Self {
        let path = dir.join(FILE);
        let mut ids = HashMap::new();
        let text = std::fs::read_to_string(&path).unwrap_or_default();
        let mut lines = 0usize;
        for l in text.lines() {
            lines += 1;
            if let Some((id, ts)) = l.split_once(' ')
                && let Ok(ts) = ts.parse::<u64>()
                && ts + MAX_AGE_MS >= now_ms
            {
                ids.insert(id.to_owned(), ts);
            }
        }
        if lines > ids.len() + 1000 {
            let kept: String = ids.iter().map(|(id, ts)| format!("{id} {ts}\n")).collect();
            let _ = crate::config::Paths::new(dir.to_owned()).write_secret(FILE, kept.as_bytes());
        }
        Self { ids, path, started_ms: now_ms }
    }

    /// Why this envelope mustn't be acted on, if it mustn't. Call [`Self::note`]
    /// once its signature has been checked and it decrypted.
    pub fn refuse(&self, h: &Header, now_ms: u64) -> Option<&'static str> {
        match h.kind {
            // Keys and replaceable state do no harm twice (policies have their own check).
            Kind::Rekey | Kind::Slot | Kind::RpcReply => None,
            // Keystrokes and the like aren't stored, so there's no honest reason for an old one.
            Kind::Live => (h.ts + HOUR < now_ms || h.ts + 5 * 60_000 < self.started_ms).then_some("too old"),
            Kind::Rpc if h.ts + RPC_MAX_AGE_MS < now_ms => Some("too old"),
            _ if h.ts + MAX_AGE_MS < now_ms => Some("too old"),
            _ => self.ids.contains_key(&hex::encode(h.id)).then_some("already handled"),
        }
    }

    pub fn note(&mut self, h: &Header) {
        if matches!(h.kind, Kind::Rekey | Kind::Slot | Kind::RpcReply | Kind::Live) {
            return;
        }
        let id = hex::encode::<Id>(h.id);
        let mut o = std::fs::OpenOptions::new();
        o.create(true).append(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            o.mode(0o600);
        }
        if let Err(e) = o.open(&self.path).and_then(|mut f| writeln!(f, "{id} {}", h.ts)) {
            tracing::warn!("couldn't note a handled message: {e}");
        }
        self.ids.insert(id, h.ts);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use volery_protocol::envelope::Recipients;

    fn header(kind: Kind, ts: u64) -> Header {
        let mut h = Header::new([7; 16], [1; 16], [2; 16], Recipients::clients(), None, 0, kind);
        h.ts = ts;
        h
    }

    #[test]
    fn refuses_repeats_after_a_restart_and_old_messages() {
        let dir = std::env::temp_dir().join(format!("volery-seen-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let now = 2_000 * 24 * HOUR;
        let h = header(Kind::Rpc, now);
        let mut s = Seen::load(&dir, now);
        let first = s.refuse(&h, now);
        s.note(&h);
        let after_restart = Seen::load(&dir, now + 1000).refuse(&h, now + 1000);
        std::fs::remove_dir_all(&dir).ok();
        assert_eq!(first, None);
        assert_eq!(after_restart, Some("already handled"));
        let empty = Seen::default();
        assert_eq!(empty.refuse(&header(Kind::Rpc, now - 13 * HOUR), now), Some("too old"));
        assert_eq!(empty.refuse(&header(Kind::Record, now - 13 * HOUR), now), None);
        assert_eq!(empty.refuse(&header(Kind::Open, now - 31 * 24 * HOUR), now), Some("too old"));
    }
}
