use super::*;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

/// Accepts one password; records how many attempts reached it.
struct FakeAuthenticator {
    password: &'static str,
    available: Result<(), String>,
    attempts: AtomicUsize,
    panic: bool,
    seen: Mutex<Vec<usize>>,
}

impl FakeAuthenticator {
    fn new(password: &'static str) -> Self {
        Self {
            password,
            available: Ok(()),
            attempts: AtomicUsize::new(0),
            panic: false,
            seen: Mutex::new(Vec::new()),
        }
    }
}

impl Authenticator for FakeAuthenticator {
    fn availability(&self) -> Result<(), String> {
        self.available.clone()
    }

    fn authenticate(&self, user: &str, secret: &SessionSecret) -> AuthOutcome {
        assert_eq!(user, "tester");
        self.attempts.fetch_add(1, Ordering::SeqCst);
        self.seen.lock().unwrap().push(secret.as_bytes().len());
        if self.panic {
            panic!("authenticator crashed");
        }
        if secret.as_bytes() == self.password.as_bytes() {
            AuthOutcome::Success
        } else {
            AuthOutcome::Failure
        }
    }
}

fn authority(authenticator: FakeAuthenticator) -> (SessionLockAuthority, Arc<FakeAuthenticator>) {
    let authenticator = Arc::new(authenticator);
    let user = LockUser {
        name: "tester".into(),
        real_name: "Test User".into(),
        avatar: None,
    };
    (
        SessionLockAuthority::new(authenticator.clone(), user),
        authenticator,
    )
}

fn locked(authenticator: FakeAuthenticator) -> (SessionLockAuthority, Arc<FakeAuthenticator>) {
    let (mut authority, authenticator) = authority(authenticator);
    assert_eq!(authority.request_lock(true), Ok(LockRequest::Engage));
    assert_eq!(authority.phase(), LockPhase::Locking);
    authority.compositor_locked();
    assert_eq!(authority.phase(), LockPhase::Locked);
    (authority, authenticator)
}

fn submit(authority: &mut SessionLockAuthority, password: &str, now: Instant) -> SubmitResult {
    if let Some(typed) = authority.typed_mut() {
        typed.wipe();
        typed.push_str(password, 64);
    }
    authority.submit(now, || {})
}

/// Submit and wait for the worker, as the shell does across loop turns.
fn attempt(
    authority: &mut SessionLockAuthority,
    password: &str,
    now: Instant,
) -> Option<Resolution> {
    match submit(authority, password, now) {
        SubmitResult::Started => {}
        other => panic!("attempt was not started: {other:?}"),
    }
    assert_eq!(authority.phase(), LockPhase::Authenticating);
    for _ in 0..500 {
        if let Some(resolution) = authority.poll(now) {
            return Some(resolution);
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    None
}

#[test]
fn lock_wrong_password_backoff_then_correct_password_unlocks() {
    let (mut authority, authenticator) = locked(FakeAuthenticator::new("correct horse"));
    let start = Instant::now();

    for failure in 1..=FREE_ATTEMPTS {
        assert_eq!(
            attempt(&mut authority, "nope", start),
            Some(Resolution::StayLocked)
        );
        assert_eq!(authority.phase(), LockPhase::Locked);
        assert_eq!(authority.failures(), failure);
        assert_eq!(authority.last_error(), Some(LockError::WrongPassword));
        assert_eq!(authority.retry_after(start), Duration::ZERO);
    }

    assert_eq!(
        attempt(&mut authority, "still wrong", start),
        Some(Resolution::StayLocked)
    );
    assert_eq!(authority.retry_after(start), Duration::from_secs(1));
    assert_eq!(
        authority.next_deadline(start),
        Some(start + Duration::from_secs(1))
    );

    let attempts_before = authenticator.attempts.load(Ordering::SeqCst);
    assert_eq!(
        submit(&mut authority, "correct horse", start),
        SubmitResult::Rejected(LockError::Backoff)
    );
    assert_eq!(
        authority.typed().char_count(),
        13,
        "text typed during a backoff can still be submitted after it"
    );
    assert_eq!(authority.phase(), LockPhase::Locked);
    assert_eq!(
        authenticator.attempts.load(Ordering::SeqCst),
        attempts_before,
        "a secret sent during backoff never reaches the authenticator"
    );

    let later = start + Duration::from_secs(1);
    assert_eq!(
        attempt(&mut authority, "correct horse", later),
        Some(Resolution::Unlock)
    );
    assert_eq!(authority.phase(), LockPhase::Unlocked);
    assert_eq!(authority.failures(), 0);
    assert_eq!(authority.last_error(), None);
}

#[test]
fn backoff_grows_and_is_capped() {
    assert_eq!(backoff_after(0), Duration::ZERO);
    assert_eq!(backoff_after(FREE_ATTEMPTS), Duration::ZERO);
    assert_eq!(backoff_after(FREE_ATTEMPTS + 1), Duration::from_secs(1));
    assert_eq!(backoff_after(FREE_ATTEMPTS + 2), Duration::from_secs(2));
    assert_eq!(backoff_after(FREE_ATTEMPTS + 3), Duration::from_secs(4));
    assert_eq!(backoff_after(FREE_ATTEMPTS + 10), MAX_BACKOFF);
    assert_eq!(backoff_after(u32::MAX), MAX_BACKOFF);
}

#[test]
fn a_crashed_lock_ui_keeps_the_session_locked() {
    let (mut authority, _) = locked(FakeAuthenticator::new("pw"));
    authority.set_ui_failed(true);
    assert_eq!(authority.phase(), LockPhase::Locked);
    let state = authority.state_payload(true, Instant::now());
    assert_eq!(state["phase"], "locked");
    assert_eq!(state["fallback"], true);

    // The core fallback still authenticates.
    assert_eq!(
        submit(&mut authority, "pw", Instant::now()),
        SubmitResult::Started
    );
    assert!(authority.typed().is_empty());
    let now = Instant::now();
    let mut resolution = None;
    for _ in 0..500 {
        resolution = authority.poll(now);
        if resolution.is_some() {
            break;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    assert_eq!(resolution, Some(Resolution::Unlock));
}

#[test]
fn a_crashed_authenticator_keeps_the_session_locked() {
    let mut authenticator = FakeAuthenticator::new("pw");
    authenticator.panic = true;
    let (mut authority, _) = locked(authenticator);
    assert_eq!(
        attempt(&mut authority, "pw", Instant::now()),
        Some(Resolution::StayLocked)
    );
    assert_eq!(authority.phase(), LockPhase::Locked);
    assert_eq!(authority.last_error(), Some(LockError::AuthenticationError));
}

#[test]
fn an_unanswered_authentication_times_out_locked() {
    let (mut authority, _) = locked(FakeAuthenticator::new("pw"));
    let start = Instant::now();
    let (_sender, outcome) = mpsc::channel();
    authority.pending = Some(PendingAuthentication {
        outcome,
        started: start,
    });
    authority.phase = LockPhase::Authenticating;
    assert_eq!(authority.poll(start + Duration::from_secs(1)), None);
    assert_eq!(
        authority.poll(start + AUTHENTICATION_TIMEOUT),
        Some(Resolution::StayLocked)
    );
    assert_eq!(authority.phase(), LockPhase::Locked);
    assert_eq!(authority.last_error(), Some(LockError::AuthenticationError));
}

#[test]
fn lock_is_refused_when_unlocking_would_be_impossible() {
    let mut authenticator = FakeAuthenticator::new("pw");
    authenticator.available = Err("no PAM".into());
    let (mut authority, _) = authority(authenticator);
    assert_eq!(authority.request_lock(true), Err("no PAM".into()));
    assert_eq!(authority.phase(), LockPhase::Unlocked);
    assert_eq!(authority.last_error(), Some(LockError::Unavailable));

    let (mut authority, _) = authority_with_protocol_missing();
    assert!(authority.request_lock(false).is_err());
    assert_eq!(authority.phase(), LockPhase::Unlocked);
}

fn authority_with_protocol_missing() -> (SessionLockAuthority, Arc<FakeAuthenticator>) {
    authority(FakeAuthenticator::new("pw"))
}

#[test]
fn secrets_are_ignored_unless_the_lock_is_held() {
    let (mut authority, authenticator) = authority(FakeAuthenticator::new("pw"));
    assert_eq!(
        submit(&mut authority, "pw", Instant::now()),
        SubmitResult::Ignored
    );
    authority.request_lock(true).unwrap();
    assert_eq!(
        submit(&mut authority, "pw", Instant::now()),
        SubmitResult::Ignored,
        "a secret before the compositor confirms the lock is ignored"
    );
    assert_eq!(authenticator.attempts.load(Ordering::SeqCst), 0);
}

#[test]
fn one_attempt_at_a_time() {
    let (mut authority, _) = locked(FakeAuthenticator::new("pw"));
    let (_sender, outcome) = mpsc::channel();
    authority.pending = Some(PendingAuthentication {
        outcome,
        started: Instant::now(),
    });
    authority.phase = LockPhase::Authenticating;
    assert_eq!(
        submit(&mut authority, "pw", Instant::now()),
        SubmitResult::Ignored
    );
}

#[test]
fn the_compositor_ending_the_lock_resets_to_unlocked() {
    let (mut authority, _) = locked(FakeAuthenticator::new("pw"));
    authority.compositor_finished();
    assert_eq!(authority.phase(), LockPhase::Unlocked);
    assert_eq!(authority.last_error(), Some(LockError::CompositorEnded));
}

#[test]
fn state_never_contains_the_secret() {
    let (mut authority, _) = locked(FakeAuthenticator::new("hunter2"));
    authority.typed_mut().unwrap().push_str("hunter2", 64);
    let state = authority.state_payload(true, Instant::now()).to_string();
    assert!(!state.contains("hunter2"));
    assert!(state.contains("\"user\""));
}

/// Drives the real PAM library through `dlopen` and the conversation with a
/// user that does not exist, so no real account is ever checked. Skipped
/// where PAM is unavailable.
#[test]
fn pam_rejects_an_unknown_user_through_the_real_library() {
    let pam = PamAuthenticator;
    if let Err(reason) = pam.availability() {
        eprintln!("skipping: {reason}");
        return;
    }
    let outcome = pam.authenticate(
        "mesh-session-lock-test-no-such-user",
        &SessionSecret::new("not a password"),
    );
    assert!(
        matches!(outcome, AuthOutcome::Failure | AuthOutcome::Error(_)),
        "{outcome:?}"
    );
}

#[test]
fn a_lock_without_a_known_user_is_refused_until_the_user_resolves() {
    let mut authority = SessionLockAuthority::new(
        Arc::new(FakeAuthenticator::new("pw")),
        LockUser::default(),
    );
    authority.lookup_user = LockUser::default;
    assert!(authority.request_lock(true).is_err());
    assert_eq!(authority.phase(), LockPhase::Unlocked);
    assert_eq!(authority.last_error(), Some(LockError::Unavailable));
    assert_eq!(
        authority.state_payload(true, Instant::now())["available"],
        false
    );

    authority.lookup_user = || LockUser {
        name: "tester".into(),
        ..LockUser::default()
    };
    assert_eq!(authority.request_lock(true), Ok(LockRequest::Engage));
    authority.compositor_locked();
    let now = Instant::now();
    assert_eq!(
        attempt(&mut authority, "wrong", now),
        Some(Resolution::StayLocked)
    );
    assert_eq!(attempt(&mut authority, "pw", now), Some(Resolution::Unlock));
}

#[test]
fn pam_refuses_an_empty_user_without_a_conversation() {
    assert!(matches!(
        PamAuthenticator.authenticate("", &SessionSecret::new("secret")),
        AuthOutcome::Error(_)
    ));
}
