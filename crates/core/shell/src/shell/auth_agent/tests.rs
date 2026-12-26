use super::helper::{HelperControl, HelperProcess, parse_line, spawn_helper, trusted_helper};
use super::*;
use std::io::{self, BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::process::Command;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

mod bus;

const COOKIE: &str = "1-cookie-0123456789abcdef";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::shell) enum Script {
    /// Ask for a password, then report the verdict.
    Password,
    /// Ask a visible question first, with PAM messages around it.
    NameThenPassword,
    /// Refuse without asking.
    Locked,
    /// Never say anything.
    Silent,
    /// Stop in the middle.
    Crash,
}

/// polkit's helper as far as the agent can tell, answering over a socket pair.
/// Nothing here runs a program or reaches PAM or polkit.
pub(in crate::shell) struct FakeHelper {
    password: &'static str,
    script: Script,
    /// `(user, cookie)` of each start.
    pub(in crate::shell) starts: Mutex<Vec<(String, String)>>,
    pub(in crate::shell) answers: Arc<Mutex<Vec<String>>>,
    pub(in crate::shell) ended: Arc<AtomicUsize>,
}

impl FakeHelper {
    pub(in crate::shell) fn new(password: &'static str, script: Script) -> Arc<Self> {
        Arc::new(Self {
            password,
            script,
            starts: Mutex::default(),
            answers: Arc::default(),
            ended: Arc::default(),
        })
    }
}

impl HelperLauncher for FakeHelper {
    fn availability(&self) -> Result<(), String> {
        Ok(())
    }

    fn launch(&self, user: &str, cookie: &SessionSecret) -> io::Result<HelperProcess> {
        let cookie = String::from_utf8(cookie.as_bytes().to_vec()).unwrap();
        self.starts.lock().unwrap().push((user.to_owned(), cookie));
        let (ours, theirs) = UnixStream::pair()?;
        let (password, script) = (self.password, self.script);
        let (answers, ended) = (Arc::clone(&self.answers), Arc::clone(&self.ended));
        std::thread::spawn(move || {
            let _ = play(theirs, password, script, &answers);
            ended.fetch_add(1, Ordering::SeqCst);
        });
        Ok(HelperProcess {
            reader: Box::new(ours.try_clone()?),
            writer: Box::new(ours.try_clone()?),
            control: HelperControl::Socket(ours),
        })
    }
}

fn play(
    mut stream: UnixStream,
    password: &str,
    script: Script,
    answers: &Mutex<Vec<String>>,
) -> io::Result<()> {
    let mut reader = BufReader::new(stream.try_clone()?);
    let mut read = || -> io::Result<String> {
        let mut line = String::new();
        if reader.read_line(&mut line)? == 0 {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        let line = line.trim_end_matches('\n').to_owned();
        answers.lock().unwrap().push(line.clone());
        Ok(line)
    };
    match script {
        Script::Locked => return writeln!(stream, "PAM_ERROR_MSG Account locked\nFAILURE"),
        Script::Silent => {
            read()?;
            return Ok(());
        }
        Script::Crash => return writeln!(stream, "PAM_TEXT_INFO bye"),
        Script::NameThenPassword => {
            writeln!(stream, "PAM_TEXT_INFO Touch the \\\"key\\\"\\nnow")?;
            writeln!(stream, "PAM_PROMPT_ECHO_ON Token name: ")?;
            read()?;
        }
        Script::Password => {}
    }
    writeln!(stream, "PAM_PROMPT_ECHO_OFF Password: ")?;
    let verdict = if read()? == password {
        "SUCCESS"
    } else {
        "FAILURE"
    };
    writeln!(stream, "{verdict}")
}

pub(in crate::shell) fn agent_with(helper: Arc<FakeHelper>) -> AuthAgent {
    AuthAgent::new(helper)
}

pub(in crate::shell) fn request(
    cookie: &str,
    identities: &[(u32, &str)],
) -> (AuthRequest, oneshot::Receiver<AgentReply>) {
    let (reply, outcome) = oneshot::channel();
    let request = AuthRequest {
        action_id: "org.example.install".into(),
        message: "Authentication is required to install software".into(),
        icon: "system-software-install".into(),
        details: BTreeMap::from([("command_line".into(), "/usr/bin/install-it --all".into())]),
        requester: Requester {
            pid: Some(4242),
            name: "installer".into(),
            path: "/usr/bin/installer".into(),
        },
        identities: identities
            .iter()
            .map(|(uid, name)| Identity {
                uid: *uid,
                name: (*name).into(),
                real_name: String::new(),
            })
            .collect(),
        cookie: SessionSecret::new(cookie),
        reply,
    };
    (request, outcome)
}

const NOBODY_HERE: u32 = 4_000_000_001;
const SOMEONE_ELSE: u32 = 4_000_000_002;

fn admins() -> [(u32, &'static str); 2] {
    [(NOBODY_HERE, "ada"), (SOMEONE_ELSE, "grace")]
}

/// Poll until the helper's worker brought the agent into `phase`.
fn settle(agent: &mut AuthAgent, now: Instant, done: impl Fn(&AuthAgent) -> bool) {
    for _ in 0..1000 {
        agent.poll(now);
        if done(agent) {
            return;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    panic!("the agent did not settle: {}", agent.state_payload(now));
}

fn prompting(agent: &AuthAgent) -> bool {
    agent
        .active
        .as_ref()
        .is_some_and(|active| active.phase == Phase::Prompt)
}

fn type_and_submit(agent: &mut AuthAgent, password: &str, now: Instant) -> Result<(), Refusal> {
    assert!(agent.admit_input(now));
    agent
        .typed_mut()
        .expect("a password is wanted")
        .push_str(password, MAX_SECRET_BYTES);
    agent.submit(now)
}

/// An agent showing one request whose grace period has passed at the
/// returned time.
fn asked(helper: &Arc<FakeHelper>) -> (AuthAgent, oneshot::Receiver<AgentReply>, Instant) {
    let mut agent = agent_with(Arc::clone(helper));
    let shown = Instant::now();
    let (request, outcome) = request(COOKIE, &admins());
    agent.begin(request, shown);
    let now = shown + GRACE;
    settle(&mut agent, now, prompting);
    (agent, outcome, now)
}

#[test]
fn the_right_password_completes_the_request() {
    let helper = FakeHelper::new("correct horse", Script::Password);
    let (mut agent, mut outcome, now) = asked(&helper);
    let state = agent.state_payload(now);
    assert_eq!(state["request"]["action_id"], "org.example.install");
    assert_eq!(state["request"]["program"]["name"], "installer");
    assert_eq!(
        state["request"]["details"]["command_line"],
        "/usr/bin/install-it --all"
    );
    assert_eq!(state["request"]["identity"], NOBODY_HERE);
    assert_eq!(state["prompt"], "Password:");
    assert_eq!(state["echo"], false);

    type_and_submit(&mut agent, "correct horse", now).unwrap();
    assert!(agent.typed().is_empty(), "the core keeps no copy");
    assert_eq!(agent.state_payload(now)["phase"], "checking");
    settle(&mut agent, now, |agent| !agent.is_open());
    assert_eq!(outcome.try_recv(), Ok(AgentReply::Completed));
    assert_eq!(
        *helper.starts.lock().unwrap(),
        [("ada".to_owned(), COOKIE.to_owned())]
    );
}

#[test]
fn wrong_passwords_ask_again_wait_and_finally_give_up() {
    let helper = FakeHelper::new("pw", Script::Password);
    let (mut agent, mut outcome, start) = asked(&helper);
    let mut now = start;
    for attempt in 1..MAX_ATTEMPTS {
        type_and_submit(&mut agent, "nope", now).unwrap();
        settle(&mut agent, now, prompting);
        let state = agent.state_payload(now);
        assert_eq!(state["failures"], attempt);
        assert_eq!(state["error"], "wrong_password");
        let wait = agent.retry_after(now);
        assert_eq!(wait, backoff_after(attempt));
        if !wait.is_zero() {
            assert_eq!(
                type_and_submit(&mut agent, "pw", now),
                Err(Refusal::Backoff)
            );
            assert_eq!(
                agent.typed().char_count(),
                2,
                "the text waits with the user"
            );
            agent.typed_mut().unwrap().wipe();
            now += wait;
        }
        assert!(outcome.try_recv().is_err(), "polkit still waits");
    }
    type_and_submit(&mut agent, "nope", now).unwrap();
    settle(&mut agent, now, |agent| !agent.is_open());
    assert!(matches!(outcome.try_recv(), Ok(AgentReply::Failed(_))));
    assert_eq!(
        helper.starts.lock().unwrap().len(),
        MAX_ATTEMPTS as usize,
        "each attempt runs its own helper"
    );
}

#[test]
fn cancelling_ends_the_helper_and_reports_a_dismissal() {
    let helper = FakeHelper::new("pw", Script::Password);
    let (mut agent, mut outcome, now) = asked(&helper);
    agent
        .typed_mut()
        .unwrap()
        .push_str("half", MAX_SECRET_BYTES);
    agent.cancel(now).unwrap();
    assert_eq!(outcome.try_recv(), Ok(AgentReply::Cancelled));
    assert!(agent.typed().is_empty());
    assert_eq!(agent.cancel(now), Err(Refusal::NoRequest));
    for _ in 0..1000 {
        if helper.ended.load(Ordering::SeqCst) == 1 {
            return;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    panic!("the helper kept running");
}

#[test]
fn a_silent_helper_and_an_unattended_dialog_both_end() {
    let helper = FakeHelper::new("pw", Script::Silent);
    let mut agent = agent_with(helper);
    let start = Instant::now();
    let (first, mut outcome) = request(COOKIE, &admins());
    agent.begin(first, start);
    agent.poll(start + HELPER_TIMEOUT - Duration::from_secs(1));
    assert!(agent.is_open());
    assert_eq!(
        agent.next_deadline(start + GRACE),
        Some(start + HELPER_TIMEOUT)
    );
    agent.poll(start + HELPER_TIMEOUT);
    assert!(matches!(outcome.try_recv(), Ok(AgentReply::Failed(_))));

    let helper = FakeHelper::new("pw", Script::Password);
    let (mut agent, mut outcome, now) = asked(&helper);
    agent.poll(now + IDLE_TIMEOUT);
    assert_eq!(outcome.try_recv(), Ok(AgentReply::Cancelled));
}

#[test]
fn a_refusal_without_a_prompt_and_a_crash_fail_the_request() {
    for script in [Script::Locked, Script::Crash] {
        let helper = FakeHelper::new("pw", script);
        let mut agent = agent_with(Arc::clone(&helper));
        let now = Instant::now();
        let (request, mut outcome) = request(COOKIE, &admins());
        agent.begin(request, now);
        settle(&mut agent, now, |agent| !agent.is_open());
        assert!(matches!(outcome.try_recv(), Ok(AgentReply::Failed(_))));
        assert_eq!(helper.starts.lock().unwrap().len(), 1, "it does not loop");
    }
}

#[test]
fn several_prompts_and_messages_reach_the_dialog() {
    let helper = FakeHelper::new("pw", Script::NameThenPassword);
    let (mut agent, mut outcome, now) = asked(&helper);
    let state = agent.state_payload(now);
    assert_eq!(state["prompt"], "Token name:");
    assert_eq!(state["echo"], true);
    assert_eq!(state["info"], "Touch the \"key\" now");
    assert!(
        agent.typed_mut().is_none(),
        "a visible answer is not a secret"
    );
    assert!(agent.admit_input(now));
    assert_eq!(agent.submit(now), Err(Refusal::NotAsked));
    assert_eq!(agent.respond("a\nb", now), Err(Refusal::TooLong));
    agent.respond("blue", now).unwrap();
    settle(&mut agent, now, |agent| {
        agent.state_payload(now)["prompt"] == "Password:"
    });
    assert_eq!(agent.respond("pw", now), Err(Refusal::NotAsked));
    type_and_submit(&mut agent, "pw", now).unwrap();
    settle(&mut agent, now, |agent| !agent.is_open());
    assert_eq!(outcome.try_recv(), Ok(AgentReply::Completed));
    assert_eq!(*helper.answers.lock().unwrap(), ["blue", "pw"]);
}

#[test]
fn input_meant_for_something_else_answers_nothing() {
    let helper = FakeHelper::new("pw", Script::Password);
    let mut agent = agent_with(helper);
    let shown = Instant::now();
    let (request, _outcome) = request(COOKIE, &admins());
    agent.begin(request, shown);
    settle(&mut agent, shown, prompting);
    assert_eq!(agent.submit(shown), Err(Refusal::NotReady));

    // Typing on: each dropped key pushes the dialog's opening back.
    let mut now = shown + Duration::from_millis(400);
    assert!(!agent.admit_input(now));
    now = shown + Duration::from_millis(600);
    assert!(!agent.admit_input(now), "still typing");
    assert!(agent.admit_input(now + GRACE_EXTENSION));

    // A dialog cannot be held shut forever.
    let (second, _outcome) = super::tests::request("2-other", &admins());
    let mut agent = agent_with(FakeHelper::new("pw", Script::Password));
    agent.begin(second, shown);
    for step in 0..15 {
        agent.admit_input(shown + Duration::from_millis(step * 100));
    }
    assert!(agent.admit_input(shown + GRACE_LIMIT));
}

#[test]
fn an_answer_needs_input_on_the_dialog() {
    let helper = FakeHelper::new("pw", Script::Password);
    let (mut agent, _outcome, now) = asked(&helper);
    agent.typed_mut().unwrap().push_str("pw", MAX_SECRET_BYTES);
    assert_eq!(agent.submit(now), Err(Refusal::NoUserInput));
    assert_eq!(
        agent.choose_identity(SOMEONE_ELSE, now),
        Err(Refusal::NoUserInput)
    );
    assert!(agent.admit_input(now));
    assert_eq!(
        agent.submit(now + USER_INPUT_WINDOW),
        Err(Refusal::NoUserInput)
    );
    assert_eq!(agent.submit(now), Ok(()));
}

#[test]
fn another_identity_starts_over_with_its_own_helper() {
    let helper = FakeHelper::new("pw", Script::Password);
    let (mut agent, mut outcome, now) = asked(&helper);
    assert!(agent.admit_input(now));
    agent
        .typed_mut()
        .unwrap()
        .push_str("ada's", MAX_SECRET_BYTES);
    assert_eq!(
        agent.choose_identity(77, now),
        Err(Refusal::UnknownIdentity)
    );
    agent.choose_identity(SOMEONE_ELSE, now).unwrap();
    assert!(
        agent.typed().is_empty(),
        "one user's password is not sent for another"
    );
    settle(&mut agent, now, prompting);
    assert_eq!(
        agent.state_payload(now)["request"]["identity"],
        SOMEONE_ELSE
    );
    type_and_submit(&mut agent, "pw", now).unwrap();
    settle(&mut agent, now, |agent| !agent.is_open());
    assert_eq!(outcome.try_recv(), Ok(AgentReply::Completed));
    let users = helper.starts.lock().unwrap();
    assert_eq!(users[0].0, "ada");
    assert_eq!(users[1].0, "grace");
}

#[test]
fn requests_queue_and_polkit_can_withdraw_any_of_them() {
    let helper = FakeHelper::new("pw", Script::Password);
    let (mut agent, mut first, now) = asked(&helper);
    let first_id = agent.state_payload(now)["request"]["id"].clone();
    let (second_request, mut second) = request("2-b", &admins());
    let (third_request, mut third) = request("3-c", &admins());
    agent.begin(second_request, now);
    agent.begin(third_request, now);
    assert_eq!(agent.state_payload(now)["queued"], 2);

    let (duplicate, mut refused) = request("2-b", &admins());
    agent.begin(duplicate, now);
    assert!(matches!(refused.try_recv(), Ok(AgentReply::Failed(_))));

    agent.withdraw(&SessionSecret::new("2-b"), now);
    assert_eq!(second.try_recv(), Ok(AgentReply::Cancelled));
    assert_eq!(agent.state_payload(now)["queued"], 1);

    agent
        .typed_mut()
        .unwrap()
        .push_str("half typed", MAX_SECRET_BYTES);
    agent.withdraw(&SessionSecret::new(COOKIE), now);
    assert_eq!(first.try_recv(), Ok(AgentReply::Cancelled));
    let state = agent.state_payload(now);
    assert_ne!(
        state["request"]["id"], first_id,
        "the next one is on screen"
    );
    assert_eq!(state["ready"], false, "with a grace period of its own");
    assert!(agent.typed().is_empty(), "nothing carries over");

    agent.dismiss_all(|| AgentReply::Cancelled, now);
    assert_eq!(third.try_recv(), Ok(AgentReply::Cancelled));
    assert!(!agent.is_open());

    for index in 0..=MAX_QUEUED {
        let (request, _) = request(&format!("q-{index}"), &admins());
        agent.begin(request, now);
    }
    let (overflow, mut refused) = request("overflow", &admins());
    agent.begin(overflow, now);
    assert!(matches!(refused.try_recv(), Ok(AgentReply::Failed(_))));
}

#[test]
fn neither_the_password_nor_the_cookie_is_ever_published() {
    let helper = FakeHelper::new("hunter2", Script::Password);
    let (mut agent, _outcome, now) = asked(&helper);
    assert!(agent.admit_input(now));
    agent
        .typed_mut()
        .unwrap()
        .push_str("hunter2", MAX_SECRET_BYTES);
    let typing = agent.state_payload(now).to_string();
    agent.submit(now).unwrap();
    let checking = agent.state_payload(now).to_string();
    for state in [typing, checking] {
        assert!(!state.contains("hunter2"), "{state}");
        assert!(!state.contains(COOKIE), "{state}");
    }
}

#[test]
fn a_request_without_users_is_refused() {
    let mut agent = agent_with(FakeHelper::new("pw", Script::Password));
    let (request, mut outcome) = request(COOKIE, &[]);
    agent.begin(request, Instant::now());
    assert!(matches!(outcome.try_recv(), Ok(AgentReply::Failed(_))));
    assert!(!agent.is_open());
}

#[test]
fn helper_lines_are_parsed_as_polkit_escapes_them() {
    let prompt = |echo, text: &str| {
        Some(HelperEvent::Prompt {
            echo,
            text: text.into(),
        })
    };
    assert_eq!(
        parse_line(b"PAM_PROMPT_ECHO_OFF Password: "),
        prompt(false, "Password: ")
    );
    assert_eq!(
        parse_line(br"PAM_PROMPT_ECHO_ON M\303\251no\t\\ \042"),
        prompt(true, "Méno\t\\ \"")
    );
    assert_eq!(parse_line(b"PAM_PROMPT_ECHO_OFF"), prompt(false, ""));
    assert_eq!(
        parse_line(b"SUCCESS"),
        Some(HelperEvent::Finished(HelperOutcome::Success))
    );
    assert_eq!(parse_line(b"SUCCESSFUL"), None);
    assert_eq!(
        parse_line(b"PAM_TEXT_INFO SUCCESS"),
        Some(HelperEvent::Info("SUCCESS".into()))
    );
}

#[test]
fn a_helper_program_gets_the_cookie_and_answers_on_stdin_only() {
    let cookie = SessionSecret::new(COOKIE);
    struct Shell;
    impl HelperLauncher for Shell {
        fn availability(&self) -> Result<(), String> {
            Ok(())
        }
        fn launch(&self, user: &str, cookie: &SessionSecret) -> io::Result<HelperProcess> {
            let mut command = Command::new("sh");
            command.arg("-c").arg(
                r#"read -r cookie; printf 'PAM_PROMPT_ECHO_OFF %s\n' "$0 $# $cookie"
                   read -r answer; [ "$answer" = "pw d" ] && echo SUCCESS || echo FAILURE"#,
            );
            command.arg(user);
            spawn_helper(command, cookie)
        }
    }
    let session =
        HelperSession::start(Arc::new(Shell), "ada".into(), cookie, Arc::new(|| {})).unwrap();
    let event = || {
        (0..2000)
            .find_map(|_| {
                let event = session.next_event();
                if event.is_none() {
                    std::thread::sleep(Duration::from_millis(2));
                }
                event
            })
            .expect("the helper answers")
    };
    assert_eq!(
        event(),
        HelperEvent::Prompt {
            echo: false,
            text: format!("ada 0 {COOKIE}")
        }
    );
    session.respond(&SessionSecret::new("pw d")).unwrap();
    assert_eq!(event(), HelperEvent::Finished(HelperOutcome::Success));
}

#[test]
fn only_a_root_owned_setuid_program_is_a_helper() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("polkit-agent-helper-1");
    std::fs::write(&path, "#!/bin/sh\n").unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o4755)).unwrap();
    assert!(!trusted_helper(&path), "a user can write here");
    assert!(!trusted_helper(Path::new("/proc/self/exe")));
    assert!(!trusted_helper(Path::new(
        "/nonexistent/polkit-agent-helper-1"
    )));
}
