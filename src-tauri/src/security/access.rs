//! Access by password on this computer: whether it is on, and who guessed wrong too often.

use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;
use std::sync::{Mutex, RwLock};
use std::time::{Duration, Instant};

use super::password::Verifier;
use crate::error::AppResult;
use crate::server::credentials::vault;
use crate::utils::sync;

/// Wrong passwords one computer may send within [`PER_PEER_WINDOW`].
pub const PER_PEER: usize = 5;
const PER_PEER_WINDOW: Duration = Duration::from_secs(15 * 60);
/// Wrong passwords everyone together may send within [`TOTAL_WINDOW`]: someone who keeps
/// changing the ID or the address gets no further than this.
const TOTAL: usize = 20;
const TOTAL_WINDOW: Duration = Duration::from_secs(60 * 60);

/// Wrong passwords lately. Kept in memory: only a person here can restart the program.
#[derive(Default)]
struct WrongPasswords {
    by_peer: HashMap<String, VecDeque<Instant>>,
    all: VecDeque<Instant>,
}

impl WrongPasswords {
    /// How many more wrong passwords `peer` may send now.
    fn left(&mut self, peer: &str, now: Instant) -> usize {
        let within = |window: Duration| move |t: &Instant| now.saturating_duration_since(*t) < window;
        self.all.retain(within(TOTAL_WINDOW));
        self.by_peer.retain(|_, times| {
            times.retain(within(PER_PEER_WINDOW));
            !times.is_empty()
        });
        let by_peer = self.by_peer.get(peer).map_or(0, VecDeque::len);
        PER_PEER.saturating_sub(by_peer).min(TOTAL.saturating_sub(self.all.len()))
    }

    fn add(&mut self, peer: &str, now: Instant) {
        self.by_peer.entry(peer.to_string()).or_default().push_back(now);
        self.all.push_back(now);
    }
}

/// Managed state: the password kept for this computer, if one is set.
pub struct PasswordAccess {
    path: PathBuf,
    verifier: RwLock<Option<Verifier>>,
    wrong: Mutex<WrongPasswords>,
}

impl PasswordAccess {
    /// Reads what is kept at `path`. If it cannot be read, access by password is off.
    pub fn load(path: PathBuf) -> Self {
        let verifier = match vault::load(&path).and_then(|kept| kept.map(|k| Verifier::from_json(&k)).transpose()) {
            Ok(verifier) => verifier,
            Err(e) => {
                tracing::error!("the access password cannot be read, access by password is off: {e}");
                None
            }
        };
        Self { path, verifier: RwLock::new(verifier), wrong: Mutex::default() }
    }

    pub fn is_on(&self) -> bool {
        sync::read(&self.verifier).is_ok_and(|v| v.is_some())
    }

    /// Sets or replaces the password. Slow on purpose (Argon2id): not for the main thread.
    pub fn set(&self, password: &str) -> AppResult<()> {
        let verifier = Verifier::new(password)?;
        let mut current = sync::write(&self.verifier)?;
        vault::store(&self.path, &serde_json::to_vec(&verifier)?)?;
        *current = Some(verifier);
        Ok(())
    }

    pub fn turn_off(&self) -> AppResult<()> {
        let mut current = sync::write(&self.verifier)?;
        vault::remove(&self.path)?;
        *current = None;
        Ok(())
    }

    /// The password to check `peer` against; `None` when access by password is off or
    /// this peer has guessed too often (its request then waits for a person, as usual).
    pub fn for_peer(&self, peer: &str) -> Option<Verifier> {
        let verifier = sync::read(&self.verifier).ok()?.clone()?;
        if self.attempts_left(peer) == 0 {
            tracing::warn!("too many wrong passwords lately: no access by password for this request");
            return None;
        }
        Some(verifier)
    }

    pub fn attempts_left(&self, peer: &str) -> usize {
        sync::lock(&self.wrong).map_or(0, |mut w| w.left(peer, Instant::now()))
    }

    /// Counts a wrong password and returns how many more are allowed.
    pub fn wrong(&self, peer: &str) -> usize {
        let Ok(mut wrong) = sync::lock(&self.wrong) else { return 0 };
        let now = Instant::now();
        wrong.add(peer, now);
        wrong.left(peer, now)
    }

    /// The right password: earlier slips of this peer are forgotten.
    pub fn right(&self, peer: &str) {
        if let Ok(mut wrong) = sync::lock(&self.wrong) {
            wrong.by_peer.remove(peer);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_peer_gets_five_wrong_passwords() {
        let mut wrong = WrongPasswords::default();
        let now = Instant::now();
        for left in (0..PER_PEER).rev() {
            wrong.add("a", now);
            assert_eq!(wrong.left("a", now), left);
        }
        assert_eq!(wrong.left("b", now), PER_PEER);
        assert_eq!(wrong.left("a", now + PER_PEER_WINDOW), PER_PEER);
    }

    #[test]
    fn changing_the_address_does_not_help_for_long() {
        let mut wrong = WrongPasswords::default();
        let now = Instant::now();
        for i in 0..TOTAL {
            assert!(wrong.left(&format!("peer {i}"), now) > 0);
            wrong.add(&format!("peer {i}"), now);
        }
        assert_eq!(wrong.left("someone new", now), 0);
        assert_eq!(wrong.left("someone new", now + TOTAL_WINDOW), PER_PEER);
    }

    #[cfg(not(target_os = "macos"))]
    #[test]
    fn the_password_survives_a_restart_and_can_be_turned_off() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("access-password.dat");
        let access = PasswordAccess::load(path.clone());
        assert!(!access.is_on() && access.for_peer("a").is_none());
        assert!(access.set("short").is_err());
        access.set("long enough").unwrap();
        let kept = std::fs::read(&path).unwrap();
        assert!(!kept.windows(11).any(|w| w == b"long enough"));
        #[cfg(windows)]
        assert!(!kept.windows(4).any(|w| w == b"salt"));

        let again = PasswordAccess::load(path.clone());
        assert_eq!(again.for_peer("a"), access.for_peer("a"));
        assert!(again.is_on());
        for _ in 0..PER_PEER {
            again.wrong("a");
        }
        assert!(again.for_peer("a").is_none() && again.for_peer("b").is_some());
        again.right("a");
        assert!(again.for_peer("a").is_some());

        again.turn_off().unwrap();
        assert!(!again.is_on() && !path.exists());
        assert!(!PasswordAccess::load(path).is_on());
    }

    #[cfg(not(target_os = "macos"))]
    #[test]
    fn a_damaged_file_turns_it_off() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("access-password.dat");
        std::fs::write(&path, b"damaged").unwrap();
        assert!(!PasswordAccess::load(path).is_on());
    }
}
