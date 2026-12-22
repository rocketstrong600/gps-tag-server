//! Slowing down guesses at a PIN or the Gamemaster's password.
//!
//! The counts live in memory, so a restart forgets them. Each account counts
//! guesses made with the player's name apart from ones made with their phone
//! number: rivals see names on the scoreboard, so somebody guessing by name
//! can't keep the player from signing in with their number.
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use argon2::{
    password_hash::{phc::PasswordHash, PasswordHasher, PasswordVerifier},
    Argon2,
};
use leptos::prelude::ServerFnError;
use sha2::{Digest, Sha256};
use tokio::sync::Semaphore;

/// What a guess is aimed at.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Door {
    /// A player's account, named in the sign-in form.
    PlayerByName(i64),
    /// A player's account, by its phone number.
    PlayerByPhone(i64),
    Gamemaster,
}

impl Door {
    /// The longest wait between guesses. Five minutes makes a 4-digit PIN
    /// take weeks. The Gamemaster's password is far longer than that, and
    /// must never be out of their reach for long.
    fn longest_wait(self) -> Duration {
        match self {
            Self::PlayerByName(_) | Self::PlayerByPhone(_) => Duration::from_secs(300),
            Self::Gamemaster => Duration::from_secs(10),
        }
    }
}

/// Wrong guesses in a row before the next one has to wait.
const FREE_GUESSES: u32 = 5;
/// The first wait. It doubles with each wrong guess after that.
const FIRST_WAIT: Duration = Duration::from_secs(5);
/// How long after the last wrong guess it's forgotten.
const FORGET_AFTER: Duration = Duration::from_secs(60 * 60);
/// PIN hashes worked out at once: each takes a core and some 19 MB.
const HASHES_AT_ONCE: usize = 4;

struct Guesses {
    wrong: u32,
    last: Instant,
}

/// Counts wrong guesses. Cheap to clone.
#[derive(Clone)]
pub struct Logins {
    guesses: Arc<Mutex<HashMap<Door, Guesses>>>,
    hashing: Arc<Semaphore>,
}

impl Default for Logins {
    fn default() -> Self {
        Self {
            guesses: Arc::default(),
            hashing: Arc::new(Semaphore::new(HASHES_AT_ONCE)),
        }
    }
}

impl std::fmt::Debug for Logins {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Logins")
    }
}

impl Logins {
    /// Let another guess at `door` through, or say how long to wait. It counts
    /// as wrong until [`Self::opened`], so guesses sent together all count.
    pub fn knock(&self, door: Door) -> Result<(), ServerFnError> {
        self.knock_at(door, Instant::now())
            .map_err(|wait| ServerFnError::new(format!("Too many wrong tries. Try again in {}.", in_words(wait))))
    }

    fn knock_at(&self, door: Door, now: Instant) -> Result<(), Duration> {
        let mut guesses = self.guesses.lock().unwrap();
        guesses.retain(|_, g| now.duration_since(g.last) < FORGET_AFTER);
        let entry = guesses.entry(door).or_insert(Guesses { wrong: 0, last: now });
        if entry.wrong >= FREE_GUESSES {
            let doublings = (entry.wrong - FREE_GUESSES).min(16);
            let wait = (FIRST_WAIT * 2u32.pow(doublings)).min(door.longest_wait());
            let waited = now.duration_since(entry.last);
            if waited < wait {
                return Err(wait - waited);
            }
        }
        entry.wrong += 1;
        entry.last = now;
        Ok(())
    }

    /// The guess was right.
    pub fn opened(&self, door: Door) {
        self.guesses.lock().unwrap().remove(&door);
    }

    /// Hash a new PIN for storage.
    pub async fn hash_pin(&self, pin: String) -> Result<String, ServerFnError> {
        self.work(move || Argon2::default().hash_password(pin.as_bytes()).map(|h| h.to_string()))
            .await?
            .map_err(|e| ServerFnError::new(format!("Password hashing failed: {e}")))
    }

    /// Whether `pin` is the one behind `stored`.
    pub async fn check_pin(&self, pin: String, stored: String) -> Result<bool, ServerFnError> {
        self.work(move || {
            PasswordHash::new(&stored)
                .is_ok_and(|h| Argon2::default().verify_password(pin.as_bytes(), &h).is_ok())
        })
        .await
    }

    /// Run a hash off the async threads, a few at a time.
    async fn work<T: Send + 'static>(&self, job: impl FnOnce() -> T + Send + 'static) -> Result<T, ServerFnError> {
        let _turn = self.hashing.acquire().await.expect("the semaphore is never closed");
        tokio::task::spawn_blocking(job)
            .await
            .map_err(|e| ServerFnError::new(format!("Password hashing task failed: {e}")))
    }
}

/// Compare two secrets without the time taken saying how much of them matched.
pub fn same_secret(a: &str, b: &str) -> bool {
    Sha256::digest(a) == Sha256::digest(b)
}

fn in_words(wait: Duration) -> String {
    match wait.as_secs() + 1 {
        1 => "a second".into(),
        secs @ 2..=90 => format!("{secs} seconds"),
        secs => format!("{} minutes", secs.div_ceil(60)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn guesses_slow_down_and_a_right_one_clears_them() {
        let logins = Logins::default();
        let door = Door::PlayerByName(1);
        let mut now = Instant::now();
        for _ in 0..FREE_GUESSES {
            assert_eq!(logins.knock_at(door, now), Ok(()));
        }
        assert_eq!(logins.knock_at(door, now), Err(FIRST_WAIT));
        // Waiting it out buys one guess, and the next wait is twice as long.
        now += FIRST_WAIT;
        assert_eq!(logins.knock_at(door, now), Ok(()));
        assert_eq!(logins.knock_at(door, now), Err(FIRST_WAIT * 2));

        // Their phone number still works, and so does everyone else's name.
        assert_eq!(logins.knock_at(Door::PlayerByPhone(1), now), Ok(()));
        assert_eq!(logins.knock_at(Door::PlayerByName(2), now), Ok(()));

        logins.opened(door);
        assert_eq!(logins.knock_at(door, now), Ok(()));
    }

    #[test]
    fn waits_stop_growing_and_old_guesses_are_forgotten() {
        let logins = Logins::default();
        let start = Instant::now();
        for (door, longest) in [(Door::PlayerByName(1), 300), (Door::Gamemaster, 10)] {
            let mut now = start;
            for _ in 0..30 {
                while let Err(wait) = logins.knock_at(door, now) {
                    now += wait;
                }
            }
            assert_eq!(logins.knock_at(door, now), Err(Duration::from_secs(longest)));
            assert_eq!(logins.knock_at(door, now + FORGET_AFTER), Ok(()));
        }
    }

    #[tokio::test]
    async fn a_pin_matches_only_its_own_hash() {
        let logins = Logins::default();
        let stored = logins.hash_pin("4821".into()).await.unwrap();
        assert!(logins.check_pin("4821".into(), stored.clone()).await.unwrap());
        assert!(!logins.check_pin("4822".into(), stored).await.unwrap());
        assert!(!logins.check_pin("4821".into(), "not a hash".into()).await.unwrap());
    }
}
