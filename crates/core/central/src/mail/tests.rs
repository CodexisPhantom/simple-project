//! Most of these run against the database of `SIXM_TEST_DATABASE_URL`, and skip without it.

use std::collections::VecDeque;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::{Mutex, MutexGuard};

use sixm_telemetry::clock::VirtualClock;

use super::*;
use crate::config::Config;
use crate::signing::SigningKeys;

const SECRET: &str = "5ec2e7";
const NOW_MS: i64 = 1_300_000_000_000;

/// The outbox is one for the whole database, so one test at a time empties it.
pub(crate) static OUTBOX: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// Gives the answers it was told to give, and then takes everything.
#[derive(Default)]
struct Fake {
    answers: Mutex<VecDeque<std::result::Result<(), MailError>>>,
    seen: Mutex<Vec<Mail>>,
}

impl Fake {
    fn seen(&self) -> MutexGuard<'_, Vec<Mail>> {
        self.seen.lock().expect("mails")
    }
}

impl Mailer for Fake {
    fn send(&self, mail: &Mail) -> std::result::Result<(), MailError> {
        self.seen().push(mail.clone());
        let next = self.answers.lock().expect("answers").pop_front();
        next.unwrap_or(Ok(()))
    }
}

struct Setup {
    state: AppState,
    clock: Arc<VirtualClock>,
    fake: Arc<Fake>,
    mailer: Arc<dyn Mailer>,
    email: String,
    account: String,
    _alone: tokio::sync::MutexGuard<'static, ()>,
}

struct Job {
    attempts: i16,
    is_sent: bool,
    payload: Value,
    next_ms: Option<i64>,
}

impl Setup {
    async fn new(test: &str) -> Option<Self> {
        let Ok(database_url) = std::env::var("SIXM_TEST_DATABASE_URL") else {
            eprintln!("SIXM_TEST_DATABASE_URL is not set; skipping {test}");
            return None;
        };
        let alone = OUTBOX.lock().await;
        let config = Config {
            database_url,
            pool_size: 2,
            ..Config::default()
        };
        let pool = AppState::connect(&config)
            .await
            .expect("test database")
            .pool;
        let row = query(
            "INSERT INTO account.account (email, password_hash, display_name) \
             VALUES ($1 || gen_random_uuid() || '@example.test', 'none', 'Mail') \
             RETURNING id::text, email::text",
        )
        .bind(test)
        .fetch_one(&pool)
        .await
        .expect("an account");
        // Long before the mail of any other test is due.
        let clock = Arc::new(VirtualClock::new(0, NOW_MS));
        let fake = Arc::new(Fake::default());
        let mailer: Arc<dyn Mailer> = fake.clone();
        Some(Self {
            state: AppState::new(pool, SigningKeys::empty(), clock.clone()),
            clock,
            fake,
            mailer,
            email: row.try_get("email").expect("email"),
            account: row.try_get("id").expect("id"),
            _alone: alone,
        })
    }

    async fn enqueue(&self, template: Template) {
        let mut tx = self.state.pool.begin().await.expect("transaction");
        let now_ms = self.state.clock.unix_ms();
        enqueue(&mut tx, &self.account, template, Some(SECRET), now_ms)
            .await
            .expect("a row");
        tx.commit().await.expect("commit");
    }

    /// Does what the worker does at one tick, and returns how many mails were due.
    async fn tick(&self) -> usize {
        let mut count = 0;
        while send_next(&self.state, &self.mailer)
            .await
            .expect("the outbox")
        {
            count += 1;
        }
        count
    }

    async fn job(&self) -> Job {
        let row = query(
            "SELECT attempts, sent_at IS NOT NULL AS is_sent, payload, \
                 (extract(epoch FROM next_attempt_at) * 1000)::bigint AS next_ms \
             FROM account.mail_job WHERE to_address = $1::text::citext",
        )
        .bind(&self.email)
        .fetch_one(&self.state.pool)
        .await
        .expect("one row");
        Job {
            attempts: row.try_get("attempts").expect("attempts"),
            is_sent: row.try_get("is_sent").expect("is_sent"),
            payload: row.try_get("payload").expect("payload"),
            next_ms: row.try_get("next_ms").expect("next_ms"),
        }
    }
}

fn later() -> std::result::Result<(), MailError> {
    Err(MailError::Later(None, "down".to_owned()))
}

/// Keeps what is logged.
#[derive(Clone, Default)]
pub(crate) struct Log(pub(crate) Arc<Mutex<Vec<u8>>>);

impl Write for Log {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0.lock().expect("log").write(bytes)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

#[tokio::test]
async fn outbox_retries_and_counts_failures() {
    let log = Log::default();
    let writer = log.clone();
    let subscriber = tracing_subscriber::fmt()
        .with_max_level(tracing::Level::INFO)
        .with_ansi(false)
        .with_writer(move || writer.clone())
        .finish();
    let _guard = tracing::subscriber::set_default(subscriber);
    let lines = |event: &str| {
        let text = String::from_utf8(log.0.lock().expect("log").clone()).expect("text");
        assert!(
            !text.contains(SECRET) && !text.contains("example.test"),
            "{text}"
        );
        text.lines().filter(|line| line.contains(event)).count()
    };

    // One failure, then success.
    let Some(it) = Setup::new("transient").await else {
        return;
    };
    it.fake.answers.lock().expect("answers").push_back(later());
    it.enqueue(Template::VerifyEmail).await;
    assert_eq!(it.tick().await, 1);
    let job = it.job().await;
    assert_eq!((job.attempts, job.is_sent), (1, false));
    assert_eq!(job.next_ms, Some(NOW_MS + 60_000));
    it.clock.advance(59_999_000);
    assert_eq!(it.tick().await, 0, "it waits a minute");
    it.clock.advance(1_000);
    assert_eq!(it.tick().await, 1);
    let job = it.job().await;
    assert_eq!((job.attempts, job.is_sent, job.next_ms), (2, true, None));
    let ids: Vec<_> = it.fake.seen().iter().map(|mail| mail.id.clone()).collect();
    assert_eq!(
        ids[0], ids[1],
        "the provider can tell that it is the same mail"
    );
    assert_eq!((lines("mail_delayed"), lines("mail_sent")), (1, 1));
    drop(it);

    // Five failures: it is given up, and the secret does not stay.
    let Some(it) = Setup::new("five").await else {
        return;
    };
    it.fake
        .answers
        .lock()
        .expect("answers")
        .extend([(); 5].map(|()| later()));
    it.enqueue(Template::VerifyEmail).await;
    for attempt in 1..=5 {
        assert_eq!(it.tick().await, 1, "{attempt}");
        assert_eq!(it.job().await.attempts, attempt);
        it.clock.advance(3 * 60 * 60 * 1_000_000);
    }
    assert_eq!(it.tick().await, 0);
    let job = it.job().await;
    assert_eq!((job.is_sent, job.next_ms), (false, None));
    assert_eq!(job.payload, json!({}));
    assert_eq!((lines("mail_delayed"), lines("mail_given_up")), (1 + 4, 1));
}

#[tokio::test]
async fn a_provider_says_how_long_to_wait() {
    let Some(it) = Setup::new("wait").await else {
        return;
    };
    let hour = Some(Duration::from_secs(3600));
    let busy = Err(MailError::Later(hour, "429".to_owned()));
    it.fake.answers.lock().expect("answers").push_back(busy);
    it.enqueue(Template::VerifyEmail).await;
    it.tick().await;
    assert_eq!(it.job().await.next_ms, Some(NOW_MS + 3_600_000));
    // And what it will never take is not sent again.
    let never = Err(MailError::Never("422".to_owned()));
    it.fake.answers.lock().expect("answers").push_back(never);
    it.clock.advance(3_600_000_000);
    assert_eq!(it.tick().await, 1);
    let job = it.job().await;
    assert_eq!((job.attempts, job.is_sent, job.next_ms), (2, false, None));
}

#[tokio::test]
async fn a_code_that_is_too_old_is_not_sent() {
    let Some(it) = Setup::new("old").await else {
        return;
    };
    it.enqueue(Template::PasswordReset).await;
    it.clock.advance(30 * 60 * 1_000_000);
    assert_eq!(it.tick().await, 1);
    assert!(it.fake.seen().is_empty());
    let job = it.job().await;
    assert_eq!((job.is_sent, job.payload), (false, json!({})));
}

#[tokio::test]
async fn no_duplicate_mail_per_request() {
    let Some(it) = Setup::new("duplicate").await else {
        return;
    };
    for template in Template::ALL {
        it.enqueue(template).await;
    }
    // Workers that run next to each other, more than once.
    for _ in 0..3 {
        let (a, b) = tokio::join!(it.tick(), it.tick());
        assert!(a + b <= Template::ALL.len());
    }
    let mails = it.fake.seen();
    assert_eq!(mails.len(), Template::ALL.len());
    assert!(mails.iter().all(|mail| mail.to == it.email));
}

#[tokio::test]
async fn payload_cleared_on_send() {
    let Some(it) = Setup::new("payload").await else {
        return;
    };
    it.enqueue(Template::PasswordReset).await;
    assert_eq!(it.job().await.payload, json!({ "secret": SECRET }));
    it.tick().await;
    let job = it.job().await;
    assert!(job.is_sent);
    assert_eq!(job.payload, json!({}));
}

#[test]
fn body_has_only_the_secret() {
    for template in Template::ALL {
        let (subject, text) = template.render(SECRET);
        assert!(!subject.contains(SECRET) && !subject.contains('\n'));
        let has_code = matches!(template, Template::VerifyEmail | Template::PasswordReset);
        assert_eq!(text.matches(SECRET).count(), usize::from(has_code));
        // Nothing to click: the launcher takes the code.
        assert!(!text.contains("://"), "{text}");
        assert!(text.lines().all(|line| line.len() < 998), "{text}");
    }
}

/// What the provider reads of a mail, answered with `answer`.
fn posted(answer: &'static str) -> (String, std::result::Result<(), MailError>) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("a port");
    let address = listener.local_addr().expect("address");
    let provider = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().expect("a request");
        let mut request = Vec::new();
        let mut part = [0; 4096];
        while !request.ends_with(b"}") {
            let count = stream.read(&mut part).expect("bytes");
            assert_ne!(count, 0, "the request ended early");
            request.extend_from_slice(&part[..count]);
        }
        stream.write_all(answer.as_bytes()).expect("answered");
        String::from_utf8(request).expect("text")
    });
    let mailer = HttpMailer::new(
        format!("http://{address}/emails"),
        "SixM <no-reply@example.test>".to_owned(),
        Zeroizing::new("the-key".to_owned()),
        Duration::from_secs(5),
    );
    let mail = Mail {
        id: "mail-7".to_owned(),
        to: "player@example.test".to_owned(),
        subject: "A \"subject\"".to_owned(),
        text: "Line one\nLine two".to_owned(),
    };
    let sent = mailer.send(&mail);
    (provider.join().expect("the provider"), sent)
}

#[test]
fn the_provider_gets_a_json_object() {
    let (request, sent) = posted("HTTP/1.1 200 OK\r\ncontent-length: 2\r\n\r\n{}");
    assert_eq!(sent, Ok(()));
    let (head, body) = request.split_once("\r\n\r\n").expect("a body");
    let head = head.to_lowercase();
    assert!(head.starts_with("post /emails http/1.1"), "{head}");
    for line in [
        "authorization: bearer the-key",
        "content-type: application/json",
        "idempotency-key: mail-7",
    ] {
        assert!(head.lines().any(|found| found == line), "{line}: {head}");
    }
    let expected = json!({
        "from": "SixM <no-reply@example.test>",
        "to": ["player@example.test"],
        "subject": "A \"subject\"",
        "text": "Line one\nLine two",
    });
    assert_eq!(serde_json::from_str::<Value>(body).expect("JSON"), expected);
}

#[test]
fn each_answer_of_the_provider_has_its_meaning() {
    let wait = |secs| Some(Duration::from_secs(secs));
    for (answer, expected) in [
        (
            "HTTP/1.1 429 Slow\r\nretry-after: 90\r\ncontent-length: 0\r\n\r\n",
            Some(wait(90)),
        ),
        ("HTTP/1.1 503 Down\r\ncontent-length: 0\r\n\r\n", Some(None)),
        // The key is wrong, not the mail.
        ("HTTP/1.1 401 No\r\ncontent-length: 0\r\n\r\n", Some(None)),
        // Nobody gets the key by sending the services elsewhere.
        (
            "HTTP/1.1 307 There\r\nlocation: http://127.0.0.1:1/\r\ncontent-length: 0\r\n\r\n",
            Some(None),
        ),
        ("HTTP/1.1 422 Bad\r\ncontent-length: 0\r\n\r\n", None),
    ] {
        match (posted(answer).1, expected) {
            (Err(MailError::Later(found, _)), Some(expected)) => assert_eq!(found, expected),
            (Err(MailError::Never(_)), None) => {}
            (found, _) => panic!("{answer} is {found:?}"),
        }
    }
}
