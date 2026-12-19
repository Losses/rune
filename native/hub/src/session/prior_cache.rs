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

/// The resolved prior of one file of one library.
#[derive(Default)]
pub(super) struct PriorCache {
    entry: Option<(Uuid, PathBuf, ResolvedPrior)>,
}

impl PriorCache {
    /// The kept prior of `path` in `library`, unless `refresh` asks for a new one.
    pub fn get(&self, library: Uuid, path: &Path, refresh: bool) -> Option<&ResolvedPrior> {
        if refresh {
            return None;
        }
        self.entry
            .as_ref()
            .filter(|(l, p, _)| *l == library && p == path)
            .map(|(_, _, resolved)| resolved)
    }

    pub fn put(&mut self, library: Uuid, path: &Path, resolved: ResolvedPrior) {
        self.entry = Some((library, path.to_path_buf(), resolved));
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
        *guard += 1;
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
        let mut cache = PriorCache::default();
        assert!(cache.get(lib, Path::new("a.flac"), false).is_none());
        cache.put(lib, Path::new("a.flac"), resolved("t3|h|1"));
        assert_eq!(
            cache.get(lib, Path::new("a.flac"), false),
            Some(&resolved("t3|h|1"))
        );
        // Another file, or the same path in another library: not the kept one.
        assert!(cache.get(lib, Path::new("b.flac"), false).is_none());
        assert!(
            cache
                .get(Uuid::from_u128(2), Path::new("a.flac"), false)
                .is_none()
        );
    }

    #[test]
    fn a_refresh_ignores_what_is_kept_and_a_new_put_replaces_it() {
        let lib = Uuid::from_u128(1);
        let mut cache = PriorCache::default();
        cache.put(lib, Path::new("a.flac"), resolved("t3|h|1"));
        assert!(cache.get(lib, Path::new("a.flac"), true).is_none());
        // The semantic row came after the cold resolve: the controller attach resolves again.
        cache.put(lib, Path::new("a.flac"), resolved("t1|h|1|full_285d"));
        assert_eq!(
            cache.get(lib, Path::new("a.flac"), false),
            Some(&resolved("t1|h|1|full_285d"))
        );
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
}
