//! Durable job queue + leases against a real PostgreSQL (ADR 0027).
//!
//! ```text
//! DELONIX_ORM_TEST_DSN='host=127.0.0.1 port=5432 user=orm dbname=ormtest' \
//!   cargo test -p dorm-jobs --test jobs_live -- --ignored --nocapture --test-threads=1
//! ```
//!
//! `--test-threads=1` is not optional: every test here truncates the two tables
//! in `setup`, so two of them running at once would wipe each other's rows
//! mid-assertion. Sequential, each starts from an empty queue.

use dorm_core::db;
use dorm_core::error::Error;
use dorm_jobs::*;
use tokio::runtime::Runtime;

fn dsn() -> Option<String> {
    std::env::var("DELONIX_ORM_TEST_DSN")
        .ok()
        .filter(|s| !s.trim().is_empty())
}

fn runtime() -> &'static Runtime {
    static RT: std::sync::OnceLock<Runtime> = std::sync::OnceLock::new();
    RT.get_or_init(|| {
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(4)
            .enable_all()
            .build()
            .expect("a tokio runtime")
    })
}

async fn setup() {
    for stmt in migrations() {
        db::execute(&stmt, &[]).await.expect("jobs schema");
    }
    for t in ["dorm_jobs", "dorm_leases"] {
        db::execute(&format!("TRUNCATE {t}"), &[])
            .await
            .expect("truncate");
    }
}

fn nothing() -> serde_json::Value {
    serde_json::json!({})
}

#[test]
#[ignore = "needs a Postgres (DELONIX_ORM_TEST_DSN)"]
fn the_queue_claims_schedules_prioritises_retries_and_leases() {
    let Some(dsn) = dsn() else {
        eprintln!("skipped: DELONIX_ORM_TEST_DSN is not set");
        return;
    };
    std::env::set_var(dorm_core::db::DSN_ENV, &dsn);

    runtime().block_on(async {
        setup().await;

        // 1) enqueue -> dequeue -> complete, and depth tracks it.
        let id = enqueue(
            "q1",
            "greet",
            &serde_json::json!({"to": "world"}),
            EnqueueOpts::default(),
        )
        .await
        .expect("enqueue")
        .expect("a new id");
        assert_eq!(depth("q1").await.unwrap(), 1);
        let job = dequeue("q1", "w1").await.unwrap().expect("a job");
        assert_eq!(job.id, id);
        assert_eq!(job.kind, "greet");
        assert_eq!(job.payload["to"], "world");
        assert_eq!(job.attempts, 1);
        assert!(complete(job.id, "w1").await.unwrap(), "w1 holds it");
        assert_eq!(
            depth("q1").await.unwrap(),
            0,
            "a completed job is not pending"
        );
        assert!(dequeue("q1", "w1").await.unwrap().is_none(), "nothing left");

        // 2) unique_key: a duplicate enqueue is absorbed — one active job.
        let opts = EnqueueOpts {
            unique_key: Some("app-42".into()),
            ..Default::default()
        };
        let first = enqueue("q2", "reconcile", &nothing(), opts.clone())
            .await
            .unwrap();
        let second = enqueue("q2", "reconcile", &nothing(), opts).await.unwrap();
        assert!(first.is_some());
        assert!(second.is_none(), "the resource already has an active job");
        assert_eq!(
            depth("q2").await.unwrap(),
            1,
            "only one pending job per resource"
        );

        // 3) priority: the higher-priority job comes out first.
        enqueue(
            "q3",
            "low",
            &nothing(),
            EnqueueOpts {
                priority: 1,
                ..Default::default()
            },
        )
        .await
        .unwrap();
        enqueue(
            "q3",
            "high",
            &nothing(),
            EnqueueOpts {
                priority: 10,
                ..Default::default()
            },
        )
        .await
        .unwrap();
        let first = dequeue("q3", "w").await.unwrap().expect("a job");
        assert_eq!(first.kind, "high", "priority 10 before priority 1");

        // 4) scheduling: a future job is not claimed before its time.
        enqueue(
            "q4",
            "later",
            &nothing(),
            EnqueueOpts {
                delay_ms: 60_000,
                ..Default::default()
            },
        )
        .await
        .unwrap();
        assert!(dequeue("q4", "w").await.unwrap().is_none(), "not due yet");
        assert_eq!(depth("q4").await.unwrap(), 1, "it is pending, just not due");

        // 5) SKIP LOCKED: two workers racing a two-job queue take different jobs.
        let a = enqueue("q5", "a", &nothing(), EnqueueOpts::default())
            .await
            .unwrap()
            .unwrap();
        let b = enqueue("q5", "b", &nothing(), EnqueueOpts::default())
            .await
            .unwrap()
            .unwrap();
        let (ja, jb) = tokio::join!(dequeue("q5", "wA"), dequeue("q5", "wB"));
        let ja = ja.unwrap().expect("A got a job");
        let jb = jb.unwrap().expect("B got a job");
        assert_ne!(ja.id, jb.id, "two workers never take the same job");
        let mut got = [ja.id, jb.id];
        got.sort();
        let mut want = [a, b];
        want.sort();
        assert_eq!(got, want, "between them they took both jobs");

        // 6) retries then dead-letter.
        enqueue(
            "q6",
            "flaky",
            &nothing(),
            EnqueueOpts {
                max_attempts: 2,
                ..Default::default()
            },
        )
        .await
        .unwrap();
        let fail = |_job: Job| async { Err::<(), Error>(Error::Db("boom".into())) };
        assert!(run_once("q6", "w", 0, fail).await.unwrap(), "attempt 1 ran");
        assert!(run_once("q6", "w", 0, fail).await.unwrap(), "attempt 2 ran");
        assert!(
            !run_once("q6", "w", 0, fail).await.unwrap(),
            "now dead — nothing to claim"
        );
        let dead = db::sql(
            "SELECT state FROM dorm_jobs WHERE queue = $1",
            &[dorm_core::value::Value::Text("q6".into())],
        )
        .await
        .unwrap();
        assert_eq!(
            dead[0].try_get::<String>(0).unwrap(),
            "dead",
            "exhausted job is dead"
        );

        // 7) leases: one holder at a time, stolen only after expiry; the holder renews.
        assert!(
            acquire_lease("part-1", "leader-a", 300).await.unwrap(),
            "a takes it"
        );
        assert!(
            !acquire_lease("part-1", "leader-b", 300).await.unwrap(),
            "b is refused while a holds"
        );
        assert!(
            acquire_lease("part-1", "leader-a", 300).await.unwrap(),
            "a renews its own"
        );
        tokio::time::sleep(std::time::Duration::from_millis(400)).await;
        assert!(
            acquire_lease("part-1", "leader-b", 300).await.unwrap(),
            "b takes it after expiry"
        );
        assert!(
            !acquire_lease("part-1", "leader-a", 300).await.unwrap(),
            "a is now refused"
        );
        release_lease("part-1", "leader-b").await.unwrap();
        assert!(
            acquire_lease("part-1", "leader-a", 300).await.unwrap(),
            "released, a takes it again"
        );
    });
}

/// The dsn/runtime preamble every test below shares.
fn live(body: impl std::future::Future<Output = ()>) {
    let Some(dsn) = dsn() else {
        eprintln!("skipped: DELONIX_ORM_TEST_DSN is not set");
        return;
    };
    std::env::set_var(dorm_core::db::DSN_ENV, &dsn);
    runtime().block_on(body);
}

/// The state of the one job on `queue`.
async fn state_of(queue: &str) -> String {
    let rows = db::sql(
        "SELECT state FROM dorm_jobs WHERE queue = $1",
        &[dorm_core::value::Value::Text(queue.into())],
    )
    .await
    .expect("select state");
    assert_eq!(rows.len(), 1, "exactly one job on {queue}");
    rows[0].try_get::<String>(0).expect("a state")
}

/// Whether the one job on `queue` has recorded an error.
async fn error_of(queue: &str) -> Option<String> {
    let rows = db::sql(
        "SELECT last_error FROM dorm_jobs WHERE queue = $1",
        &[dorm_core::value::Value::Text(queue.into())],
    )
    .await
    .expect("select last_error");
    rows[0].try_get::<String>(0).ok()
}

#[test]
#[ignore = "needs a Postgres (DELONIX_ORM_TEST_DSN)"]
fn a_crashed_workers_job_comes_back_only_because_something_reclaims_it() {
    live(async {
        setup().await;
        let id = enqueue("wedge", "reconcile", &nothing(), EnqueueOpts::default())
            .await
            .unwrap()
            .unwrap();

        // A worker claims it and then dies: no complete, no fail, ever.
        let claimed = dequeue("wedge", "crasher").await.unwrap().expect("a job");
        assert_eq!(claimed.id, id);
        assert_eq!(claimed.attempts, 1, "the claim counted the attempt");
        assert_eq!(state_of("wedge").await, "running");

        // Nothing in SQL notices. This is the defect, stated as an assertion:
        // without a sweeper the job is gone for good.
        assert!(
            dequeue("wedge", "w2").await.unwrap().is_none(),
            "the job is held, and nobody else can take it"
        );

        // A sweeper with a lease the claim has not outlived changes nothing —
        // the control that this is a timeout and not a blanket reset.
        assert_eq!(
            reclaim_expired("wedge", 60_000).await.unwrap(),
            Reclaimed::default(),
            "a claim inside its lease is left alone"
        );
        assert_eq!(state_of("wedge").await, "running");

        // With the lease expired it comes back, once.
        let swept = reclaim_expired("wedge", 0).await.unwrap();
        assert_eq!(swept.to_pending, 1);
        assert_eq!(swept.dead_lettered, 0);
        assert_eq!(swept.total(), 1);
        assert_eq!(state_of("wedge").await, "pending");
        assert_eq!(
            reclaim_expired("wedge", 0).await.unwrap().total(),
            0,
            "a job already put back is not swept twice"
        );

        // And it really runs again, as the same job, on its second attempt.
        let again = dequeue("wedge", "w2").await.unwrap().expect("back");
        assert_eq!(again.id, id, "the same job, not a copy");
        assert_eq!(
            again.attempts, 2,
            "the dead attempt was counted once, by the claim that died"
        );
        assert!(complete(again.id, "w2").await.unwrap());
    });
}

#[test]
#[ignore = "needs a Postgres (DELONIX_ORM_TEST_DSN)"]
fn a_wedged_job_stops_poisoning_its_unique_key_once_reclaimed() {
    live(async {
        setup().await;
        let opts = EnqueueOpts {
            unique_key: Some("resource-7".into()),
            ..Default::default()
        };

        let id = enqueue("poison", "reconcile", &nothing(), opts.clone())
            .await
            .unwrap()
            .unwrap();
        dequeue("poison", "crasher").await.unwrap().expect("a job");

        // While it is genuinely running the key is blocked, and that is correct:
        // the whole point of the unique key is one active job per resource.
        assert!(
            enqueue("poison", "reconcile", &nothing(), opts.clone())
                .await
                .unwrap()
                .is_none(),
            "the resource already has an active job"
        );

        // The defect is that it stays blocked for ever. After the sweep the work
        // is pending again — so the key is still blocked, but by live work.
        assert_eq!(reclaim_expired("poison", 0).await.unwrap().to_pending, 1);
        assert!(
            enqueue("poison", "reconcile", &nothing(), opts.clone())
                .await
                .unwrap()
                .is_none(),
            "still one active job, now pending rather than wedged"
        );

        // And once that work finishes the key is usable again, which is what
        // "not poisoned" means.
        let job = dequeue("poison", "w2").await.unwrap().expect("back");
        assert_eq!(job.id, id);
        assert!(complete(job.id, "w2").await.unwrap());
        assert!(
            enqueue("poison", "reconcile", &nothing(), opts)
                .await
                .unwrap()
                .is_some(),
            "the resource can be enqueued again"
        );
    });
}

#[test]
#[ignore = "needs a Postgres (DELONIX_ORM_TEST_DSN)"]
fn an_exhausted_job_whose_lease_expires_is_dead_lettered_not_swept_for_ever() {
    live(async {
        setup().await;
        enqueue(
            "exhausted",
            "crashy",
            &nothing(),
            EnqueueOpts {
                max_attempts: 1,
                ..Default::default()
            },
        )
        .await
        .unwrap()
        .unwrap();

        // One claim, one crash: attempts is now 1 of 1.
        dequeue("exhausted", "crasher")
            .await
            .unwrap()
            .expect("a job");

        // A worker that crashes on every attempt must not be swept around the
        // queue for ever, so the sweeper applies the same policy `fail` does.
        let swept = reclaim_expired("exhausted", 0).await.unwrap();
        assert_eq!(swept.dead_lettered, 1);
        assert_eq!(swept.to_pending, 0);
        assert_eq!(state_of("exhausted").await, "dead");
        assert!(
            dequeue("exhausted", "w2").await.unwrap().is_none(),
            "a dead job is never claimed again"
        );
        assert!(
            error_of("exhausted")
                .await
                .is_some_and(|e| e.contains("lease expired")),
            "the row says why it died"
        );
    });
}

#[test]
#[ignore = "needs a Postgres (DELONIX_ORM_TEST_DSN)"]
fn complete_and_fail_are_fenced_to_the_worker_that_holds_the_job() {
    live(async {
        setup().await;
        let id = enqueue("fence", "work", &nothing(), EnqueueOpts::default())
            .await
            .unwrap()
            .unwrap();
        let job = dequeue("fence", "holder").await.unwrap().expect("a job");
        assert_eq!(job.id, id);

        // Somebody else's verdict does not land. Not an error, not a panic: it
        // returns the fact, because the caller is a worker that has to decide
        // what to do with work it finished and cannot report.
        assert!(
            !complete(id, "impostor").await.unwrap(),
            "an id is not a claim"
        );
        assert_eq!(state_of("fence").await, "running", "still the holder's");
        assert_eq!(
            fail(id, "impostor", "boom", 0).await.unwrap(),
            Failure::NotHeld
        );
        assert_eq!(state_of("fence").await, "running");
        assert_eq!(
            error_of("fence").await,
            None,
            "an impostor does not even get to write last_error"
        );

        // The holder's does.
        assert!(complete(id, "holder").await.unwrap());
        assert_eq!(state_of("fence").await, "done");
        assert!(
            !complete(id, "holder").await.unwrap(),
            "a job is completed once; the second call is not a claim either"
        );
    });
}

#[test]
#[ignore = "needs a Postgres (DELONIX_ORM_TEST_DSN)"]
fn fail_reschedules_for_the_holder_and_dead_letters_when_attempts_run_out() {
    live(async {
        setup().await;
        enqueue(
            "verdict",
            "flaky",
            &nothing(),
            EnqueueOpts {
                max_attempts: 2,
                ..Default::default()
            },
        )
        .await
        .unwrap()
        .unwrap();

        let first = dequeue("verdict", "w").await.unwrap().expect("a job");
        assert_eq!(
            fail(first.id, "w", "boom", 0).await.unwrap(),
            Failure::Rescheduled
        );
        assert_eq!(state_of("verdict").await, "pending");

        let second = dequeue("verdict", "w").await.unwrap().expect("again");
        assert_eq!(second.attempts, 2, "second of two");
        assert_eq!(
            fail(second.id, "w", "boom again", 0).await.unwrap(),
            Failure::DeadLettered
        );
        assert_eq!(state_of("verdict").await, "dead");
    });
}
