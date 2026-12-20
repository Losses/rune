//! What the session keeps of the semantic prior of the playing file, and the generation that tells
//! a stale feed analysis from the current one.
//!
//! The prior of a file is resolved from the catalog (a SQLite query, later maybe a decode), so it
//! is done once for a file and kept: a status report arrives every progress tick and must not
//! query again. It is resolved again when the item changes (another path), when the set of
//! attached controllers changes (a controller that attaches now gets the chart the file would
//! get now, with the semantic row a scan or the CLI made meanwhile), and when asked to.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use database::actions::semantic_tone::SongTone;
use uuid::Uuid;
use visualizer::SemanticPrior;

/// A resolved prior and the key that names what it depends on (empty: the signal alone, and the
/// content unknown).
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct ResolvedPrior {
    pub prior: Option<SemanticPrior>,
    pub prior_key: String,
    /// The song's Semantic Tone for the lab, read with the prior (none: no current full row).
    pub tone: Option<Arc<SongTone>>,
}

/// How long a file that could not be resolved (a failed query, a file the catalog does not know
/// yet) reads as the signal alone before it is looked up again: long enough that the progress
/// reports of a second do not query each time, short enough that a scan that finishes meanwhile
/// is found without waiting for an item change.
pub(super) const MISS_RETRY_TTL: Duration = Duration::from_secs(5);

/// The resolved prior of one file of one library.
#[derive(Default)]
pub(super) struct PriorCache {
    entry: Option<Entry>,
}

struct Entry {
    library: Uuid,
    path: PathBuf,
    resolved: ResolvedPrior,
    /// Where the entry is a miss (not a settled answer): when it is looked up again.
    retry_at: Option<Instant>,
}

impl PriorCache {
    /// The kept prior of `path` in `library`, unless `refresh` asks for a new one or the entry is
    /// a miss whose retry time has come (`now`).
    pub fn get(
        &self,
        library: Uuid,
        path: &Path,
        refresh: bool,
        now: Instant,
    ) -> Option<&ResolvedPrior> {
        if refresh {
            return None;
        }
        self.entry
            .as_ref()
            .filter(|e| e.library == library && e.path == path)
            .filter(|e| e.retry_at.is_none_or(|at| now < at))
            .map(|e| &e.resolved)
    }

    /// Keeps an answer the catalog gave for good (until the item or the controllers change).
    pub fn put(&mut self, library: Uuid, path: &Path, resolved: ResolvedPrior) {
        self.entry = Some(Entry {
            library,
            path: path.to_path_buf(),
            resolved,
            retry_at: None,
        });
    }

    /// Keeps a miss (a failure, or a file not in the catalog yet) for [`MISS_RETRY_TTL`] from
    /// `now`: the signal alone meanwhile, and a new lookup after.
    pub fn put_miss(&mut self, library: Uuid, path: &Path, resolved: ResolvedPrior, now: Instant) {
        self.entry = Some(Entry {
            library,
            path: path.to_path_buf(),
            resolved,
            retry_at: Some(now + MISS_RETRY_TTL),
        });
    }
}

/// What one status report decides from one reading of the attached controllers: whether the set
/// changed since the last report (`controller_set_changed`) and whether the prior of the file is
/// resolved again (`refresh`: the item changed or the set did). The caller reads the controllers
/// once and uses both for the local playback, the controller feed and the stored count, so a
/// controller that attaches between two readings is never swallowed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct ControllerSnapshot {
    pub attached: usize,
    pub controller_set_changed: bool,
    pub refresh: bool,
}

impl ControllerSnapshot {
    pub fn new(attached: usize, previous: usize, item_changed: bool) -> Self {
        let controller_set_changed = attached != previous;
        Self {
            attached,
            controller_set_changed,
            refresh: item_changed || controller_set_changed,
        }
    }
}

/// Whether the catalog gave a final answer for a file it has: an empty key means the row has no
/// content hash or size yet (the scan has not finished with it) and a failed read of the tone is
/// no answer either; a file of known content with no prior row has the key of its content and
/// is settled as the signal alone.
pub(super) fn answer_settled(prior_key: &str, tone_settled: bool) -> bool {
    tone_settled && !prior_key.is_empty()
}

/// Whether the prior now resolved for the file names another key than the one of the chart last
/// sent to the controllers (`fed`, none before one was sent): a lookup that failed and came right
/// later changes the key, which makes the chart sent before stale.
pub(super) fn prior_key_changed(fed: Option<&str>, resolved: &ResolvedPrior) -> bool {
    fed != Some(resolved.prior_key.as_str())
}

/// A counter shared with the analyses in flight: an analysis made for generation `g` may deliver
/// its chart only while `g` is still the current one. The check and the delivery happen under one
/// lock ([`FeedGeneration::with_current`]), and so does a new generation ([`FeedGeneration::next`]),
/// so a stale delivery cannot pass the check and then land after a newer one.
#[derive(Clone, Default)]
pub(super) struct FeedGeneration(Arc<Mutex<u64>>);

impl FeedGeneration {
    fn lock(&self) -> std::sync::MutexGuard<'_, u64> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// A new generation: everything started before it is stale. Returns it. It waits for a
    /// delivery in progress, so what it makes stale never lands after it.
    pub fn next(&self) -> u64 {
        let mut guard = self.lock();
        *guard = guard.wrapping_add(1);
        *guard
    }

    #[cfg(test)]
    pub fn is_current(&self, generation: u64) -> bool {
        *self.lock() == generation
    }

    /// Runs `deliver` while `generation` is the current one, holding the lock: `None` (and
    /// `deliver` not run) when it is stale. `deliver` must not call back into this counter.
    pub fn with_current<R>(&self, generation: u64, deliver: impl FnOnce() -> R) -> Option<R> {
        let guard = self.lock();
        (*guard == generation).then(deliver)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn resolved(key: &str) -> ResolvedPrior {
        ResolvedPrior {
            prior: None,
            prior_key: key.to_owned(),
            tone: None,
        }
    }

    #[test]
    fn a_prior_is_kept_for_its_file_and_not_for_another() {
        let lib = Uuid::from_u128(1);
        let now = Instant::now();
        let mut cache = PriorCache::default();
        assert!(cache.get(lib, Path::new("a.flac"), false, now).is_none());
        cache.put(lib, Path::new("a.flac"), resolved("t3|h|1"));
        assert_eq!(
            cache.get(lib, Path::new("a.flac"), false, now),
            Some(&resolved("t3|h|1"))
        );
        // Another file, or the same path in another library: not the kept one.
        assert!(cache.get(lib, Path::new("b.flac"), false, now).is_none());
        assert!(
            cache
                .get(Uuid::from_u128(2), Path::new("a.flac"), false, now)
                .is_none()
        );
    }

    #[test]
    fn a_refresh_ignores_what_is_kept_and_a_new_put_replaces_it() {
        let lib = Uuid::from_u128(1);
        let now = Instant::now();
        let mut cache = PriorCache::default();
        cache.put(lib, Path::new("a.flac"), resolved("t3|h|1"));
        assert!(cache.get(lib, Path::new("a.flac"), true, now).is_none());
        // The semantic row came after the cold resolve: the controller attach resolves again.
        cache.put(lib, Path::new("a.flac"), resolved("t1|h|1|full_285d"));
        assert_eq!(
            cache.get(lib, Path::new("a.flac"), false, now),
            Some(&resolved("t1|h|1|full_285d"))
        );
    }

    #[test]
    fn a_settled_answer_is_kept_however_long_it_has_been() {
        let lib = Uuid::from_u128(1);
        let now = Instant::now();
        let mut cache = PriorCache::default();
        cache.put(lib, Path::new("a.flac"), resolved("t3|h|1"));
        let later = now + MISS_RETRY_TTL * 100;
        assert_eq!(
            cache.get(lib, Path::new("a.flac"), false, later),
            Some(&resolved("t3|h|1"))
        );
    }

    #[test]
    fn a_miss_is_kept_for_the_ttl_and_looked_up_again_after_it() {
        let lib = Uuid::from_u128(1);
        let now = Instant::now();
        let mut cache = PriorCache::default();
        cache.put_miss(lib, Path::new("a.flac"), resolved(""), now);
        // Inside the TTL the reports read the miss and do not query.
        assert!(cache.get(lib, Path::new("a.flac"), false, now).is_some());
        let almost = now + MISS_RETRY_TTL - Duration::from_millis(1);
        assert!(cache.get(lib, Path::new("a.flac"), false, almost).is_some());
        // At the TTL the entry is stale: the caller resolves again.
        let due = now + MISS_RETRY_TTL;
        assert!(cache.get(lib, Path::new("a.flac"), false, due).is_none());
        // And a settled answer put after replaces the miss for good.
        cache.put(lib, Path::new("a.flac"), resolved("t1|h|1"));
        assert!(
            cache
                .get(lib, Path::new("a.flac"), false, due + MISS_RETRY_TTL)
                .is_some()
        );
    }

    #[test]
    fn a_refresh_ignores_a_miss_at_once() {
        let lib = Uuid::from_u128(1);
        let now = Instant::now();
        let mut cache = PriorCache::default();
        cache.put_miss(lib, Path::new("a.flac"), resolved(""), now);
        assert!(cache.get(lib, Path::new("a.flac"), true, now).is_none());
        // A miss of another file is not this file's.
        assert!(cache.get(lib, Path::new("b.flac"), false, now).is_none());
    }

    #[test]
    fn the_generation_counter_wraps_instead_of_overflowing() {
        let generation = FeedGeneration::default();
        *generation.lock() = u64::MAX;
        assert_eq!(generation.next(), 0);
    }

    #[test]
    fn an_analysis_of_an_older_generation_is_stale() {
        let generation = FeedGeneration::default();
        let cold = generation.next();
        assert!(generation.is_current(cold));
        // Cold task still running when the upgraded prior starts a second one.
        let upgraded = generation.next();
        assert!(!generation.is_current(cold) && generation.is_current(upgraded));
        // The cold task finishing first or last, it never delivers; the upgraded one does.
        let shared = generation.clone();
        assert!(shared.is_current(upgraded) && !shared.is_current(cold));
        // An item change (a bump with nothing started) makes both stale.
        generation.next();
        assert!(!generation.is_current(upgraded));
    }

    #[test]
    fn one_reading_of_the_controllers_decides_refresh_and_feed_alike() {
        // Unchanged set, same item: nothing to resolve again or to send.
        assert_eq!(
            ControllerSnapshot::new(1, 1, false),
            ControllerSnapshot {
                attached: 1,
                controller_set_changed: false,
                refresh: false
            }
        );
        // A controller attached since the last report: both the refresh and the feed see it.
        let attach = ControllerSnapshot::new(2, 1, false);
        assert!(attach.controller_set_changed && attach.refresh);
        // A controller that left, an item change alone, and both.
        assert!(ControllerSnapshot::new(0, 1, false).controller_set_changed);
        let item = ControllerSnapshot::new(1, 1, true);
        assert!(item.refresh && !item.controller_set_changed);
        assert!(ControllerSnapshot::new(3, 1, true).refresh);
        // The stored count is the snapshot's, so the next report compares against it.
        let next = ControllerSnapshot::new(2, attach.attached, false);
        assert!(!next.controller_set_changed && !next.refresh);
    }

    #[test]
    fn a_delivery_runs_only_for_the_current_generation() {
        let generation = FeedGeneration::default();
        let cold = generation.next();
        let upgraded = generation.next();
        assert_eq!(generation.with_current(cold, || "cold"), None);
        assert_eq!(
            generation.with_current(upgraded, || "upgraded"),
            Some("upgraded")
        );
    }

    #[test]
    fn a_new_generation_waits_for_a_delivery_in_progress() {
        use std::sync::mpsc;
        use std::thread;
        use std::time::Duration;

        let generation = FeedGeneration::default();
        let old = generation.next();
        let (inside_tx, inside_rx) = mpsc::channel();
        let (go_tx, go_rx) = mpsc::channel::<()>();
        let order = Arc::new(Mutex::new(Vec::new()));
        let delivery = {
            let (generation, order) = (generation.clone(), Arc::clone(&order));
            thread::spawn(move || {
                generation.with_current(old, || {
                    inside_tx.send(()).unwrap();
                    go_rx.recv().unwrap();
                    order.lock().unwrap().push("old delivered");
                })
            })
        };
        // The delivery has passed its check and is still delivering.
        inside_rx.recv().unwrap();
        let bump = {
            let (generation, order) = (generation.clone(), Arc::clone(&order));
            thread::spawn(move || {
                let newer = generation.next();
                order.lock().unwrap().push("newer started");
                newer
            })
        };
        thread::sleep(Duration::from_millis(50));
        // The newer generation cannot begin until the old delivery is over.
        assert!(order.lock().unwrap().is_empty());
        go_tx.send(()).unwrap();
        assert!(delivery.join().unwrap().is_some());
        let newer = bump.join().unwrap();
        assert_eq!(
            *order.lock().unwrap(),
            vec!["old delivered", "newer started"]
        );
        // And the old one is stale afterwards: its next delivery is refused.
        assert!(generation.with_current(old, || ()).is_none());
        assert!(generation.is_current(newer));
    }

    #[test]
    fn concurrent_deliveries_never_deliver_a_stale_generation() {
        use std::thread;

        let generation = FeedGeneration::default();
        let delivered = Arc::new(Mutex::new(Vec::new()));
        let mut handles = vec![];
        for _ in 0..8 {
            let (generation, delivered) = (generation.clone(), Arc::clone(&delivered));
            handles.push(thread::spawn(move || {
                for _ in 0..200 {
                    let mine = generation.next();
                    generation.with_current(mine, || {
                        delivered.lock().unwrap().push(mine);
                    });
                }
            }));
        }
        for h in handles {
            h.join().unwrap();
        }
        // Whatever got delivered was current when it ran, so it is strictly increasing.
        let delivered = delivered.lock().unwrap();
        assert!(delivered.windows(2).all(|w| w[0] < w[1]), "{delivered:?}");
    }

    /// A lookup that failed gave the signal alone to the controllers; the retry that comes right
    /// has another key, so the chart goes out again and the analysis still running for the old
    /// prior is dropped when it ends.
    #[test]
    fn a_prior_that_recovers_after_a_failed_lookup_sends_the_chart_again() {
        let lib = Uuid::from_u128(1);
        let path = Path::new("/m/a.flac");
        let t0 = Instant::now();
        let mut cache = PriorCache::default();
        let generation = FeedGeneration::default();

        // The first lookup failed: a miss with no key, sent to the controllers.
        cache.put_miss(lib, path, resolved(""), t0);
        let first = cache.get(lib, path, false, t0).unwrap().clone();
        let mut fed = None;
        assert!(prior_key_changed(fed.as_deref(), &first));
        fed = Some(first.prior_key.clone());
        let old = generation.next();
        // The same miss on the next reports changes nothing.
        let again = cache
            .get(lib, path, false, t0 + Duration::from_secs(1))
            .unwrap();
        assert!(!prior_key_changed(fed.as_deref(), again));

        // After the retry time the lookup is made again, and now it has a key.
        assert!(cache.get(lib, path, false, t0 + MISS_RETRY_TTL).is_none());
        cache.put(lib, path, resolved("t3|abc|10"));
        let kept = cache.get(lib, path, false, t0 + MISS_RETRY_TTL).unwrap();
        assert!(prior_key_changed(fed.as_deref(), kept));
        fed = Some(kept.prior_key.clone());
        let new = generation.next();
        assert!(!prior_key_changed(fed.as_deref(), kept));

        // The analysis of the old prior ends now and is not delivered; the new one is.
        assert_eq!(generation.with_current(old, || "stale"), None);
        assert_eq!(generation.with_current(new, || "fresh"), Some("fresh"));
    }

    #[test]
    fn an_answer_without_a_key_or_with_a_failed_tone_read_is_not_settled() {
        assert!(answer_settled("t3|abc|10", true));
        assert!(!answer_settled("", true));
        assert!(!answer_settled("t3|abc|10", false));
    }
}
