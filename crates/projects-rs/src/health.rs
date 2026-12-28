use std::collections::{HashMap, VecDeque};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use serde::Serialize;
use utoipa::ToSchema;

// How the work that repeats for one item goes: the pulls of a project, the
// questions to a source. The data itself says how OLD it is; this says whether
// anything still manages to refresh it, and what went wrong if not. Without it
// a pull that always fails looks the same as a long interval.
//
// Ages rather than times of the clock, because Instant only goes forward: a
// correction of the machine's clock cannot drag it back.
//
// It is also what an API answers with, so it serializes as it is, and the
// OpenAPI document knows it as `SyncHealthInfo`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, ToSchema)]
#[schema(as = SyncHealthInfo)]
pub struct SyncHealth {
    // Seconds since the last attempt, whether it worked or not.
    pub last_attempt_age_seconds: Option<u64>,
    // Seconds since the last attempt that worked.
    pub last_success_age_seconds: Option<u64>,
    // The error of the most recent attempt, if it failed.
    pub last_error: Option<String>,
    // Failed attempts since the last one that worked: 0 while healthy.
    pub consecutive_failures: u32,
}

// What started a run: the timer, a person, a read that asked for newer data, or
// the process itself (a clone at the start, or for a project a reload brought).
// A service that has no such reads never uses `Refresh`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RunTrigger {
    Scheduled,
    Manual,
    Refresh,
    Startup,
}

impl RunTrigger {
    pub fn name(self) -> &'static str {
        match self {
            RunTrigger::Scheduled => "scheduled",
            RunTrigger::Manual => "manual",
            RunTrigger::Refresh => "refresh",
            RunTrigger::Startup => "startup",
        }
    }
}

// What started a run and who asked, for the history.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunOrigin {
    pub trigger: RunTrigger,
    // The API key's name or the signed-in user, for a manual run.
    pub by: Option<String>,
}

impl RunOrigin {
    // One that nobody asked for.
    pub fn of(trigger: RunTrigger) -> Self {
        Self { trigger, by: None }
    }
}

// One run, as the history keeps it: when, why and by whom, how it ended, and
// the commit it moved a checkout from and to. `detail` is what else a service
// keeps about a run, such as how much data it brought.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunRecord<D = ()> {
    // When it started, unix seconds.
    pub started_at: u64,
    pub duration_ms: u64,
    pub trigger: RunTrigger,
    // Who asked, for a manual run: the API key's name or the signed-in user.
    pub by: Option<String>,
    // Why it failed; None when it worked.
    pub error: Option<String>,
    pub revision_before: Option<String>,
    pub revision: Option<String>,
    pub detail: D,
}

impl<D> RunRecord<D> {
    // Seconds since it started, by this machine's clock: what a client counts
    // a live age from, so that its own clock being off does not move it.
    pub fn age_seconds(&self) -> u64 {
        // A clock before 1970 reads as 0 rather than failing an answer.
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |since| since.as_secs())
            .saturating_sub(self.started_at)
    }
}

// How many runs each id keeps. In memory only, like the health above: a restart
// starts it over. Enough for a day of runs every half hour.
pub const HISTORY: usize = 50;

// An error is kept whole up to this length: what git or a script prints can be
// long, and the history holds up to fifty of them for each id.
const HISTORY_ERROR: usize = 2000;

// What is stored: Instants, turned into ages when read.
#[derive(Debug)]
struct Record {
    last_attempt: Instant,
    last_success: Option<Instant>,
    last_error: Option<String>,
    consecutive_failures: u32,
}

// The health and the history of every item of one kind, by its id. One registry
// for each kind, so that a project and a source with the same id stay apart.
//
// It lives beside the data and not in it on purpose: the interesting case is an
// item that never worked, which has no data to keep a record in.
//
// A std Mutex is enough: there is one write for each run.
#[derive(Debug)]
pub struct SyncHealthRegistry<D = ()> {
    health: Mutex<HashMap<String, Record>>,
    // The last runs of each id, newest first: what the health sums up, one
    // row for each run.
    history: Mutex<HashMap<String, VecDeque<RunRecord<D>>>>,
}

// Written out, because the derived one would ask for a default of D too.
impl<D> Default for SyncHealthRegistry<D> {
    fn default() -> Self {
        Self {
            health: Mutex::default(),
            history: Mutex::default(),
        }
    }
}

// A panic elsewhere while a lock was held must not take an API down: this is
// only for people to look at, so what is there is used as it is.
fn locked<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl<D> SyncHealthRegistry<D> {
    pub fn new() -> Self {
        Self::default()
    }

    // One run that ended: it moves the health as its error says, and goes into
    // the history.
    pub fn record(&self, id: &str, run: RunRecord<D>) {
        match &run.error {
            None => self.record_success(id),
            Some(error) => self.record_failure(id, error),
        }
        self.keep(id, run);
    }

    // Only the health, for work whose runs nobody reads about one by one.
    pub fn record_success(&self, id: &str) {
        let now = Instant::now();
        let record = Record {
            last_attempt: now,
            last_success: Some(now),
            last_error: None,
            consecutive_failures: 0,
        };
        locked(&self.health).insert(id.to_string(), record);
    }

    pub fn record_failure(&self, id: &str, error: &str) {
        let now = Instant::now();
        let mut health = locked(&self.health);
        // A failure keeps the last success: "last worked 6 hours ago, failing
        // since" is the whole point.
        let record = health.entry(id.to_string()).or_insert(Record {
            last_attempt: now,
            last_success: None,
            last_error: None,
            consecutive_failures: 0,
        });
        record.last_attempt = now;
        record.last_error = Some(error.to_string());
        record.consecutive_failures = record.consecutive_failures.saturating_add(1);
    }

    // As if nothing had been tried yet. The runs stay: they did happen.
    pub fn forget(&self, id: &str) {
        locked(&self.health).remove(id);
    }

    // None: nothing has been tried yet.
    pub fn get(&self, id: &str) -> Option<SyncHealth> {
        let now = Instant::now();
        let age = |at: Instant| now.duration_since(at).as_secs();
        locked(&self.health).get(id).map(|record| SyncHealth {
            last_attempt_age_seconds: Some(age(record.last_attempt)),
            last_success_age_seconds: record.last_success.map(age),
            last_error: record.last_error.clone(),
            consecutive_failures: record.consecutive_failures,
        })
    }

    // Newest first, the oldest dropped past HISTORY.
    fn keep(&self, id: &str, mut run: RunRecord<D>) {
        if let Some(error) = &mut run.error
            && error.len() > HISTORY_ERROR
        {
            error.truncate(error.floor_char_boundary(HISTORY_ERROR));
            error.push('…');
        }
        let mut history = locked(&self.history);
        let runs = history.entry(id.to_string()).or_default();
        runs.push_front(run);
        runs.truncate(HISTORY);
    }
}

impl<D: Clone> SyncHealthRegistry<D> {
    // The id's runs, newest first; empty when it has none yet.
    pub fn history(&self, id: &str) -> Vec<RunRecord<D>> {
        locked(&self.history)
            .get(id)
            .map(|runs| runs.iter().cloned().collect())
            .unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use utoipa::{OpenApi, PartialSchema};

    type Registry = SyncHealthRegistry;

    fn run(started_at: u64, error: Option<&str>) -> RunRecord {
        RunRecord {
            started_at,
            duration_ms: 10,
            trigger: RunTrigger::Scheduled,
            by: None,
            error: error.map(str::to_string),
            revision_before: None,
            revision: None,
            detail: (),
        }
    }

    #[test]
    fn the_history_is_newest_first_and_keeps_the_last_fifty() {
        let registry = Registry::new();
        assert!(registry.history("prj-a").is_empty());
        for at in 0..60 {
            registry.record("prj-a", run(at, None));
        }
        let history = registry.history("prj-a");
        assert_eq!(history.len(), HISTORY);
        assert_eq!(history[0].started_at, 59, "newest first");
        assert_eq!(history[HISTORY - 1].started_at, 10, "the oldest dropped");
        assert!(registry.history("prj-b").is_empty(), "one history per id");
    }

    #[test]
    fn a_long_error_is_cut_on_a_character_in_the_history_only() {
        let registry = Registry::new();
        // An odd first byte puts the limit in the middle of a character.
        let long = format!("x{}", "é".repeat(3000));
        registry.record("prj-a", run(1, Some(&long)));
        let error = registry.history("prj-a")[0].error.clone().unwrap();
        assert_eq!(error, format!("x{}…", "é".repeat(999)));
        assert_eq!(registry.get("prj-a").unwrap().last_error, Some(long));
    }

    #[test]
    fn an_error_at_the_limit_is_kept_whole() {
        let registry = Registry::new();
        let error = "x".repeat(HISTORY_ERROR);
        registry.record("prj-a", run(1, Some(&error)));
        assert_eq!(registry.history("prj-a")[0].error, Some(error));
    }

    #[test]
    fn an_unknown_id_has_no_health() {
        assert_eq!(Registry::new().get("prj-nope"), None);
    }

    #[test]
    fn a_run_moves_the_health_as_its_error_says() {
        let registry = Registry::new();
        registry.record("prj-a", run(1, Some("connection refused")));
        registry.record("prj-a", run(2, Some("connection refused")));
        let health = registry.get("prj-a").unwrap();
        assert_eq!(health.consecutive_failures, 2);
        assert_eq!(health.last_error.as_deref(), Some("connection refused"));
        assert_eq!(health.last_attempt_age_seconds, Some(0));
        assert_eq!(health.last_success_age_seconds, None);

        registry.record("prj-a", run(3, None));
        let health = registry.get("prj-a").unwrap();
        assert_eq!(health.consecutive_failures, 0);
        assert_eq!(health.last_error, None);
        assert_eq!(health.last_success_age_seconds, Some(0));
        assert_eq!(registry.history("prj-a").len(), 3);
    }

    #[test]
    fn a_failure_keeps_the_last_success() {
        let registry = Registry::new();
        registry.record_success("prj-a");
        registry.record_failure("prj-a", "script exited 1");
        let health = registry.get("prj-a").unwrap();
        assert!(health.last_success_age_seconds.is_some());
        assert_eq!(health.last_error.as_deref(), Some("script exited 1"));
        assert_eq!(health.consecutive_failures, 1);
        assert!(registry.history("prj-a").is_empty(), "only the health");
    }

    #[test]
    fn each_id_is_tracked_separately() {
        let registry = Registry::new();
        registry.record_failure("prj-a", "boom");
        registry.record_success("prj-b");
        assert_eq!(registry.get("prj-a").unwrap().consecutive_failures, 1);
        assert_eq!(registry.get("prj-b").unwrap().consecutive_failures, 0);
    }

    #[test]
    fn a_forgotten_id_has_no_health_and_keeps_its_runs() {
        let registry = Registry::new();
        registry.record("prj-a", run(1, Some("boom")));
        registry.forget("prj-a");
        assert_eq!(registry.get("prj-a"), None);
        assert_eq!(registry.history("prj-a").len(), 1);
    }

    // A service keeps what it wants about a run, and it need not have a default.
    #[test]
    fn a_run_carries_what_the_service_adds() {
        #[derive(Debug, Clone, PartialEq)]
        struct Brought(usize);

        let registry = SyncHealthRegistry::<Brought>::new();
        registry.record(
            "src-a",
            RunRecord {
                started_at: 7,
                duration_ms: 10,
                trigger: RunTrigger::Refresh,
                by: None,
                error: None,
                revision_before: None,
                revision: None,
                detail: Brought(12),
            },
        );
        assert_eq!(registry.history("src-a")[0].detail, Brought(12));
    }

    #[test]
    fn a_panic_that_held_the_lock_does_not_lose_the_health() {
        let registry = Registry::new();
        registry.record_success("prj-a");
        std::thread::scope(|threads| {
            let held = threads.spawn(|| {
                let _held = registry.health.lock().unwrap();
                panic!("on purpose, with the lock held");
            });
            assert!(held.join().is_err());
        });
        assert!(registry.get("prj-a").is_some());
    }

    #[test]
    fn the_age_of_a_run_counts_from_its_start() {
        let long_ago = run(1, None).age_seconds();
        assert!(long_ago > 1_700_000_000, "{long_ago}");
        // Started ahead of this clock, which was corrected meanwhile.
        assert_eq!(run(u64::MAX, None).age_seconds(), 0);
    }

    #[test]
    fn every_trigger_has_a_name() {
        let names = [
            RunTrigger::Scheduled,
            RunTrigger::Manual,
            RunTrigger::Refresh,
            RunTrigger::Startup,
        ]
        .map(RunTrigger::name);
        assert_eq!(names, ["scheduled", "manual", "refresh", "startup"]);
    }

    #[test]
    fn an_origin_without_a_person_names_nobody() {
        let origin = RunOrigin::of(RunTrigger::Startup);
        assert_eq!((origin.trigger, origin.by), (RunTrigger::Startup, None));
    }

    // What a client reads: every field is there, null when there is nothing.
    #[test]
    fn the_health_is_answered_as_it_is() {
        let json = serde_json::to_string(&SyncHealth::default()).unwrap();
        assert_eq!(
            json,
            r#"{"last_attempt_age_seconds":null,"last_success_age_seconds":null,"last_error":null,"consecutive_failures":0}"#
        );
    }

    #[test]
    fn the_openapi_document_names_the_health() {
        #[derive(OpenApi)]
        #[openapi(components(schemas(SyncHealth)))]
        struct Document;

        let document = serde_json::to_value(Document::openapi()).unwrap();
        let schemas = document["components"]["schemas"].as_object().unwrap();
        assert_eq!(schemas.keys().collect::<Vec<_>>(), ["SyncHealthInfo"]);
        let schema = serde_json::to_value(SyncHealth::schema()).unwrap();
        assert_eq!(schemas["SyncHealthInfo"], schema);
        assert_eq!(
            schema["required"],
            serde_json::json!(["consecutive_failures"])
        );
    }
}
