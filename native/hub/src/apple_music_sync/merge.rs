//! The three-way merges a sync makes, of likes, of a playlist's songs and of its name and group,
//! without Apple or the disk. Each compares what each side holds now with what both held at the
//! last sync, the base: a side that changed since wins over one that did not, and where both
//! changed, Rune does, as far as Apple's API lets a change of Rune be written. A song is named by
//! its song key (see `SongKeys`), so a library copy and its catalog song are one song.

use std::collections::{HashMap, HashSet};

use super::state::PlaylistBase;

/// How a song stands on Apple Music.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum AppleRating {
    Liked,
    /// The user dislikes it, which no sync ever removes.
    Disliked,
    Unrated,
}

/// How a song stands in Rune's likes: the decision made last under any of its keys, if any.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum RuneLike {
    Liked,
    /// Unliked in Rune, which Rune notes as a decision of the user's.
    Unliked,
    /// Rune never heard of the song.
    Unknown,
}

/// What a sync does about the like of one song.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum LikeAction {
    Nothing,
    LikeInRune,
    UnlikeInRune,
    /// `PUT` a rating of `1` on Apple.
    LikeOnApple,
    /// `DELETE` the like on Apple, which is only ever asked for a song Apple has liked.
    UnlikeOnApple,
}

/// What to do about the like of a song, liked at the last sync as `base` says, or None when no
/// sync of the likes was made yet, which joins both sides: Apple's likes come into Rune, Rune's
/// go to Apple, and a song liked on Apple that Rune unliked is unliked on Apple, as Rune wins.
/// Since the last sync, a side that changed is followed by the other; when both did they agree,
/// as a like is either on or off. Rune changed a song only when its likes hold a decision about
/// it: a song Rune has no entry of, as one whose key changed, did not change.
///
/// A dislike on Apple is the user's own and is never written over: it counts as not liked, a
/// song Apple dislikes is never liked there nor unliked, and a like Rune has of it stays in Rune
/// only (see `kept_from_dislike`).
pub(crate) fn like_action(base: Option<bool>, rune: RuneLike, apple: AppleRating) -> LikeAction {
    let liked_on_apple = apple == AppleRating::Liked;
    let Some(base) = base else {
        return match (rune, apple) {
            (RuneLike::Unliked, AppleRating::Liked) => LikeAction::UnlikeOnApple,
            (RuneLike::Unknown, AppleRating::Liked) => LikeAction::LikeInRune,
            (RuneLike::Liked, AppleRating::Unrated) => LikeAction::LikeOnApple,
            _ => LikeAction::Nothing,
        };
    };
    let liked_in_rune = liked_in_rune(Some(base), rune);
    match (liked_in_rune == base, liked_on_apple == base) {
        // Apple alone changed.
        (true, false) if liked_on_apple => LikeAction::LikeInRune,
        // Apple went from a like to a dislike: the like Rune holds stays in Rune.
        (true, false) if apple == AppleRating::Disliked => LikeAction::Nothing,
        (true, false) => LikeAction::UnlikeInRune,
        // Rune alone changed.
        (false, true) if liked_in_rune && apple == AppleRating::Unrated => LikeAction::LikeOnApple,
        (false, true) if liked_on_apple => LikeAction::UnlikeOnApple,
        _ => LikeAction::Nothing,
    }
}

/// Whether Rune likes the song: as its likes decided, or as the last sync left it when they
/// hold no decision about it.
fn liked_in_rune(base: Option<bool>, rune: RuneLike) -> bool {
    match rune {
        RuneLike::Liked => true,
        RuneLike::Unliked => false,
        RuneLike::Unknown => base.unwrap_or(false),
    }
}

/// Whether Rune keeps a like of a song Apple dislikes in Rune only: nothing is written either
/// way, and the summary tells the user.
pub(crate) fn kept_from_dislike(base: Option<bool>, rune: RuneLike, apple: AppleRating) -> bool {
    apple == AppleRating::Disliked
        && liked_in_rune(base, rune)
        && like_action(base, rune, apple) == LikeAction::Nothing
}

/// Whether the song is liked by both sides once `action` was done, which is the base of the next
/// sync; when doing it failed, the side it was to change still holds what it held, and the base
/// is that, so the next sync does it again. A song left alone is liked by both only when both
/// like it: a like Rune keeps of a song Apple dislikes is not, so the next sync leaves it alone
/// too.
pub(crate) fn liked_after(
    base: Option<bool>,
    action: LikeAction,
    done: bool,
    rune: RuneLike,
    apple: AppleRating,
) -> bool {
    let liked_in_rune = liked_in_rune(base, rune);
    let liked_on_apple = apple == AppleRating::Liked;
    match (action, done) {
        (LikeAction::Nothing, _) => liked_in_rune && liked_on_apple,
        (LikeAction::LikeInRune | LikeAction::LikeOnApple, true) => true,
        (LikeAction::UnlikeInRune | LikeAction::UnlikeOnApple, true) => false,
        (LikeAction::LikeInRune | LikeAction::UnlikeInRune, false) => liked_in_rune,
        (LikeAction::LikeOnApple | LikeAction::UnlikeOnApple, false) => liked_on_apple,
    }
}

/// An entry of a playlist's songs once merged.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Merged {
    /// The Rune entry at this index of the entries merged, kept as it is.
    Kept(usize),
    /// A song that came from Apple, at this index of Apple's songs.
    Pulled(usize),
}

/// What merging a playlist's songs comes to.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct TrackMerge {
    /// The Rune playlist's entries from now on, in order.
    pub(crate) rune: Vec<Merged>,
    /// The Rune entries to append to the Apple playlist, by their index, in order.
    pub(crate) push: Vec<usize>,
    /// Songs that came from Apple.
    pub(crate) pulled: usize,
    /// Rune entries removed, or moved, as Apple removed or moved them.
    pub(crate) removed: usize,
    /// Songs Rune removed since the last sync that Apple keeps.
    pub(crate) local_removals: usize,
    /// Whether Rune moved songs since the last sync, which Apple keeps where they were.
    pub(crate) local_reorder: bool,
    /// Songs Rune added since the last sync to a playlist Apple does not let the user change.
    pub(crate) read_only_adds: usize,
    /// The Rune entries, by index, of those songs, which stay in Rune alone: the base leaves them
    /// out, so no removal Apple makes is ever taken for one of them (see `SongsPlan::noted`).
    pub(crate) local: Vec<usize>,
    /// The songs Apple removed since the last sync that Rune does not remove yet, one key for
    /// each copy, as which entry Apple removed cannot be told while one appended of the song
    /// waits for Apple to show it: they are noted as such, so a later sync removes them (see
    /// `PlaylistBase::apple_removed`).
    pub(crate) deferred: Vec<String>,
    /// The Rune entries, by index, those removals may be of: those Rune held as Apple removed
    /// the songs, and not those it added since.
    pub(crate) deferred_from: Vec<usize>,
}

#[cfg(test)]
impl TrackMerge {
    /// Whether the entries of the Rune playlist, `entries` long, change.
    pub(crate) fn changes_rune(&self, entries: usize) -> bool {
        self.rune.len() != entries
            || self
                .rune
                .iter()
                .enumerate()
                .any(|(at, merged)| *merged != Merged::Kept(at))
    }
}

/// Counts of each key.
fn counts<'a>(keys: impl IntoIterator<Item = &'a String>) -> HashMap<&'a str, usize> {
    let mut counts = HashMap::new();
    for key in keys {
        *counts.entry(key.as_str()).or_default() += 1;
    }
    counts
}

/// The positions of `keys` past the first `before[key]` occurrences of each key: the occurrences
/// `keys` has more of than `before`, which count as added. The later occurrences of a key count
/// as the added ones.
fn added_positions(keys: &[String], before: &HashMap<&str, usize>) -> Vec<usize> {
    let mut seen: HashMap<&str, usize> = HashMap::new();
    keys.iter()
        .enumerate()
        .filter(|(_, key)| {
            let seen = seen.entry(key.as_str()).or_default();
            *seen += 1;
            *seen > before.get(key.as_str()).copied().unwrap_or_default()
        })
        .map(|(at, _)| at)
        .collect()
}

/// How many copies of each song Apple held at the last sync beyond those Rune held then that
/// Apple held too, `awaiting` being those Rune held then that were appended and Apple did not
/// show yet: the copies Rune removed before, which Apple's API cannot remove, or did not take
/// back.
fn drift_counts<'a>(
    base_apple: &HashMap<&'a str, usize>,
    base_rune: &HashMap<&str, usize>,
    awaiting: &HashMap<&str, usize>,
) -> HashMap<&'a str, usize> {
    let on_apple = |key: &str| {
        base_rune
            .get(key)
            .copied()
            .unwrap_or_default()
            .saturating_sub(awaiting.get(key).copied().unwrap_or_default())
    };
    removed_counts(
        base_apple,
        &base_apple.keys().map(|key| (*key, on_apple(key))).collect(),
    )
}

/// How many occurrences `before` has of each key that `after` lacks.
fn removed_counts<'a>(
    before: &HashMap<&'a str, usize>,
    after: &HashMap<&str, usize>,
) -> HashMap<&'a str, usize> {
    before
        .iter()
        .filter_map(|(key, count)| {
            let gone = count.saturating_sub(after.get(key).copied().unwrap_or_default());
            (gone > 0).then_some((*key, gone))
        })
        .collect()
}

/// The keys of `keys` that `other` holds too, as many of each as both hold, in order: the songs
/// two lists share, whose order tells whether they were moved.
fn shared_order<'a>(keys: &'a [String], other: &HashMap<&str, usize>) -> Vec<&'a str> {
    let mut left = other.clone();
    keys.iter()
        .filter_map(|key| {
            let count = left.get_mut(key.as_str())?;
            (*count > 0).then(|| {
                *count -= 1;
                key.as_str()
            })
        })
        .collect()
}

/// What an entry of a Rune playlist was at the last sync, as its occurrence tells.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Was {
    /// Rune held it: Apple held it too, or Rune alone did, as drift.
    Held,
    /// Rune held it, and a sync appended it to Apple, which does not show it yet.
    Sent,
    /// Rune did not hold it: Rune added it since.
    Added,
    /// Rune held it, and it may be one a sync appended that Apple does not show yet, which entry
    /// is not known (see `PlaylistBase::appended_maybe`): no removal Apple makes takes it until
    /// Apple shows the songs of those entries.
    Maybe,
    /// Rune added it before, and it stays in Rune alone, as Apple did not let a sync append it
    /// (see `PlaylistBase::rune_local`): no removal Apple makes takes it, no copy Apple adds
    /// stands for it, and it is appended once Apple lets it be.
    Local,
}

/// What a sync knows of the entries of a Rune playlist by their occurrences (see `Was`).
#[derive(Clone, Copy, Debug)]
pub(crate) struct Occurrences<'a> {
    /// What each entry was, in order.
    pub(crate) was: &'a [Was],
    /// The songs appended that Apple does not show yet whose entries are not known, one key for
    /// each: of such a song, the entries that may be theirs are told as `Was::Maybe`, and what
    /// Apple removes that the other entries Rune held cannot answer waits.
    pub(crate) unknown: &'a [String],
    /// The songs of the entries appended that Apple does not show yet that Rune held at the last
    /// sync, one key for each, of those whose entries are known: not those Rune removed at a sync
    /// before.
    pub(crate) sent_held: &'a [String],
    /// Which entries the removals Rune owes Apple (see `TrackMerge::deferred`) may be of, in
    /// order; None when that is not known, and any entry Rune held may be.
    pub(crate) owed_from: Option<&'a [bool]>,
    /// The songs of the entries Rune removed since that the removals it owes may be of, one key
    /// for each: each answers one of them first.
    pub(crate) owed_answered: &'a [String],
    /// The songs of the entries Rune removed since that Apple never held: appended and not shown
    /// yet, or Rune's alone (see `Was::Local`). Each answers a removal owed of its song once the
    /// removals Apple made since are answered, as the user removed it.
    pub(crate) removed_unseen: &'a [String],
}

/// Merges the songs of a playlist as `merge_tracks_with` does, with what each Rune entry was,
/// `held` telling whether Rune held it at the last sync, and nothing appended that Apple does not
/// show.
#[cfg(test)]
pub(crate) fn merge_tracks(
    base: Option<(&[String], &[String])>,
    apple: &[String],
    rune: &[String],
    held: Option<&[bool]>,
    can_edit: bool,
) -> TrackMerge {
    let was: Option<Vec<Was>> = held.map(|held| {
        held.iter()
            .map(|held| if *held { Was::Held } else { Was::Added })
            .collect()
    });
    let occurrences = was.as_deref().map(|was| Occurrences {
        was,
        unknown: &[],
        sent_held: &[],
        owed_from: None,
        owed_answered: &[],
        removed_unseen: &[],
    });
    merge_tracks_with(base, apple, rune, occurrences, &[], &[], can_edit)
}

/// Merges the songs of a playlist bound on both sides, given by song key: `apple` as Apple has
/// them, `rune` as the Rune playlist has them, and, unless they are bound for the first time,
/// `base`, what each side held at the last sync, Apple's then Rune's. Apple's API can only append
/// songs to a playlist the user can change (`can_edit`), so a song Rune removed or moved stays
/// where it is on Apple and in Rune's merged songs, which is drift the summary counts.
/// `awaiting` are the songs a sync appended that Apple does not show yet (see
/// `PlaylistBase::confirm_appended`), and `owed` those Apple removed before that Rune did not
/// remove yet (see `TrackMerge::deferred`), which count as removed on Apple since.
///
/// Bound for the first time, the sides are joined: what Apple holds that Rune lacks is appended
/// in Rune, and what Rune holds that Apple lacks is appended on Apple. Otherwise, while Rune has
/// held what Apple holds since the last sync, Rune takes Apple's songs as they are, in Apple's
/// order. Else Rune keeps its songs in its order, and takes what Apple removed and added since the
/// last sync, but for as many of a song as Rune removed itself, before the last sync or since;
/// what Rune added since that Apple lacks is appended on Apple. A copy Rune appended and removed
/// before Apple showed it is no copy Apple added once Apple shows it (see
/// `PlaylistBase::confirm_appended_at`), and stays on Apple alone. What each entry was is told
/// by its occurrence, when `occurrences` are known (see `merge_by_occurrence`), else by the
/// counts of each song (see `merge_by_count`).
pub(crate) fn merge_tracks_with(
    base: Option<(&[String], &[String])>,
    apple: &[String],
    rune: &[String],
    occurrences: Option<Occurrences<'_>>,
    awaiting: &[String],
    owed: &[String],
    can_edit: bool,
) -> TrackMerge {
    let Some((base_apple, base_rune)) = base else {
        return merge_joined(apple, rune, can_edit);
    };
    // What Apple removed before and Rune did not yet counts as held by Apple at the last sync.
    let held_apple: Vec<String> = base_apple.iter().chain(owed).cloned().collect();
    let base = (held_apple.as_slice(), base_rune);
    match occurrences {
        // Which entry of a song Apple shows, and which it may show later, cannot be told: no
        // entry of such a song is removed meanwhile.
        None => merge_by_count(
            base,
            apple,
            rune,
            &counts(awaiting),
            &counts(owed),
            can_edit,
        ),
        Some(occurrences) => merge_by_occurrence(
            base,
            apple,
            rune,
            occurrences,
            awaiting,
            &counts(owed),
            can_edit,
        ),
    }
}

/// Merges a playlist bound for the first time: each side gets what it lacks.
fn merge_joined(apple: &[String], rune: &[String], can_edit: bool) -> TrackMerge {
    let mut merged: Vec<Merged> = (0..rune.len()).map(Merged::Kept).collect();
    let pulled = added_positions(apple, &counts(rune));
    merged.extend(pulled.iter().map(|at| Merged::Pulled(*at)));
    let missing = added_positions(rune, &counts(apple));
    let (push, local) = if can_edit {
        (missing, Vec::new())
    } else {
        (Vec::new(), missing)
    };
    TrackMerge {
        rune: merged,
        push,
        pulled: pulled.len(),
        read_only_adds: local.len(),
        local,
        ..TrackMerge::default()
    }
}

/// The merge of a playlist whose sides are as the last sync left them, or of one that held on
/// Rune's side just what Apple held, which takes Apple's songs in Apple's order, keeping the
/// entries of the songs Rune has; None for any other.
fn merge_unchanged(
    (base_apple, base_rune): (&[String], &[String]),
    apple: &[String],
    rune: &[String],
    awaiting: &HashMap<&str, usize>,
    owing: bool,
) -> Option<TrackMerge> {
    // Not while Rune owes Apple a removal: what Apple held is told by its songs and those owed,
    // and a song Apple added since may read as one owed.
    if owing {
        return None;
    }
    if apple == base_apple && rune == base_rune {
        return Some(TrackMerge {
            rune: (0..rune.len()).map(Merged::Kept).collect(),
            ..TrackMerge::default()
        });
    }
    if rune != base_rune || rune != base_apple || !awaiting.is_empty() {
        return None;
    }
    let mut unused: HashMap<&str, Vec<usize>> = HashMap::new();
    for (at, key) in rune.iter().enumerate().rev() {
        unused.entry(key.as_str()).or_default().push(at);
    }
    let mut pulled = 0;
    let merged: Vec<Merged> = apple
        .iter()
        .enumerate()
        .map(
            |(at, key)| match unused.get_mut(key.as_str()).and_then(Vec::pop) {
                Some(entry) => Merged::Kept(entry),
                None => {
                    pulled += 1;
                    Merged::Pulled(at)
                }
            },
        )
        .collect();
    let removed = unused.values().map(Vec::len).sum();
    Some(TrackMerge {
        rune: merged,
        pulled,
        removed,
        ..TrackMerge::default()
    })
}

/// What both ways of merging share once they know which entries Rune keeps: the songs Apple added
/// since, beyond what it held at the last sync but those it removed before that Rune owes
/// (`owed`), pulled into Rune while Rune keeps fewer of the song than Apple holds; the counts of
/// drift; and the merge.
#[allow(clippy::too_many_arguments)]
fn merge_rest(
    (base_apple, base_rune): (&[String], &[String]),
    apple: &[String],
    rune: &[String],
    removing: &HashSet<usize>,
    alone: &HashSet<usize>,
    rune_removed: &HashMap<&str, usize>,
    owed: &HashMap<&str, usize>,
    push: Vec<usize>,
    deferred: Vec<String>,
    can_edit: bool,
) -> TrackMerge {
    let apple_counts = counts(apple);
    // Apple removed those owed before: none stands for a copy it holds now.
    let mut held_before = counts(base_apple);
    for (key, owe) in owed {
        if let Some(held) = held_before.get_mut(key) {
            *held = held.saturating_sub(*owe);
        }
    }
    let mut merged: Vec<Merged> = (0..rune.len())
        .filter(|at| !removing.contains(at))
        .map(Merged::Kept)
        .collect();
    // The entries that stay in Rune alone stand for no copy Apple holds either.
    let mut holds: HashMap<&str, usize> = HashMap::new();
    for at in (0..rune.len()).filter(|at| !removing.contains(at) && !alone.contains(at)) {
        *holds.entry(rune[at].as_str()).or_default() += 1;
    }
    // The entries kept for removals put off stand for no copy Apple holds.
    for key in &deferred {
        if let Some(held) = holds.get_mut(key.as_str()) {
            *held = held.saturating_sub(1);
        }
    }
    // A copy Rune removed of a song is no reason to refuse one Apple added: each side changed
    // what it did.
    let mut pulled = 0;
    for at in added_positions(apple, &held_before) {
        let key = apple[at].as_str();
        let held = holds.entry(key).or_default();
        if *held >= apple_counts[key] {
            continue;
        }
        *held += 1;
        merged.push(Merged::Pulled(at));
        pulled += 1;
    }
    let (push, local) = if can_edit {
        (push, Vec::new())
    } else {
        (Vec::new(), push)
    };
    // Songs Rune removed since the last sync that Apple still holds: not those Apple removed too.
    let apple_gone = removed_counts(&counts(base_apple), &apple_counts);
    let local_removals = rune_removed
        .iter()
        .map(|(key, gone)| {
            gone.saturating_sub(apple_gone.get(key).copied().unwrap_or_default())
                .min(apple_counts.get(key).copied().unwrap_or_default())
        })
        .sum();
    // The songs Rune and its base share, in Rune's order and in the base's.
    let local_reorder =
        shared_order(rune, &counts(base_rune)) != shared_order(base_rune, &counts(rune));
    TrackMerge {
        rune: merged,
        push,
        pulled,
        removed: removing.len(),
        local_removals,
        local_reorder,
        read_only_adds: local.len(),
        local,
        deferred,
        deferred_from: Vec::new(),
    }
}

/// Merges a playlist as `merge_tracks_with` does, the entries told apart by the counts of each
/// song alone, as a state kept before the occurrences were noted is: what Apple removed since,
/// but for as many of the song as Rune removed itself, before the last sync (which Apple still
/// held then) or since, never below what Apple holds of it, and never more than Rune still holds
/// of what it held, is owed (see `TrackMerge::deferred`), as which entries it is of cannot be
/// told, and no entry is removed on a guess. The later copies of a song count as those Rune
/// added, to append; which entries those are is not noted (see `SongsPlan::noted`).
fn merge_by_count(
    base: (&[String], &[String]),
    apple: &[String],
    rune: &[String],
    deferred: &HashMap<&str, usize>,
    owed: &HashMap<&str, usize>,
    can_edit: bool,
) -> TrackMerge {
    // Only while nothing changed: whether Rune holds the entries it held, rather than others of
    // the same songs, cannot be told by their counts.
    if let Some(merge) = merge_unchanged(base, apple, rune, deferred, true) {
        return merge;
    }
    let (base_apple, base_rune) = base;
    let (apple_counts, rune_counts) = (counts(apple), counts(rune));
    let base_rune_counts = counts(base_rune);
    let rune_removed = removed_counts(&base_rune_counts, &rune_counts);
    // Which of the entries Rune held at the last sync were appended and not shown yet cannot be
    // told: none counts as such.
    let drift = drift_counts(&counts(base_apple), &base_rune_counts, &HashMap::new());
    let mut apple_removed = removed_counts(&counts(base_apple), &apple_counts);
    for (key, left) in &mut apple_removed {
        // Apple's removals count as those of the copies Rune removed before first, then of
        // those it removed since.
        let rune_gone = rune_removed.get(key).copied().unwrap_or_default();
        let drift = drift.get(key).copied().unwrap_or_default();
        let above_apple = rune_counts
            .get(key)
            .copied()
            .unwrap_or_default()
            .saturating_sub(apple_counts.get(key).copied().unwrap_or_default());
        let based_left = base_rune_counts
            .get(key)
            .copied()
            .unwrap_or_default()
            .saturating_sub(rune_gone);
        *left = left
            .saturating_sub(rune_gone + drift)
            .min(above_apple)
            .min(based_left);
    }
    // Every removal is owed, of any entry of its song.
    let held_off = defer(&mut apple_removed, |_| true);
    let removing = HashSet::new();
    let deferred_from: Vec<usize> = (0..rune.len())
        .filter(|at| held_off.contains(&rune[*at]))
        .collect();
    // What Rune added since the last sync, unless Apple holds as many of the song already.
    let added: HashSet<usize> = added_positions(rune, &base_rune_counts)
        .into_iter()
        .collect();
    // The entries kept for removals put off stand for no copy Apple holds, nor one to append.
    let mut on_apple = apple_counts.clone();
    for key in &held_off {
        *on_apple.entry(key.as_str()).or_default() += 1;
    }
    let mut in_rune: HashMap<&str, usize> = HashMap::new();
    let mut push = Vec::new();
    for (at, key) in rune.iter().enumerate() {
        *in_rune.entry(key.as_str()).or_default() += 1;
        if !added.contains(&at) {
            continue;
        }
        let apple_has = on_apple.entry(key.as_str()).or_default();
        if *apple_has >= in_rune[key.as_str()] {
            continue;
        }
        *apple_has += 1;
        push.push(at);
    }
    TrackMerge {
        deferred_from,
        ..merge_rest(
            base,
            apple,
            rune,
            &removing,
            &HashSet::new(),
            &rune_removed,
            owed,
            push,
            held_off,
            can_edit,
        )
    }
}

/// Takes the removals of `apple_removed` of the songs `deferred` tells out of it, and answers
/// them, one key for each copy (see `TrackMerge::deferred`).
fn defer(apple_removed: &mut HashMap<&str, usize>, deferred: impl Fn(&str) -> bool) -> Vec<String> {
    let mut held_off = Vec::new();
    for (key, left) in apple_removed.iter_mut() {
        if deferred(key) {
            held_off.extend(std::iter::repeat_n((*key).to_owned(), *left));
            *left = 0;
        }
    }
    held_off.sort_unstable();
    held_off
}

/// Merges a playlist as `merge_tracks_with` does, each entry told by its occurrence (see `Was`).
/// While Rune holds just the entries it held, and none waits for Apple to show it, a playlist as
/// the last sync left it, or one that held on Rune's side just what Apple held, merges as
/// `merge_unchanged` does. Else:
///
/// - Rune removed of a song as many of the entries it held as it holds no longer.
/// - Of what Apple removed since, but for as many of the song as Rune removed itself, before the
///   last sync (which Apple still held then) or since, and never below what Apple holds of it,
///   Rune removes the entries it held that Apple held too, first to last: never one it added,
///   nor one appended that Apple does not show yet, which Apple did not remove, nor one that may
///   be such (see `Occurrences::unknown`): what those entries alone could answer waits, noted as
///   `TrackMerge::deferred`.
/// - Of the entries Rune added, as many of each song go to Apple as Rune keeps beyond what Apple
///   holds and may show yet (`awaiting`), first to last.
fn merge_by_occurrence(
    base: (&[String], &[String]),
    apple: &[String],
    rune: &[String],
    occurrences: Occurrences<'_>,
    awaiting: &[String],
    owed: &HashMap<&str, usize>,
    can_edit: bool,
) -> TrackMerge {
    let owing = !owed.is_empty();
    let owed_from = |at: usize| {
        occurrences
            .owed_from
            .is_none_or(|owed_from| owed_from.get(at).copied().unwrap_or(false))
    };
    let was = |at: usize| occurrences.was.get(at).copied().unwrap_or(Was::Added);
    let awaiting = counts(awaiting);
    // Which entry of such a song Apple shows, and which it may show later, cannot be told.
    let unknown = counts(occurrences.unknown);
    if (0..rune.len()).all(|at| was(at) == Was::Held)
        && let Some(merge) = merge_unchanged(base, apple, rune, &unknown, owing)
    {
        return merge;
    }
    let (base_apple, base_rune) = base;
    let (apple_counts, rune_counts) = (counts(apple), counts(rune));
    let held_counts = counts(
        rune.iter()
            .enumerate()
            .filter(|(at, _)| !matches!(was(*at), Was::Added | Was::Local))
            .map(|(_, key)| key),
    );
    let rune_removed = removed_counts(&counts(base_rune), &held_counts);
    // Of the entries Rune removed, those appended that Apple does not show yet were never
    // Apple's: their removal answers none of Apple's.
    let sent_now = counts(
        rune.iter()
            .enumerate()
            .filter(|(at, _)| was(*at) == Was::Sent)
            .map(|(_, key)| key),
    );
    // The entries appended that Apple does not show yet that Rune held at the last sync, of
    // those known.
    let sent_held = counts(occurrences.sent_held);
    let drift = drift_counts(&counts(base_apple), &counts(base_rune), &sent_held);
    let base_apple_counts = counts(base_apple);
    let answered = counts(occurrences.owed_answered);
    let unseen_gone = counts(occurrences.removed_unseen);
    let count_of = |counts: &HashMap<&str, usize>, key: &str| counts.get(key).copied().unwrap_or(0);
    // What Rune owes of Apple's removals stays owed: which of the entries it may be of Apple
    // removed cannot be told, even once Apple shows the songs appended, and no entry is removed
    // on a guess. Rune removing an entry of the song itself answers it, and nothing is owed of
    // entries Rune holds none of.
    let candidates = |key: &str| {
        (0..rune.len())
            .filter(|at| {
                rune[*at] == key && owed_from(*at) && matches!(was(*at), Was::Held | Was::Maybe)
            })
            .count()
    };
    let mut owe_now: HashMap<&str, usize> = HashMap::new();
    let mut apple_removed: HashMap<&str, usize> = HashMap::new();
    for key in base_apple_counts.keys().copied() {
        let owed_of = count_of(owed, key);
        // What Apple removed since, but what it removed before, which Rune owes; but for the
        // copies Rune removed before the last sync.
        let held_then = count_of(&base_apple_counts, key).saturating_sub(owed_of);
        let since = held_then.saturating_sub(count_of(&apple_counts, key));
        let fresh = since.saturating_sub(count_of(&drift, key));
        let sent_removed = count_of(&sent_held, key).saturating_sub(count_of(&sent_now, key));
        // The entries Rune removed since that Apple held: those a removal owed may be of, and the
        // others, each of which stands for a copy Apple holds.
        let gone = count_of(&rune_removed, key).saturating_sub(sent_removed);
        let candidates_gone = count_of(&answered, key).min(gone);
        let others_gone = gone - candidates_gone;
        // A copy both sides removed is one removal: the others Rune removed answer Apple's
        // removals since first. An entry a removal owed may be of stands for a copy Apple holds
        // only beyond the other entries Rune held: those answer Apple's removals next, then
        // what Rune owes. Each answers one alone.
        let others_answering = fresh.min(others_gone);
        let others_held = (0..rune.len())
            .filter(|at| rune[*at] == key && was(*at) == Was::Held && !owed_from(*at))
            .count()
            + others_gone;
        let candidates_answering = (fresh - others_answering)
            .min(candidates_gone)
            .min(held_then.saturating_sub(others_held));
        let answered_owed = owed_of.min(candidates_gone - candidates_answering);
        // What Rune removed beyond, and what it removed that Apple never held, answers what it
        // owes, whichever entry it was, as the user removed it.
        let beyond = (others_gone - others_answering)
            + (candidates_gone - candidates_answering - answered_owed)
            + count_of(&unseen_gone, key);
        let answering = others_answering + candidates_answering;
        let owe = (owed_of - answered_owed)
            .saturating_sub(beyond)
            .min(candidates(key));
        let above_apple = count_of(&rune_counts, key)
            .saturating_sub(count_of(&apple_counts, key))
            .saturating_sub(owe);
        owe_now.insert(key, owe);
        apple_removed.insert(key, (fresh - answering).min(above_apple));
    }
    // What Apple removed since is removed from the entries Rune held, first to last: never one
    // that may be appended and not shown yet, nor one a removal owed may be of, as which of
    // those Apple holds cannot be told.
    let owing_of = |key: &str| owe_now.get(key).is_some_and(|owe| *owe > 0);
    let mut removing = HashSet::new();
    for (at, key) in rune.iter().enumerate() {
        if was(at) == Was::Held
            && !(owing_of(key) && owed_from(at))
            && let Some(left) = apple_removed.get_mut(key.as_str())
            && *left > 0
        {
            *left -= 1;
            removing.insert(at);
        }
    }
    // Put off, what is owed, and what is left of a song whose entries may be appended: the
    // former may be of the entries it was before, the latter of those that may be appended.
    let mut held_off: Vec<String> = Vec::new();
    for (key, owe) in &owe_now {
        let left = if unknown.contains_key(key) || *owe > 0 {
            count_of(&apple_removed, key)
        } else {
            0
        };
        held_off.extend(std::iter::repeat_n((*key).to_owned(), owe + left));
    }
    held_off.sort_unstable();
    let fresh = |key: &str| {
        (unknown.contains_key(key) || owing_of(key))
            && apple_removed.get(key).is_some_and(|left| *left > 0)
    };
    let deferred_from: Vec<usize> = (0..rune.len())
        .filter(|at| {
            let key = rune[*at].as_str();
            !removing.contains(at)
                && (owing_of(key) && owed_from(*at) && matches!(was(*at), Was::Held | Was::Maybe)
                    || fresh(key) && matches!(was(*at), Was::Held | Was::Maybe))
        })
        .collect();
    let mut wanted: HashMap<&str, usize> = HashMap::new();
    for at in (0..rune.len()).filter(|at| !removing.contains(at) && was(*at) != Was::Local) {
        *wanted.entry(rune[at].as_str()).or_default() += 1;
    }
    // The entries kept for removals put off stand for no copy Apple holds, nor one to append.
    for (key, wanted) in &mut wanted {
        let on_apple = apple_counts.get(key).copied().unwrap_or_default()
            + awaiting.get(key).copied().unwrap_or_default()
            + held_off.iter().filter(|off| *off == key).count();
        *wanted = wanted.saturating_sub(on_apple);
    }
    // And every entry that stays in Rune alone, which stands for no copy of Apple's.
    let mut push = Vec::new();
    for (at, key) in rune.iter().enumerate() {
        if was(at) == Was::Local {
            push.push(at);
        } else if was(at) == Was::Added
            && let Some(left) = wanted.get_mut(key.as_str())
            && *left > 0
        {
            *left -= 1;
            push.push(at);
        }
    }
    let alone: HashSet<usize> = (0..rune.len())
        .filter(|at| was(*at) == Was::Local)
        .collect();
    TrackMerge {
        deferred_from,
        ..merge_rest(
            base,
            apple,
            rune,
            &removing,
            &alone,
            &rune_removed,
            owed,
            push,
            held_off,
            can_edit,
        )
    }
}

/// What a sync makes of the songs of a playlist bound on both sides, by song key (see
/// `plan_songs`).
pub(crate) struct SongsPlan {
    pub(crate) merge: TrackMerge,
    /// The songs the last sync appended that Apple does not show yet.
    pub(crate) unconfirmed: Vec<String>,
    /// The occurrences of their entries: an empty one where it is not known.
    unconfirmed_occurrences: Vec<String>,
    /// The occurrences of the entries that may be those of the songs among them whose own are
    /// not known (see `Was::Maybe`); None when the merge went by the counts of each song alone,
    /// and any entry Rune keeps of such a song may be.
    maybe: Option<Vec<String>>,
    /// The occurrences of the entries that stayed in Rune alone at the last sync (see
    /// `Was::Local`).
    local_before: Vec<String>,
    /// What Apple held at the last sync, with the songs appended that it shows now; None for a
    /// playlist bound for the first time.
    pub(crate) confirmed: Option<Vec<String>>,
}

/// What a base notes of the songs of a playlist (see `PlaylistBase`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct NotedSongs {
    pub(crate) apple_tracks: Vec<String>,
    pub(crate) apple_removed: Vec<String>,
    pub(crate) apple_removed_from: Vec<String>,
    pub(crate) rune_tracks: Vec<String>,
    pub(crate) rune_occurrences: Vec<String>,
    pub(crate) appended: Vec<String>,
    pub(crate) appended_occurrences: Vec<String>,
    pub(crate) appended_maybe: Vec<String>,
    pub(crate) rune_local: Vec<String>,
    pub(crate) rune_local_tracks: Vec<String>,
}

/// Plans the merge of the songs of a playlist (see `merge_tracks_with`): `apple` as Apple has
/// them, `rune` as the Rune playlist has them, each with its occurrence in `occurrences`, and
/// `base` as the last sync left them, unless they are bound for the first time.
pub(crate) fn plan_songs(
    base: Option<&PlaylistBase>,
    apple: &[String],
    rune: &[String],
    occurrences: &[String],
    can_edit: bool,
) -> SongsPlan {
    let Some(base) = base else {
        return SongsPlan {
            merge: merge_tracks_with(None, apple, rune, None, &[], &[], can_edit),
            unconfirmed: Vec::new(),
            unconfirmed_occurrences: Vec::new(),
            maybe: Some(Vec::new()),
            local_before: Vec::new(),
            confirmed: None,
        };
    };
    let (confirmed, missing) = base.confirm_appended_at(apple);
    let unconfirmed: Vec<String> = missing
        .iter()
        .map(|at| base.appended[*at].clone())
        .collect();
    let sent = base.appended_occurrences_at(&missing);
    // The songs of those whose entries are not known; of those known, the songs of the entries
    // Rune held at the last sync.
    let unknown: Vec<String> = sent
        .iter()
        .zip(&unconfirmed)
        .filter(|(occurrence, _)| occurrence.is_empty())
        .map(|(_, key)| key.clone())
        .collect();
    let sent_held: Vec<String> = sent
        .iter()
        .zip(&unconfirmed)
        .filter(|(occurrence, _)| base.rune_occurrences.contains(occurrence))
        .map(|(_, key)| key.clone())
        .collect();
    // The entries of such songs that may be theirs: those noted so, else every entry Rune held
    // of such a song.
    let maybe: Vec<String> = occurrences
        .iter()
        .zip(rune)
        .filter(|(occurrence, key)| {
            unknown.contains(key)
                && if base.appended_maybe.is_empty() {
                    base.rune_occurrences.contains(occurrence)
                } else {
                    base.appended_maybe.contains(occurrence)
                }
        })
        .map(|(occurrence, _)| occurrence.clone())
        .collect();
    let was = base.entries_were(occurrences, &sent, &maybe);
    // The entries the removals Rune owes Apple may be of, when they are known.
    let owed_from: Option<Vec<bool>> = (!base.apple_removed_from.is_empty()).then(|| {
        occurrences
            .iter()
            .map(|occurrence| base.apple_removed_from.contains(occurrence))
            .collect()
    });
    // The entries Rune removed since, by song: those a removal it owes may be of, which answer
    // it first; and those Apple never held, appended and not shown yet or Rune's alone, which
    // answer one too once Apple's removals are answered, as the user removed them.
    let removed = |occurrence: &String| !occurrences.contains(occurrence);
    let owed_answered: Vec<String> = base
        .rune_occurrences
        .iter()
        .zip(&base.rune_tracks)
        .filter(|(occurrence, _)| {
            removed(occurrence)
                && !sent.contains(occurrence)
                && (base.apple_removed_from.is_empty()
                    || base.apple_removed_from.contains(occurrence))
        })
        .map(|(_, key)| key.clone())
        .collect();
    let removed_unseen: Vec<String> = base
        .rune_occurrences
        .iter()
        .zip(&base.rune_tracks)
        .filter(|(occurrence, _)| removed(occurrence) && sent.contains(occurrence))
        .chain(
            base.rune_local
                .iter()
                .zip(&base.rune_local_tracks)
                .filter(|(occurrence, _)| removed(occurrence)),
        )
        .map(|(_, key)| key.clone())
        .collect();
    let merge = merge_tracks_with(
        Some((&confirmed, &base.rune_tracks)),
        apple,
        rune,
        was.as_deref().map(|was| Occurrences {
            was,
            unknown: &unknown,
            sent_held: &sent_held,
            owed_from: owed_from.as_deref(),
            owed_answered: &owed_answered,
            removed_unseen: &removed_unseen,
        }),
        &unconfirmed,
        &base.apple_removed,
        can_edit,
    );
    SongsPlan {
        merge,
        unconfirmed,
        unconfirmed_occurrences: sent,
        maybe: was.is_some().then_some(maybe),
        // Gone by the counts alone, those entries count among those Rune added.
        local_before: if was.is_some() {
            base.rune_local.clone()
        } else {
            Vec::new()
        },
        confirmed: Some(confirmed),
    }
}

impl SongsPlan {
    /// What both sides hold once the plan is carried out on `apple`, `rune` and its
    /// `occurrences`, and the first `pushed` of the entries `pushing` were appended: the entries
    /// of the merge, each with its occurrence in `merged_occurrences`, but for those not
    /// appended, as those after the first `pushed` and those `held_back` are, which the next sync
    /// counts as added in Rune, and appends. Apple holds the songs appended once a read shows
    /// them; those it removed that Rune does not remove yet are noted apart (see
    /// `TrackMerge::deferred`).
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn noted(
        &self,
        apple: &[String],
        rune: &[String],
        occurrences: &[String],
        merged_occurrences: &[String],
        pushing: &[usize],
        pushed: usize,
        held_back: &HashSet<usize>,
    ) -> NotedSongs {
        // Those that stay in Rune alone are left out too: no removal Apple makes is of one.
        let unpushed: HashSet<usize> = pushing[pushed..]
            .iter()
            .copied()
            .chain(held_back.iter().copied())
            .chain(self.merge.local.iter().copied())
            .collect();
        let (rune_tracks, rune_occurrences): (Vec<String>, Vec<String>) = self
            .merge
            .rune
            .iter()
            .zip(merged_occurrences)
            .filter_map(|(merged, occurrence)| {
                let key = match merged {
                    Merged::Kept(at) if unpushed.contains(at) => return None,
                    Merged::Kept(at) => rune[*at].clone(),
                    Merged::Pulled(at) => apple[*at].clone(),
                };
                Some((key, occurrence.clone()))
            })
            .unzip();
        let appended: Vec<String> = self
            .unconfirmed
            .iter()
            .cloned()
            .chain(pushing[..pushed].iter().map(|at| rune[*at].clone()))
            .collect();
        // Gone by the counts of each song alone, the merge appended its later entries, which may
        // not be those Rune added: which they are is not known.
        let pushed_occurrences = pushing[..pushed].iter().map(|at| match self.maybe {
            Some(_) => occurrences[*at].clone(),
            None => String::new(),
        });
        let appended_occurrences: Vec<String> = self
            .unconfirmed_occurrences
            .iter()
            .cloned()
            .chain(pushed_occurrences)
            .collect();
        // Of the songs appended whose entries are not known, the entries Rune keeps that may be
        // theirs: those that may have been, or, gone by the counts alone, any of such a song.
        let unknown: HashSet<&str> = appended_occurrences
            .iter()
            .zip(&appended)
            .filter(|(occurrence, _)| occurrence.is_empty())
            .map(|(_, key): (_, &String)| key.as_str())
            .collect();
        let appended_maybe = rune_tracks
            .iter()
            .zip(&rune_occurrences)
            .filter(|(key, occurrence)| {
                unknown.contains(key.as_str())
                    && self
                        .maybe
                        .as_ref()
                        .is_none_or(|maybe| maybe.contains(occurrence))
            })
            .map(|(_, occurrence)| occurrence.clone())
            .collect();
        // The entries that stay in Rune alone: those Apple did not let the sync append, and those
        // that stayed so before and were not appended now.
        let appended_now: HashSet<&str> = pushing[..pushed]
            .iter()
            .map(|at| occurrences[*at].as_str())
            .collect();
        let local: HashSet<&str> = self
            .merge
            .local
            .iter()
            .map(|at| occurrences[*at].as_str())
            .chain(
                self.local_before
                    .iter()
                    .map(String::as_str)
                    .filter(|occurrence| !appended_now.contains(occurrence)),
            )
            .collect();
        let (rune_local, rune_local_tracks): (Vec<String>, Vec<String>) = occurrences
            .iter()
            .zip(rune)
            .filter(|(occurrence, _)| {
                local.contains(occurrence.as_str()) && merged_occurrences.contains(occurrence)
            })
            .map(|(occurrence, key)| (occurrence.clone(), key.clone()))
            .unzip();
        NotedSongs {
            apple_tracks: apple.to_vec(),
            apple_removed: self.merge.deferred.clone(),
            apple_removed_from: self
                .merge
                .deferred_from
                .iter()
                .map(|at| occurrences[*at].clone())
                .collect(),
            rune_tracks,
            rune_occurrences,
            appended,
            appended_occurrences,
            appended_maybe,
            rune_local,
            rune_local_tracks,
        }
    }
}

/// How the songs a sync appended that Apple does not show yet, `missing`, by song key, stand,
/// copy by copy: how many Rune still holds, which wait for a read to show them, and how many Rune
/// removed since, which no other count tells. Of a song, the copies Rune holds beyond those Apple
/// holds, `apple`, are those that wait; the others were removed in Rune, unless the merge counts
/// them already as songs Rune removed that Apple holds (see `merge_tracks`), as it does for
/// copies of a song Apple holds too: `confirmed` and `base_rune` are what each side held at the
/// last sync, and `rune` what Rune holds now.
pub(crate) fn unconfirmed(
    missing: &[String],
    confirmed: &[String],
    base_rune: &[String],
    apple: &[String],
    rune: &[String],
) -> (usize, usize) {
    let (apple, rune) = (counts(apple), counts(rune));
    let (confirmed, base_rune) = (counts(confirmed), counts(base_rune));
    let count = |counts: &HashMap<&str, usize>, key: &str| counts.get(key).copied().unwrap_or(0);
    let (mut waiting, mut removed) = (0, 0);
    for (key, sent) in counts(missing) {
        let (on_apple, in_rune) = (count(&apple, key), count(&rune, key));
        let held = sent.min(in_rune.saturating_sub(on_apple));
        let gone = base_rune
            .get(key)
            .copied()
            .unwrap_or(0)
            .saturating_sub(in_rune);
        let apple_gone = count(&confirmed, key).saturating_sub(on_apple);
        let counted = gone.saturating_sub(apple_gone).min(on_apple);
        waiting += held;
        removed += (sent - held)
            .saturating_sub(counted)
            .min(count(&base_rune, key));
    }
    (waiting, removed)
}

/// What a sync does about a playlist's name, or its group.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum FieldMerge {
    /// Both sides keep what they hold.
    Keep,
    /// Rune takes Apple's.
    TakeApple,
    /// Rune changed it, and Apple's API cannot write that: Rune keeps its own, and the sides
    /// differ from now on.
    Drift,
}

/// What to do about a field of a bound playlist that Apple's API cannot change, such as its name:
/// `apple` and `rune` now, and `base`, what each side held at the last sync, Apple's then Rune's,
/// unless the playlist is bound for the first time. Rune takes Apple's change when Rune made none
/// since; a change of Rune's stays in Rune. Bound for the first time, a field that differs is
/// Rune's own, unless `rune` is `adopt`, what Rune gave it without knowing Apple's, which takes
/// Apple's.
pub(crate) fn merge_field(
    base: Option<(&str, &str)>,
    apple: &str,
    rune: &str,
    adopt: Option<&str>,
) -> FieldMerge {
    match base {
        _ if apple == rune => FieldMerge::Keep,
        None if adopt == Some(rune) => FieldMerge::TakeApple,
        None => FieldMerge::Drift,
        Some((base_apple, base_rune)) => match (apple != base_apple, rune != base_rune) {
            (true, false) => FieldMerge::TakeApple,
            (_, true) => FieldMerge::Drift,
            (false, false) => FieldMerge::Keep,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn keys(list: &str) -> Vec<String> {
        list.split_whitespace().map(str::to_owned).collect()
    }

    /// The keys of the merged songs, `+key` for one pulled from Apple.
    fn merged(merge: &TrackMerge, apple: &[String], rune: &[String]) -> String {
        merge
            .rune
            .iter()
            .map(|merged| match merged {
                Merged::Kept(at) => rune[*at].clone(),
                Merged::Pulled(at) => format!("+{}", apple[*at]),
            })
            .collect::<Vec<_>>()
            .join(" ")
    }

    fn pushed(merge: &TrackMerge, rune: &[String]) -> String {
        merge
            .push
            .iter()
            .map(|at| rune[*at].as_str())
            .collect::<Vec<_>>()
            .join(" ")
    }

    struct Case {
        merge: TrackMerge,
        merged: String,
        pushed: String,
        /// How many entries Rune held.
        entries: usize,
    }

    impl Case {
        fn changes_rune(&self) -> bool {
            self.merge.changes_rune(self.entries)
        }
    }

    /// Merges as a sync does, each Rune entry beyond as many of its song as Rune held at the last
    /// sync, its later ones, told as one Rune added.
    fn merge(base: Option<(&str, &str)>, apple: &str, rune: &str, can_edit: bool) -> Case {
        let (apple, rune) = (keys(apple), keys(rune));
        let base = base.map(|(apple, rune)| (keys(apple), keys(rune)));
        let held: Option<Vec<bool>> = base.as_ref().map(|(_, base_rune)| {
            let added: HashSet<usize> = added_positions(&rune, &counts(base_rune))
                .into_iter()
                .collect();
            (0..rune.len()).map(|at| !added.contains(&at)).collect()
        });
        let merge = merge_tracks(
            base.as_ref()
                .map(|(apple, rune)| (apple.as_slice(), rune.as_slice())),
            &apple,
            &rune,
            held.as_deref(),
            can_edit,
        );
        Case {
            merged: merged(&merge, &apple, &rune),
            pushed: pushed(&merge, &rune),
            entries: rune.len(),
            merge,
        }
    }

    use AppleRating as A;
    use LikeAction as L;
    use RuneLike as R;

    const BASES: [Option<bool>; 3] = [None, Some(true), Some(false)];
    const RUNE: [RuneLike; 3] = [R::Liked, R::Unliked, R::Unknown];
    const APPLE: [AppleRating; 3] = [A::Liked, A::Disliked, A::Unrated];

    #[test]
    fn with_a_base_a_side_that_changed_is_followed() {
        // Apple alone changed.
        assert_eq!(
            like_action(Some(false), R::Unknown, A::Liked),
            L::LikeInRune
        );
        assert_eq!(
            like_action(Some(false), R::Unliked, A::Liked),
            L::LikeInRune
        );
        assert_eq!(
            like_action(Some(true), R::Liked, A::Unrated),
            L::UnlikeInRune
        );
        assert_eq!(
            like_action(Some(true), R::Unknown, A::Unrated),
            L::UnlikeInRune
        );
        // Rune alone changed.
        assert_eq!(
            like_action(Some(false), R::Liked, A::Unrated),
            L::LikeOnApple
        );
        assert_eq!(
            like_action(Some(true), R::Unliked, A::Liked),
            L::UnlikeOnApple
        );
        // Both changed alike, or neither did.
        assert_eq!(like_action(Some(true), R::Unliked, A::Unrated), L::Nothing);
        assert_eq!(like_action(Some(false), R::Liked, A::Liked), L::Nothing);
        assert_eq!(like_action(Some(true), R::Liked, A::Liked), L::Nothing);
        assert_eq!(like_action(Some(false), R::Unliked, A::Unrated), L::Nothing);
    }

    #[test]
    fn a_song_rune_holds_no_decision_about_did_not_change_in_rune() {
        // As when the key a like was kept under no longer names the song.
        assert_eq!(like_action(Some(true), R::Unknown, A::Liked), L::Nothing);
        assert!(liked_after(
            Some(true),
            L::Nothing,
            true,
            R::Unknown,
            A::Liked
        ));
        assert_eq!(like_action(Some(false), R::Unknown, A::Unrated), L::Nothing);
        assert_eq!(
            like_action(Some(false), R::Unknown, A::Disliked),
            L::Nothing
        );
        // Only a decision of Rune's unlikes on Apple.
        for base in BASES {
            for apple in APPLE {
                assert_ne!(like_action(base, R::Unknown, apple), L::UnlikeOnApple);
                assert_ne!(like_action(base, R::Unknown, apple), L::LikeOnApple);
            }
        }
    }

    #[test]
    fn a_dislike_on_apple_is_never_written_over() {
        for base in BASES {
            for rune in RUNE {
                let action = like_action(base, rune, A::Disliked);
                assert!(
                    matches!(action, L::Nothing | L::UnlikeInRune),
                    "{base:?} {rune:?}: {action:?}"
                );
                // Nor is a like Rune holds taken back.
                if rune == R::Liked {
                    assert_eq!(action, L::Nothing, "{base:?}");
                    assert!(kept_from_dislike(base, rune, A::Disliked), "{base:?}");
                }
                // Whatever it did, the next sync writes nothing to Apple either.
                for done in [true, false] {
                    let next = Some(liked_after(base, action, done, rune, A::Disliked));
                    let rune = match (action, done) {
                        (L::UnlikeInRune, true) => R::Unliked,
                        _ => rune,
                    };
                    assert!(
                        matches!(
                            like_action(next, rune, A::Disliked),
                            L::Nothing | L::UnlikeInRune
                        ),
                        "{base:?} {rune:?} {done}"
                    );
                }
            }
        }
        // A like of Rune's stays in Rune, and is not taken back by the next sync: one liked on
        // both sides at the last sync too, which Apple went on to dislike.
        for base in BASES {
            assert!(kept_from_dislike(base, R::Liked, A::Disliked));
            assert!(!liked_after(base, L::Nothing, true, R::Liked, A::Disliked));
            assert_eq!(like_action(Some(false), R::Liked, A::Disliked), L::Nothing);
        }
        assert!(!kept_from_dislike(None, R::Unliked, A::Disliked));
        assert_eq!(like_action(Some(true), R::Liked, A::Disliked), L::Nothing);
        // Nor is anything but a like ever unliked on Apple.
        for base in BASES {
            for rune in RUNE {
                for apple in [A::Disliked, A::Unrated] {
                    assert_ne!(like_action(base, rune, apple), L::UnlikeOnApple);
                }
            }
        }
    }

    #[test]
    fn without_a_base_the_likes_are_joined_and_rune_wins_a_conflict() {
        assert_eq!(like_action(None, R::Unknown, A::Liked), L::LikeInRune);
        assert_eq!(like_action(None, R::Liked, A::Unrated), L::LikeOnApple);
        assert_eq!(like_action(None, R::Unliked, A::Liked), L::UnlikeOnApple);
        assert_eq!(like_action(None, R::Liked, A::Liked), L::Nothing);
        assert_eq!(like_action(None, R::Unliked, A::Unrated), L::Nothing);
        assert_eq!(like_action(None, R::Unknown, A::Unrated), L::Nothing);
        assert_eq!(like_action(None, R::Liked, A::Disliked), L::Nothing);
    }

    #[test]
    fn every_like_is_based_so_the_next_sync_redoes_only_what_failed() {
        for base in BASES {
            for rune in RUNE {
                for apple in APPLE {
                    let action = like_action(base, rune, apple);
                    let case = format!("{base:?} {rune:?} {apple:?}: {action:?}");
                    if action == L::Nothing {
                        // Left alone, it is left alone again.
                        let next = Some(liked_after(base, action, true, rune, apple));
                        assert_eq!(like_action(next, rune, apple), L::Nothing, "{case}");
                        continue;
                    }
                    let next = Some(liked_after(base, action, false, rune, apple));
                    assert_eq!(like_action(next, rune, apple), action, "{case}");
                    // Done, the sides agree and the next sync does nothing.
                    let done = liked_after(base, action, true, rune, apple);
                    let (rune, apple) = match action {
                        L::LikeInRune => (R::Liked, apple),
                        L::UnlikeInRune => (R::Unliked, apple),
                        L::LikeOnApple => (rune, A::Liked),
                        L::UnlikeOnApple => (rune, A::Unrated),
                        L::Nothing => unreachable!(),
                    };
                    assert_eq!(like_action(Some(done), rune, apple), L::Nothing, "{case}");
                }
            }
        }
    }

    #[test]
    fn bound_for_the_first_time_the_songs_are_joined() {
        let case = merge(None, "a b c", "b d", true);
        assert_eq!(case.merged, "b d +a +c");
        assert_eq!(case.pushed, "d");
        assert_eq!(case.merge.pulled, 2);
        assert_eq!(case.merge.local_removals, 0);
        // A song twice on one side and once on the other counts once more.
        let case = merge(None, "a a", "a b b", true);
        assert_eq!(case.merged, "a b b +a");
        assert_eq!(case.pushed, "b b");
        // Apple does not let the user change it: Rune's songs stay in Rune.
        let case = merge(None, "a", "a x", false);
        assert_eq!(case.merged, "a x");
        assert_eq!(case.pushed, "");
        assert_eq!(case.merge.read_only_adds, 1);
    }

    #[test]
    fn nothing_changed_since_the_base_changes_nothing() {
        let case = merge(Some(("a b", "a b")), "a b", "a b", true);
        assert!(!case.changes_rune());
        assert_eq!(case.pushed, "");
        // Drift kept from before is no change either.
        let case = merge(Some(("a b c", "c a")), "a b c", "c a", true);
        assert!(!case.changes_rune());
        assert_eq!(case.merge.local_removals, 0);
        assert!(!case.merge.local_reorder);
    }

    #[test]
    fn rune_without_drift_takes_apple_as_it_is() {
        let case = merge(Some(("a b c", "a b c")), "c a d", "a b c", true);
        assert_eq!(case.merged, "c a +d");
        assert_eq!((case.merge.pulled, case.merge.removed), (1, 1));
        assert!(case.changes_rune());
        assert_eq!(case.pushed, "");
        // Kept entries are those Rune had, the first of a song first.
        let rune = keys("a b a");
        let held = [true; 3];
        let merge = merge_tracks(
            Some((&rune, &rune)),
            &keys("a a b"),
            &rune,
            Some(&held),
            true,
        );
        assert_eq!(
            merge.rune,
            [Merged::Kept(0), Merged::Kept(2), Merged::Kept(1)]
        );
        // R31 review: by the counts of each song alone, whether Rune holds the entries it held
        // cannot be told, and Rune keeps its own.
        let merge = merge_tracks(Some((&rune, &rune)), &keys("a a b"), &rune, None, true);
        assert_eq!(
            merge.rune,
            [Merged::Kept(0), Merged::Kept(1), Merged::Kept(2)]
        );
        let merge = merge_tracks(Some((&rune, &rune)), &keys("a b"), &rune, None, true);
        assert_eq!(merge.removed, 0);
        assert_eq!(merge.deferred, ["a"]);
    }

    #[test]
    fn rune_with_drift_takes_only_what_apple_changed() {
        // Rune removed b and moved c before: Apple adds d and removes a.
        let case = merge(Some(("a b c", "c a")), "b c d", "c a", true);
        assert_eq!(case.merged, "c +d");
        assert_eq!((case.merge.pulled, case.merge.removed), (1, 1));
        // The drift from before is not counted again.
        assert_eq!(case.merge.local_removals, 0);
        assert!(!case.merge.local_reorder);
        assert_eq!(case.pushed, "");
    }

    #[test]
    fn what_rune_added_is_appended_on_apple_and_what_it_removed_stays_there() {
        let case = merge(Some(("a b c", "a b c")), "a b c", "c a x b2", true);
        assert_eq!(case.merged, "c a x b2");
        assert_eq!(case.pushed, "x b2");
        assert_eq!(case.merge.local_removals, 1);
        assert!(case.merge.local_reorder);
        assert!(!case.changes_rune());
        // A song Apple holds already is not appended again.
        let case = merge(Some(("a", "a")), "a x", "a x", true);
        assert_eq!(case.pushed, "");
        assert_eq!(case.merged, "a x");
        // Without the right to change the playlist, it stays in Rune.
        let case = merge(Some(("a", "a")), "a", "a x", false);
        assert_eq!(case.pushed, "");
        assert_eq!(case.merge.read_only_adds, 1);
    }

    #[test]
    fn when_both_changed_rune_keeps_its_order_and_takes_apples_changes() {
        // Apple added d and removed b; Rune removed c, added x and moved a last.
        let case = merge(Some(("a b c", "a b c")), "a c d", "b x a", true);
        assert_eq!(case.merged, "x a +d");
        assert_eq!(case.pushed, "x");
        assert_eq!((case.merge.pulled, case.merge.removed), (1, 1));
        assert_eq!(case.merge.local_removals, 1);
        assert!(case.merge.local_reorder);
        // Rune removed its copy of a song and Apple added one more: each side's change is taken,
        // and the copy Rune removed stays on Apple.
        let case = merge(Some(("a b", "a b")), "a b b", "a", true);
        assert_eq!(case.merged, "a +b");
        assert_eq!(case.merge.local_removals, 1);
        // Both added the same song: once on each side.
        let case = merge(Some(("a", "a")), "a n", "a n", true);
        assert!(!case.changes_rune());
        assert_eq!(case.pushed, "");
    }

    #[test]
    fn a_copy_rune_added_since_stays_though_apple_removed_the_song() {
        // Apple removed both copies it held; Rune held one, and added one since.
        let case = merge(Some(("a a", "a")), "", "a a", true);
        assert_eq!(case.merged, "a");
        assert_eq!(case.pushed, "a");
        assert_eq!(case.merge.removed, 1);
    }

    /// CodeRabbit 4798947578: Apple removed both copies of `a` it held, of which Rune held one;
    /// Rune added a copy since, before or after its own: the copy Rune held is removed.
    #[test]
    fn a_copy_rune_added_since_stays_where_the_user_put_it() {
        let (base_apple, base_rune) = (keys("a a b"), keys("b a"));
        let apple = keys("b");
        for (rune, held, kept) in [
            ("a b a", [false, true, true], [0, 1]),
            ("b a a", [true, true, false], [0, 2]),
        ] {
            let merge = merge_tracks(
                Some((&base_apple, &base_rune)),
                &apple,
                &keys(rune),
                Some(&held),
                true,
            );
            assert_eq!(merge.rune, kept.map(Merged::Kept), "{rune}");
            assert_eq!(merge.removed, 1, "{rune}");
        }
    }

    /// CodeRabbit 4809031084: Apple removed both copies of `a` it held; the user replaced the
    /// copy Rune held by a new one of the same song: the new copy stays, and goes to Apple.
    #[test]
    fn a_copy_rune_put_in_place_of_one_it_held_stays() {
        let (base_apple, base_rune) = (keys("a a b"), keys("b a"));
        let merge = merge_tracks(
            Some((&base_apple, &base_rune)),
            &keys("b"),
            &keys("b a"),
            Some(&[true, false]),
            true,
        );
        assert_eq!(merge.rune, [Merged::Kept(0), Merged::Kept(1)]);
        assert_eq!(merge.removed, 0);
        assert_eq!(merge.push, [1]);
    }

    /// R24 review: both sides held `a b`; Rune put a new copy of `a` in place of the one it held
    /// while Apple removed `a`: the new copy stays, and goes to Apple.
    #[test]
    fn a_copy_put_in_place_of_one_both_sides_held_stays() {
        let base = keys("a b");
        let merge = merge_tracks(
            Some((&base, &base)),
            &keys("b"),
            &keys("a b"),
            Some(&[false, true]),
            true,
        );
        assert_eq!(merge.rune, [Merged::Kept(0), Merged::Kept(1)]);
        assert_eq!(merge.removed, 0);
        assert_eq!(merge.push, [0]);
    }

    /// R24 review: Rune added a copy of `a` beside the one both sides held, before it or after
    /// it: the new copy goes to Apple, which holds one.
    #[test]
    fn a_copy_added_beside_one_both_sides_held_goes_to_apple() {
        let base = keys("a");
        for (held, pushed) in [([false, true], 0), ([true, false], 1)] {
            let merge = merge_tracks(
                Some((&base, &base)),
                &keys("a"),
                &keys("a a"),
                Some(&held),
                true,
            );
            assert_eq!(merge.push, [pushed], "{held:?}");
            assert_eq!(merge.rune, [Merged::Kept(0), Merged::Kept(1)], "{held:?}");
        }
    }

    /// R25 review: neither side changed its songs since the last sync, by song, but Rune put a new
    /// copy of `a`, which only Rune held, in place of the old one, since the playlist can be
    /// changed: the new copy goes to Apple.
    #[test]
    fn a_copy_put_in_place_of_one_rune_alone_held_goes_to_apple() {
        let (base_apple, base_rune) = (keys("b"), keys("a b"));
        let merge = merge_tracks(
            Some((&base_apple, &base_rune)),
            &keys("b"),
            &keys("a b"),
            Some(&[false, true]),
            true,
        );
        assert_eq!(merge.rune, [Merged::Kept(0), Merged::Kept(1)]);
        assert_eq!(merge.push, [0]);
    }

    /// R27 review: Rune removed the copy of `a` it appended that Apple does not show yet, and
    /// Apple removed the copy of `a` it held: neither removal answers the other, and Rune is left
    /// with `b` alone.
    #[test]
    fn a_copy_removed_in_rune_before_apple_showed_it_answers_no_removal_of_apple_s() {
        let (base_apple, base_rune) = (keys("b a"), keys("b a a"));
        let merge = merge_tracks_with(
            Some((&base_apple, &base_rune)),
            &keys("b"),
            &keys("b a"),
            Some(Occurrences {
                was: &[Was::Held, Was::Held],
                unknown: &[],
                sent_held: &keys("a"),
                owed_from: None,
                owed_answered: &[],
                removed_unseen: &[],
            }),
            &keys("a"),
            &[],
            true,
        );
        assert_eq!(merge.rune, [Merged::Kept(0)]);
        assert_eq!(merge.removed, 1);
    }

    #[test]
    fn removing_rune_entries_alone_changes_rune() {
        let merge = TrackMerge {
            rune: vec![Merged::Kept(0)],
            ..TrackMerge::default()
        };
        assert!(merge.changes_rune(2));
        assert!(!merge.changes_rune(1));
    }

    #[test]
    fn a_song_both_sides_removed_once_of_two_is_removed_once() {
        let case = merge(Some(("a a", "a a")), "a", "a", true);
        assert_eq!(case.merged, "a");
        assert_eq!(case.merge.removed, 0);
        assert_eq!(case.merge.local_removals, 0);
        // Apple alone removing one of two leaves one, as does Apple removing more than Rune.
        assert_eq!(merge(Some(("a a", "a a")), "a", "a a", true).merged, "a");
        let case = merge(Some(("a a a", "a a a")), "a", "a a", true);
        assert_eq!(case.merged, "a");
        assert_eq!(case.merge.local_removals, 0);
        // Rune removing more than Apple keeps Rune's, the rest staying on Apple as drift.
        let case = merge(Some(("a a a", "a a a")), "a a", "a", true);
        assert_eq!(case.merged, "a");
        assert_eq!(case.merge.local_removals, 1);
        // Among other changes of the playlist too.
        let case = merge(Some(("a b a", "a b a")), "b a x", "a b", true);
        assert_eq!(case.merged, "a b +x");
        // At two syncs: Rune removed one, then Apple did.
        let case = merge(Some(("a a", "a")), "a", "a", true);
        assert_eq!(case.merged, "a");
        assert_eq!(case.merge.removed, 0);
        // Apple removing the song altogether takes it from Rune too.
        assert_eq!(merge(Some(("a a a", "a")), "", "a", true).merged, "");
    }

    /// Every list of up to three songs of `a` and `b`.
    fn lists() -> Vec<Vec<String>> {
        let mut lists = vec![Vec::new()];
        for len in 1..=3 {
            for bits in 0..(1 << len) {
                lists.push(
                    (0..len)
                        .map(|at| if bits >> at & 1 == 1 { "b" } else { "a" }.to_owned())
                        .collect(),
                );
            }
        }
        lists
    }

    /// One copy of a song in a Rune playlist, as the reference merge sees it.
    struct Copy<'a> {
        at: usize,
        key: &'a str,
        was: Was,
    }

    /// The merge of a playlist whose entries are told by their occurrences, written as plainly
    /// as it can be, copy by copy, to check `merge_tracks_with` against: which entries Rune keeps,
    /// in order, with what it pulls from Apple, and which entries go to Apple.
    #[allow(clippy::too_many_arguments)]
    fn reference_merge(
        (base_apple, base_rune): (&[String], &[String]),
        apple: &[String],
        rune: &[String],
        was: &[Was],
        (awaiting, sent_held): (&[String], &[String]),
        owed: &[String],
        removed_held: &[String],
        unknown: &[String],
    ) -> (Vec<Merged>, Vec<usize>, Vec<String>) {
        // What Rune owes counts as Apple's at the last sync, removed since.
        let base_apple: Vec<String> = base_apple.iter().chain(owed).cloned().collect();
        let base_apple = base_apple.as_slice();
        let copies: Vec<Copy> = rune
            .iter()
            .enumerate()
            .map(|(at, key)| Copy {
                at,
                key,
                was: was[at],
            })
            .collect();
        let count = |list: &[String], key: &str| list.iter().filter(|k| *k == key).count();
        let of = |key: &str, was: &[Was]| {
            copies
                .iter()
                .filter(|copy| copy.key == key && was.contains(&copy.was))
                .count()
        };
        let deferred = |key: &str| count(unknown, key) > 0;
        // Nothing changed, or Rune held just what Apple held: as it was, or as Apple has it.
        if copies.iter().all(|copy| copy.was == Was::Held) && owed.is_empty() {
            if apple == base_apple && rune == base_rune {
                return (
                    (0..rune.len()).map(Merged::Kept).collect(),
                    Vec::new(),
                    Vec::new(),
                );
            }
            if rune == base_rune
                && rune == base_apple
                && !awaiting.iter().any(|key| deferred(key))
                && owed.is_empty()
            {
                let mut used = vec![false; rune.len()];
                let merged = apple
                    .iter()
                    .enumerate()
                    .map(|(at, key)| {
                        match (0..rune.len()).find(|entry| !used[*entry] && rune[*entry] == *key) {
                            Some(entry) => {
                                used[entry] = true;
                                Merged::Kept(entry)
                            }
                            None => Merged::Pulled(at),
                        }
                    })
                    .collect();
                return (merged, Vec::new(), Vec::new());
            }
        }
        let mut removed = vec![false; rune.len()];
        let mut held_off = Vec::new();
        for key in ["a", "b"] {
            // The copies Rune removed that Apple held answer as many of Apple's removals, copy
            // by copy; those Rune removed that Apple did not show yet answer none. Unknown, every
            // copy Rune removed answers one.
            let rune_gone = if unknown.is_empty() {
                count(removed_held, key)
            } else {
                count(base_rune, key).saturating_sub(of(key, &[Was::Held, Was::Sent, Was::Maybe]))
            };
            // And before the last sync: the copies Apple held then beyond those Rune held, but
            // those appended that Rune held, of those known.
            let sent_held = count(sent_held, key);
            let drift = count(base_apple, key)
                .saturating_sub(count(base_rune, key).saturating_sub(sent_held));
            // What Rune owes stays owed: which entry Apple removed is not known. Of the entries
            // Rune held, any may be its: Rune removing one answers it first. The others Rune
            // removed answer Apple's removals since, and what is left of them, with those Apple
            // never held, answers what Rune owes.
            // Of the entries Rune held, any may be the one a removal owed is of, and any may
            // stand for a copy Apple holds: one Rune removed answers Apple's removals first,
            // as a copy both sides removed is one removal, then what Rune owes.
            let held_then = count(base_apple, key) - count(owed, key);
            let apple_gone = held_then.saturating_sub(count(apple, key));
            let fresh = apple_gone.saturating_sub(drift);
            let answering = fresh.min(rune_gone).min(held_then);
            let answered = count(owed, key).min(rune_gone - answering);
            let unseen = if unknown.is_empty() {
                sent_held.saturating_sub(of(key, &[Was::Sent]))
            } else {
                0
            };
            let beyond = rune_gone - answering - answered + unseen;
            let owe = (count(owed, key) - answered)
                .saturating_sub(beyond)
                .min(of(key, &[Was::Held, Was::Maybe]));
            held_off.extend(std::iter::repeat_n(key.to_owned(), owe));
            let mut remove = fresh.saturating_sub(answering).min(
                count(rune, key)
                    .saturating_sub(count(apple, key))
                    .saturating_sub(owe),
            );
            // Nor what an entry a removal owed may be of would answer: of the entries Rune held,
            // any may be.
            if owe > 0 {
                held_off.extend(std::iter::repeat_n(key.to_owned(), remove));
                remove = 0;
            }
            // What the entries that cannot be appended ones do not answer waits.
            if deferred(key) {
                let held = of(key, &[Was::Held]);
                held_off.extend(std::iter::repeat_n(
                    key.to_owned(),
                    remove.saturating_sub(held),
                ));
                remove = remove.min(held);
            }
            for copy in &copies {
                if remove > 0 && copy.key == key && copy.was == Was::Held {
                    removed[copy.at] = true;
                    remove -= 1;
                }
            }
        }
        let mut merged: Vec<Merged> = copies
            .iter()
            .filter(|copy| !removed[copy.at])
            .map(|copy| Merged::Kept(copy.at))
            .collect();
        let kept = |key: &str| {
            copies
                .iter()
                .filter(|copy| copy.key == key && !removed[copy.at])
                .count()
        };
        let mut pushed = Vec::new();
        for key in ["a", "b"] {
            let mut wanted = kept(key)
                .saturating_sub(count(apple, key) + count(awaiting, key) + count(&held_off, key));
            for copy in &copies {
                if wanted > 0 && copy.key == key && copy.was == Was::Added {
                    pushed.push(copy.at);
                    wanted -= 1;
                }
            }
        }
        pushed.sort_unstable();
        // What Apple added since, the later copies of a song beyond what it held, while Rune
        // keeps fewer of it than Apple holds.
        let mut seen: HashMap<&str, usize> = HashMap::new();
        let mut holds: HashMap<&str, usize> = ["a", "b"]
            .iter()
            .map(|key| (*key, kept(key).saturating_sub(count(&held_off, key))))
            .collect();
        for (at, key) in apple.iter().enumerate() {
            let seen = seen.entry(key).or_default();
            *seen += 1;
            if *seen <= count(base_apple, key) - count(owed, key) {
                continue;
            }
            let held = holds.entry(key).or_default();
            if *held >= count(apple, key) {
                continue;
            }
            *held += 1;
            merged.push(Merged::Pulled(at));
        }
        (merged, pushed, held_off)
    }

    /// R25 and R26 reviews: every base of up to three songs of `a` and `b` on each side, every
    /// Rune list of up to three entries made of entries Rune held then (each at most once), some
    /// of which wait for Apple to show them, and new copies, and every Apple list of up to three
    /// songs, with a removal of `a` Apple made before that Rune owes yet or none, and a copy of
    /// `a` appended that Rune removed at a sync before Apple showed it or none, merged with
    /// occurrences known, or with those of the entries Apple does not show yet unknown: every way
    /// through the merge keeps, in order, and sends to Apple just what the reference merge does,
    /// copy by copy; and that keeps a copy Rune added (I1), removes no more
    /// of a song than Apple removed (I2), sends only copies Rune added and kept (I4), never beyond
    /// what Rune keeps over what Apple holds or may show (I5), and as many as that (I6).
    ///
    /// The test run by default takes the bases and the Apple lists of up to two songs, and either
    /// the removal owed or the copy removed before, not both; the whole range, which
    /// takes a few minutes, runs with
    /// `cargo test -p hub --lib merges_with_occurrences_match_the_reference_merge_whole --
    /// --ignored`.
    #[test]
    fn merges_with_occurrences_match_the_reference_merge() {
        assert!(check_against_reference(2, 2, 2, &[("", ""), ("a", ""), ("", "a")]) > 0);
    }

    #[test]
    #[ignore = "the whole range takes a few minutes; run it with --ignored"]
    fn merges_with_occurrences_match_the_reference_merge_whole() {
        let extras = [("", ""), ("a", ""), ("", "a"), ("a", "a")];
        assert!(check_against_reference(3, 3, 3, &extras) > 0);
    }

    /// Checks every merge of the test above whose Apple base holds up to `base_songs` songs, whose
    /// Rune base up to `base_rune_songs`, and whose Apple list up to `apple_songs`, with each of
    /// `extras`, the songs of a removal owed and of a copy removed before Apple showed it,
    /// against the reference merge; answers how many cases it checked.
    fn check_against_reference(
        base_songs: usize,
        base_rune_songs: usize,
        apple_songs: usize,
        extras: &[(&str, &str)],
    ) -> usize {
        let lists = lists();
        let mut failures: Vec<String> = Vec::new();
        let mut cases = 0usize;
        for base_apple in lists.iter().filter(|list| list.len() <= base_songs) {
            for base_rune in lists.iter().filter(|list| list.len() <= base_rune_songs) {
                // Rune now: entries, each Some(index into base_rune) for one held then, or None
                // with a key for a new copy.
                let mut runes: Vec<Vec<(Option<usize>, String)>> = vec![Vec::new()];
                for _ in 0..3 {
                    let mut longer = Vec::new();
                    for rune in &runes {
                        if rune.len() == 3 {
                            continue;
                        }
                        for (at, key) in base_rune.iter().enumerate() {
                            if rune.iter().any(|(held, _)| *held == Some(at)) {
                                continue;
                            }
                            let mut next = rune.clone();
                            next.push((Some(at), key.clone()));
                            longer.push(next);
                        }
                        for key in ["a", "b"] {
                            let mut next = rune.clone();
                            next.push((None, key.to_owned()));
                            longer.push(next);
                        }
                    }
                    runes.extend(longer);
                }
                runes.sort();
                runes.dedup();
                for rune_entries in &runes {
                    let rune: Vec<String> =
                        rune_entries.iter().map(|(_, key)| key.clone()).collect();
                    // Each set of the entries Rune held that were appended, and that Apple does
                    // not show yet, whether Rune still holds them or removed them since.
                    for sent_mask in 0..(1_u32 << base_rune.len()) {
                        let sent = |at: usize| sent_mask >> at & 1 == 1;
                        let was: Vec<Was> = rune_entries
                            .iter()
                            .map(|(held, _)| match held {
                                None => Was::Added,
                                Some(at) if sent(*at) => Was::Sent,
                                Some(_) => Was::Held,
                            })
                            .collect();
                        let awaiting: Vec<String> = (0..base_rune.len())
                            .filter(|at| sent(*at))
                            .map(|at| base_rune[at].clone())
                            .collect();
                        let removed_held: Vec<String> = (0..base_rune.len())
                            .filter(|at| {
                                !sent(*at)
                                    && !rune_entries.iter().any(|(held, _)| *held == Some(*at))
                            })
                            .map(|at| base_rune[at].clone())
                            .collect();
                        for sent_known in [true, false] {
                            // And a removal of `a` Apple made before that Rune owes yet, and a copy
                            // of `a` appended that Rune removed at a sync before Apple showed it.
                            for ((owed, gone), apple) in extras.iter().flat_map(|extra| {
                                lists
                                    .iter()
                                    .filter(|list| list.len() <= apple_songs)
                                    .map(move |apple| (extra, apple))
                            }) {
                                let (owed, gone) = (keys(owed), keys(gone));
                                let all_awaiting: Vec<String> =
                                    awaiting.iter().chain(&gone).cloned().collect();
                                if !sent_known && all_awaiting.is_empty() {
                                    continue;
                                }
                                // Unknown, every entry Rune held of a song appended may be one
                                // appended.
                                let unknown: Vec<String> = if sent_known {
                                    Vec::new()
                                } else {
                                    all_awaiting.clone()
                                };
                                let sent_held: &[String] = if sent_known { &awaiting } else { &[] };
                                // The entries Rune removed that a removal owed may be of: any it
                                // held, but those appended, while those are known.
                                // And those appended that Apple did not show, while known.
                                let removed_unseen: Vec<String> = (0..base_rune.len())
                                    .filter(|at| {
                                        sent_known
                                            && sent(*at)
                                            && !rune_entries
                                                .iter()
                                                .any(|(held, _)| *held == Some(*at))
                                    })
                                    .map(|at| base_rune[at].clone())
                                    .collect();
                                let owed_answered: Vec<String> = (0..base_rune.len())
                                    .filter(|at| {
                                        !rune_entries.iter().any(|(held, _)| *held == Some(*at))
                                            && (!sent_known || !sent(*at))
                                    })
                                    .map(|at| base_rune[at].clone())
                                    .collect();
                                let told: Vec<Was> = was
                                    .iter()
                                    .zip(&rune)
                                    .map(|(was, key)| match was {
                                        Was::Held | Was::Sent if unknown.contains(key) => {
                                            Was::Maybe
                                        }
                                        was => *was,
                                    })
                                    .collect();
                                cases += 1;
                                let merge = merge_tracks_with(
                                    Some((base_apple, base_rune)),
                                    apple,
                                    &rune,
                                    Some(Occurrences {
                                        was: &told,
                                        unknown: &unknown,
                                        sent_held,
                                        owed_from: None,
                                        owed_answered: &owed_answered,
                                        removed_unseen: &removed_unseen,
                                    }),
                                    &all_awaiting,
                                    &owed,
                                    true,
                                );
                                let label = || {
                                    format!(
                                        "base_apple={base_apple:?} owed={owed:?} gone={gone:?} \
                                         base_rune={base_rune:?} rune={rune_entries:?} \
                                         was={told:?} sent_known={sent_known} apple={apple:?} \
                                         -> {:?} push={:?}",
                                        merge.rune, merge.push
                                    )
                                };
                                let (merged, pushed, held_off) = reference_merge(
                                    (base_apple, base_rune),
                                    apple,
                                    &rune,
                                    &told,
                                    (&all_awaiting, sent_held),
                                    &owed,
                                    &removed_held,
                                    &unknown,
                                );
                                if merge.rune != merged
                                    || merge.push != pushed
                                    || merge.deferred != held_off
                                {
                                    failures.push(format!(
                                        "reference {merged:?} push={pushed:?} \
                                         deferred={held_off:?}: {} deferred={:?}",
                                        label(),
                                        merge.deferred
                                    ));
                                    continue;
                                }
                                let count = |list: &[String], key: &str| {
                                    list.iter().filter(|k| *k == key).count()
                                };
                                let kept: HashSet<usize> = merge
                                    .rune
                                    .iter()
                                    .filter_map(|m| match m {
                                        Merged::Kept(at) => Some(*at),
                                        Merged::Pulled(_) => None,
                                    })
                                    .collect();
                                for key in ["a", "b"] {
                                    let final_rune = merge
                                        .rune
                                        .iter()
                                        .filter(|m| match m {
                                            Merged::Kept(at) => rune[*at] == key,
                                            Merged::Pulled(at) => apple[*at] == key,
                                        })
                                        .count();
                                    let pushed =
                                        merge.push.iter().filter(|at| rune[**at] == key).count();
                                    let removed = (0..rune.len())
                                        .filter(|at| rune[*at] == key && !kept.contains(at))
                                        .count();
                                    let apple_gone = (count(base_apple, key) + count(&owed, key))
                                        .saturating_sub(count(apple, key));
                                    if removed > apple_gone {
                                        failures.push(format!("I2 of {key}: {}", label()));
                                    }
                                    let on_apple = count(apple, key) + count(&all_awaiting, key);
                                    if on_apple + pushed > final_rune.max(on_apple) {
                                        failures.push(format!("I5 of {key}: {}", label()));
                                    }
                                    let added_kept = (0..rune.len())
                                        .filter(|at| {
                                            rune[*at] == key
                                                && was[*at] == Was::Added
                                                && kept.contains(at)
                                        })
                                        .count();
                                    let kept_count = (0..rune.len())
                                        .filter(|at| rune[*at] == key && kept.contains(at))
                                        .count();
                                    // Those kept for removals put off stand for no
                                    // copy to append.
                                    let owed_kept = count(&merge.deferred, key);
                                    if pushed
                                        != kept_count
                                            .saturating_sub(on_apple + owed_kept)
                                            .min(added_kept)
                                    {
                                        failures.push(format!("I6 of {key}: {}", label()));
                                    }
                                }
                                for (at, was) in was.iter().enumerate() {
                                    // I1: a copy Rune added, or one Apple does not show yet, is
                                    // never removed.
                                    if *was != Was::Held && !kept.contains(&at) {
                                        failures.push(format!("I1 at {at}: {}", label()));
                                    }
                                }
                                for at in &merge.push {
                                    if was[*at] != Was::Added || !kept.contains(at) {
                                        failures.push(format!("I4 at {at}: {}", label()));
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
        assert!(
            failures.is_empty(),
            "{} of {cases} cases fail, as {:#?}",
            failures.len(),
            &failures[..failures.len().min(12)]
        );
        cases
    }

    /// An entry of the Rune playlist, or a copy of the Apple playlist, of the simulation below.
    #[derive(Clone, Debug)]
    struct Song {
        key: String,
        id: String,
    }

    /// A playlist bound on both sides, synced as a sync does (see `plan_songs`), whose Apple side
    /// shows what a sync appends at once or later, first appended first.
    struct World {
        rune: Vec<Song>,
        apple: Vec<Song>,
        /// Appended, and not shown yet, first appended first.
        hidden: Vec<Song>,
        base: Option<PlaylistBase>,
        made: usize,
        /// The copies a sync took as one copy, a Rune entry's id then an Apple copy's: each
        /// side added the song, or Rune put a new copy in place of one Apple holds.
        twins: Vec<(String, String)>,
        /// How many times each copy was appended.
        pushes: HashMap<String, usize>,
        /// The copies Apple showed at the last sync.
        synced: HashSet<String>,
        /// The copies the last sync was to append, and how many of the first it appended.
        pushing: Vec<String>,
        appended_now: usize,
        /// Every entry Rune held at a sync, first held first.
        ever: Vec<Song>,
        /// The copies the last sync left in Rune alone, which Apple does not let it append.
        local_now: Vec<String>,
        /// The entries Rune held after the last sync.
        last_rune: Vec<Song>,
        /// The entries that stay in Rune alone, as Apple did not let a sync append them.
        local: HashSet<String>,
        /// The entries the last sync removed, and those of them that stayed in Rune alone
        /// before it.
        removed_now: Vec<Song>,
        removed_local: Vec<String>,
        /// Whether Apple lets the user append to the playlist no longer.
        read_only: bool,
    }

    impl World {
        fn new() -> Self {
            World {
                rune: Vec::new(),
                apple: Vec::new(),
                hidden: Vec::new(),
                base: None,
                made: 0,
                twins: Vec::new(),
                pushes: HashMap::new(),
                synced: HashSet::new(),
                pushing: Vec::new(),
                appended_now: 0,
                ever: Vec::new(),
                local_now: Vec::new(),
                last_rune: Vec::new(),
                local: HashSet::new(),
                removed_now: Vec::new(),
                removed_local: Vec::new(),
                read_only: false,
            }
        }

        fn song(&mut self, key: &str) -> Song {
            self.made += 1;
            Song {
                key: key.to_owned(),
                id: format!("{key}{}", self.made),
            }
        }

        /// Syncs once, appending what is to be appended, which Apple does not show yet; answers
        /// whether Rune changed or anything was appended.
        fn sync(&mut self) -> bool {
            self.sync_cut(None)
        }

        /// Syncs as `sync` does, but appends only the first `cut` of what is to be appended, if
        /// told: Apple refused the rest.
        fn sync_cut(&mut self, cut: Option<usize>) -> bool {
            let apple: Vec<String> = self.apple.iter().map(|song| song.key.clone()).collect();
            let rune: Vec<String> = self.rune.iter().map(|song| song.key.clone()).collect();
            let occurrences: Vec<String> = self.rune.iter().map(|song| song.id.clone()).collect();
            // Every entry Rune holds, before the merge may remove it.
            for song in &self.rune {
                if !self.ever.iter().any(|ever| ever.id == song.id) {
                    self.ever.push(song.clone());
                }
            }
            let plan = plan_songs(
                self.base.as_ref(),
                &apple,
                &rune,
                &occurrences,
                !self.read_only,
            );
            let mut merged: Vec<Song> = Vec::new();
            for entry in &plan.merge.rune {
                let song = match entry {
                    Merged::Kept(at) => self.rune[*at].clone(),
                    // A copy Apple holds of the song, by its id, as Rune holds it from now on: one
                    // Apple added since the last sync, else that one, but not one Rune holds.
                    Merged::Pulled(at) => {
                        let held = |copy: &Song| {
                            merged
                                .iter()
                                .chain(&self.rune)
                                .any(|song| song.id == copy.id)
                        };
                        let key = &self.apple[*at].key;
                        let alike = || self.apple.iter().filter(|copy| copy.key == *key);
                        let found = alike()
                            .filter(|copy| !self.synced.contains(&copy.id))
                            .chain([&self.apple[*at]])
                            .chain(alike())
                            .find(|copy| !held(copy))
                            .cloned();
                        found.unwrap_or_else(|| self.song(&apple[*at]))
                    }
                };
                merged.push(song);
            }
            for song in &merged {
                if !self.ever.iter().any(|ever| ever.id == song.id) {
                    self.ever.push(song.clone());
                }
            }
            let pushing = plan.merge.push.clone();
            self.pushing = pushing.iter().map(|at| self.rune[*at].id.clone()).collect();
            let pushed = cut.map_or(pushing.len(), |cut| cut.min(pushing.len()));
            self.appended_now = pushed;
            for at in &pushing[..pushed] {
                let song = self.rune[*at].clone();
                *self.pushes.entry(song.id.clone()).or_default() += 1;
                self.hidden.push(song);
            }
            let merged_occurrences: Vec<String> =
                merged.iter().map(|song| song.id.clone()).collect();
            let noted = plan.noted(
                &apple,
                &rune,
                &occurrences,
                &merged_occurrences,
                &pushing,
                pushed,
                &HashSet::new(),
            );
            let changed = !pushing.is_empty() || merged_occurrences != occurrences;
            // Those Apple refused are to be appended still, and those it cannot take stay in Rune
            // alone: no twins.
            let refused: Vec<String> = pushing[pushed..]
                .iter()
                .chain(&plan.merge.local)
                .map(|at| self.rune[*at].id.clone())
                .collect();
            self.local_now = plan
                .merge
                .local
                .iter()
                .map(|at| self.rune[*at].id.clone())
                .collect();
            self.removed_now = self
                .rune
                .iter()
                .filter(|song| !merged.iter().any(|kept| kept.id == song.id))
                .cloned()
                .collect();
            self.removed_local = self
                .removed_now
                .iter()
                .filter(|song| self.local.contains(&song.id))
                .map(|song| song.id.clone())
                .collect();
            for at in &plan.merge.local {
                self.local.insert(self.rune[*at].id.clone());
            }
            for at in &pushing[..pushed] {
                self.local.remove(&self.rune[*at].id);
            }
            self.rune = merged;
            self.last_rune = self.rune.clone();
            self.synced = self.apple.iter().map(|copy| copy.id.clone()).collect();
            // Nor those a removal owed may be of, which stand for no copy Apple holds.
            let refused: Vec<String> = refused
                .into_iter()
                .chain(noted.apple_removed_from.iter().cloned())
                .collect();
            self.pair_twins(&refused);
            let base = PlaylistBase {
                apple_id: "p".into(),
                rune_id: "r".into(),
                name: "N".into(),
                group: "G".into(),
                rune_name: "N".into(),
                rune_group: "G".into(),
                can_edit: !self.read_only,
                apple_tracks: noted.apple_tracks,
                apple_removed: noted.apple_removed,
                apple_removed_from: noted.apple_removed_from,
                rune_tracks: noted.rune_tracks,
                rune_occurrences: noted.rune_occurrences,
                appended: noted.appended,
                appended_occurrences: noted.appended_occurrences,
                appended_maybe: noted.appended_maybe,
                rune_local: noted.rune_local,
                rune_local_tracks: noted.rune_local_tracks,
                pending_import: false,
            };
            // As the state file keeps it.
            let kept = serde_json::to_string(&base).unwrap();
            self.base = Some(serde_json::from_str(&kept).unwrap());
            changed
        }

        /// Shows the first `count` copies appended that Apple does not show yet, and answers them.
        fn show(&mut self, count: usize) -> Vec<Song> {
            let shown: Vec<Song> = self.hidden.drain(..count.min(self.hidden.len())).collect();
            self.apple.extend(shown.iter().cloned());
            shown
        }

        /// Takes the Rune entries of a song that are not on Apple, nor appended to it, nor twins
        /// of a copy that is, nor `refused` to be appended, as the copies of the song Apple holds
        /// or was appended that are not in Rune, nor twins of an entry, first to first: a sync
        /// holds each side's copies of a song by their count.
        fn pair_twins(&mut self, refused: &[String]) {
            for key in ["a", "b"] {
                let mut lone_apple: Vec<String> = self
                    .apple
                    .iter()
                    .chain(&self.hidden)
                    .filter(|copy| copy.key == key)
                    .map(|copy| copy.id.clone())
                    .collect();
                let mut lone_rune = Vec::new();
                for song in self.rune.iter().filter(|song| song.key == key) {
                    if refused.contains(&song.id) {
                        continue;
                    }
                    match lone_apple.iter().position(|id| *id == song.id) {
                        Some(at) => {
                            lone_apple.remove(at);
                        }
                        None => lone_rune.push(song.id.clone()),
                    }
                }
                lone_rune.retain(|id| {
                    let twin = self
                        .alike(id)
                        .into_iter()
                        .skip(1)
                        .find_map(|twin| lone_apple.iter().position(|copy| *copy == twin));
                    match twin {
                        Some(at) => {
                            lone_apple.remove(at);
                            false
                        }
                        None => true,
                    }
                });
                self.twins.extend(lone_rune.into_iter().zip(lone_apple));
            }
        }

        /// The id of a copy, then those of its twins.
        fn alike(&self, id: &str) -> Vec<String> {
            let mut alike = vec![id.to_owned()];
            for (rune, apple) in &self.twins {
                if rune == id {
                    alike.push(apple.clone());
                } else if apple == id {
                    alike.push(rune.clone());
                }
            }
            alike
        }

        /// Forgets the occurrences, as a state kept before they were noted.
        fn forget_occurrences(&mut self) {
            if let Some(base) = &mut self.base {
                base.rune_occurrences.clear();
                base.appended_occurrences.clear();
                base.appended_maybe.clear();
                base.rune_local.clear();
                base.rune_local_tracks.clear();
            }
        }

        /// The songs Rune removed an entry of and added one of since the last sync: their counts
        /// alone do not tell it.
        fn replaced_keys(&self) -> Vec<String> {
            let held = |songs: &[Song], song: &Song| songs.iter().any(|other| other.id == song.id);
            ["a", "b"]
                .into_iter()
                .filter(|key| {
                    let of = |song: &&Song| song.key == *key;
                    self.rune
                        .iter()
                        .filter(of)
                        .any(|song| !held(&self.last_rune, song))
                        && self
                            .last_rune
                            .iter()
                            .filter(of)
                            .any(|song| !held(&self.rune, song))
                })
                .map(str::to_owned)
                .collect()
        }

        /// The songs of the copies the last sync was to append, or left in Rune alone.
        fn pushing_keys(&self) -> Vec<String> {
            self.pushing
                .iter()
                .chain(&self.local_now)
                .filter_map(|id| self.ever.iter().find(|song| song.id == *id))
                .map(|song| song.key.clone())
                .collect()
        }

        fn count(songs: &[Song], key: &str) -> usize {
            songs.iter().filter(|song| song.key == key).count()
        }
    }

    /// R27 to R31 reviews: playlists of up to three songs of `a` and `b`, synced over three
    /// rounds in each of which Rune and Apple each make up to two changes (add a copy anywhere,
    /// remove one, or move one), Apple shows the first of what was appended, as many as it does,
    /// and an append may fail after some of its copies, or Apple may let the user append no
    /// longer from some round on (what Rune adds then stays in Rune alone, which M1 allows); with the occurrences noted, or a state
    /// kept before they were, kept as the state file keeps it. Once Apple shows everything and
    /// the syncs change nothing more:
    ///
    /// - M1: Rune holds no more of a song than Apple.
    /// - M2: Apple holds no more of a song than Rune, but for the copies Rune removed that Apple
    ///   still holds, which Apple's API cannot remove.
    /// - M3: every copy Rune held, whether both sides held it, Rune added it or took it from
    ///   Apple, stays, unless Rune removed it, or Apple removed it, or removed a copy of its song
    ///   while it showed this one too, as its list cannot tell which, or while this one stood for
    ///   a copy appended that Rune removed before Apple showed it. A sync takes the copy each side
    ///   added of a song as one (see `World::twins`), and so does this check. Without the
    ///   occurrences, a sync appends the later entries of a song as those Rune added, which may
    ///   be others of it: once Apple removes a copy of such a song, the entries Rune held then
    ///   are not told apart.
    /// - M4: the syncs settle.
    /// - M5: no more copies of a song are appended than Rune added, and no copy twice, but once
    ///   more for each time a sync without the occurrences appended it, or took it to append and
    ///   Apple refused it, as such a sync tells which entries Rune added by their order alone.
    ///
    /// No list of Apple's can tell apart some changes: Apple adds a copy of a song a copy of
    /// which it does not show yet, appended before, or changes such a song in the interval it
    /// shows that copy in, or removes a copy of a song and adds one in the same interval. Apple
    /// lists songs, not copies, so each reads as another, and a copy may stay one more on either
    /// side; none is lost, and none is appended again and again. M1 and M2 allow one copy more of
    /// the song for each copy Apple changed so, and M3 does not check the copies of the song that
    /// may be on Apple at that round, nor those Rune added that the sync took as such a copy and
    /// did not append; every other copy, and every other song, is checked in full. From a state
    /// kept before the occurrences were noted, no entry that may be one appended that Apple does
    /// not show yet is removed until Apple shows it (see `Was::Maybe`), and one Apple showed so
    /// waits on: M1 allows one copy more of such a song for each removal Apple made of it since.
    ///
    /// The test run by default plays 60,000 histories; 300,000 run with
    /// `cargo test -p hub --lib syncs_over_many_rounds_settle -- --ignored`.
    #[test]
    fn syncs_over_several_rounds_settle_as_both_sides_were_changed() {
        play_rounds(60_000);
    }

    #[test]
    #[ignore = "300,000 histories take a while; run them with --ignored"]
    fn syncs_over_many_rounds_settle_as_both_sides_were_changed() {
        play_rounds(300_000);
    }

    /// Notes the copies a sync without the occurrences appended, by how many times each, and
    /// those it took to append that Apple refused that were appended before: the next sync
    /// leaves them out of what Rune held (see `SongsPlan::noted`), and appends each once more.
    fn note_blind(
        world: &World,
        pushes: &mut HashMap<String, usize>,
        refused: &mut HashSet<String>,
    ) {
        let (appended, not) = world.pushing.split_at(world.appended_now);
        for id in appended {
            *pushes.entry(id.clone()).or_default() += 1;
        }
        // Of those refused, or left in Rune alone, only one appended before, which the sync
        // took for another by its order: one never appended has its one append left.
        refused.extend(
            not.iter()
                .chain(&world.local_now)
                .filter(|id| world.pushes.contains_key(*id))
                .cloned(),
        );
    }

    /// Plays `histories` histories of the test above, and checks how each settles.
    fn play_rounds(histories: usize) {
        let mut seed: u64 = 0x5eed_1234_abcd_0001;
        let mut next = |bound: u64| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed % bound.max(1)
        };
        let key = |pick: u64| if pick == 0 { "a" } else { "b" };
        let mut failures = Vec::new();
        let (mut told_apart_by_none, mut copies_checked, mut copies_confused) = (0, 0, 0);
        for case in 0..histories {
            // The round after whose sync the occurrences are forgotten, as a state kept before
            // they were noted is read, if any.
            let legacy = next(2) == 0;
            let forget_at = next(4);
            // Whether Apple lets the user append to the playlist, or not, from round to round.
            let toggles = next(3) == 0;

            let mut world = World::new();
            let mut log = Vec::new();
            // How many copies of each song Apple changed so that no list of Apple's can tell it,
            // and for each round it did, the song and the copies of it a sync cannot tell apart
            // then.
            let mut ambiguous: HashMap<String, usize> = HashMap::new();
            let mut confusable: Vec<(String, Vec<String>)> = Vec::new();
            // The copies a sync without the occurrences was to append, appended or not.
            let mut blind_pushes: HashMap<String, usize> = HashMap::new();
            let mut blind_refused: HashSet<String> = HashSet::new();
            // The songs of the entries a sync without the occurrences left in Rune alone, taken
            // by their order: each may be one Apple held.
            let mut blind_local: Vec<String> = Vec::new();
            let mut sync_failures: Vec<String> = Vec::new();
            for _ in 0..next(4) {
                let song = world.song(key(next(2)));
                world.rune.push(song.clone());
                world.apple.push(song);
            }
            world.sync();
            let mut blind = legacy && forget_at == 3;
            // How many removals Apple made of each song while a copy of it appended, not shown
            // yet, was not known by its entry.
            let mut waiting: HashMap<String, usize> = HashMap::new();
            if blind {
                log.push("the occurrences are forgotten".to_owned());
                world.forget_occurrences();
            }
            // The copies Rune removed; for each copy Apple removed, the round, and the copies of
            // its song Rune cannot tell it from; the copies Rune
            // added; and for each sync without the occurrences, the round, the entries Rune held,
            // and the songs Apple removed before that it had not removed in Rune yet.
            let mut rune_removed: Vec<Song> = Vec::new();
            let mut apple_removed: Vec<(usize, String, Vec<String>)> = Vec::new();
            let mut added: Vec<Song> = Vec::new();
            let mut told_by_order: Vec<(usize, Vec<String>, Vec<String>)> = Vec::new();
            let blind_round =
                |world: &World| world.rune.iter().map(|song| song.id.clone()).collect();
            for round in 0..3 {
                if toggles && next(3) == 0 {
                    world.read_only = !world.read_only;
                    log.push(format!("{round}: read only {}", world.read_only));
                }
                for _ in 0..next(3) {
                    match next(4) {
                        0 if !world.rune.is_empty() => {
                            let at = next(world.rune.len() as u64) as usize;
                            let song = world.rune.remove(at);
                            log.push(format!("{round}: Rune removes {}", song.id));
                            rune_removed.push(song);
                        }
                        1 | 2 => {
                            let song = world.song(key(next(2)));
                            let at = next(world.rune.len() as u64 + 1) as usize;
                            log.push(format!("{round}: Rune adds {} at {at}", song.id));
                            added.push(song.clone());
                            world.rune.insert(at, song);
                        }
                        3 if world.rune.len() > 1 => {
                            let song = world.rune.remove(next(world.rune.len() as u64) as usize);
                            let at = next(world.rune.len() as u64 + 1) as usize;
                            log.push(format!("{round}: Rune moves {} to {at}", song.id));
                            world.rune.insert(at, song);
                        }
                        _ => {}
                    }
                }
                let mut changed_on_apple: Vec<String> = Vec::new();
                let mut removed_now: HashMap<String, usize> = HashMap::new();
                let mut added_now: HashMap<String, usize> = HashMap::new();
                let mut added_beside_hidden: HashMap<String, usize> = HashMap::new();
                for _ in 0..next(3) {
                    match next(4) {
                        0 if !world.apple.is_empty() => {
                            let song = world.apple.remove(next(world.apple.len() as u64) as usize);
                            log.push(format!("{round}: Apple removes {}", song.id));
                            // Those Apple shows, and those appended that it does not show yet
                            // that Rune holds no longer but as their twins.
                            let alike: Vec<String> = world
                                .apple
                                .iter()
                                .chain(world.hidden.iter().filter(|hidden| {
                                    !world.rune.iter().any(|song| song.id == hidden.id)
                                }))
                                .filter(|other| other.key == song.key)
                                .map(|other| other.id.clone())
                                .chain([song.id.clone()])
                                .collect();
                            changed_on_apple.push(song.key.clone());
                            *removed_now.entry(song.key.clone()).or_default() += 1;
                            apple_removed.push((round, song.key, alike));
                        }
                        1 => {
                            let song = world.song(key(next(2)));
                            if World::count(&world.hidden, &song.key) > 0 {
                                *added_beside_hidden.entry(song.key.clone()).or_default() += 1;
                            }
                            let at = next(world.apple.len() as u64 + 1) as usize;
                            log.push(format!("{round}: Apple adds {} at {at}", song.id));
                            changed_on_apple.push(song.key.clone());
                            *added_now.entry(song.key.clone()).or_default() += 1;
                            world.apple.insert(at, song);
                        }
                        2 if world.apple.len() > 1 => {
                            let song = world.apple.remove(next(world.apple.len() as u64) as usize);
                            let at = next(world.apple.len() as u64 + 1) as usize;
                            log.push(format!("{round}: Apple moves {} to {at}", song.id));
                            world.apple.insert(at, song);
                        }
                        _ => {}
                    }
                }
                let shown = world.show(next(world.hidden.len() as u64 + 1) as usize);
                if !shown.is_empty() {
                    log.push(format!(
                        "{round}: Apple shows {:?}",
                        shown.iter().map(|song| &song.id).collect::<Vec<_>>()
                    ));
                }
                let confused_from = confusable.len();
                for key in ["a", "b"] {
                    let of = |changes: &HashMap<String, usize>| {
                        changes.get(key).copied().unwrap_or_default()
                    };
                    let (added, removed) = (of(&added_now), of(&removed_now));
                    let times = if shown.iter().any(|song| song.key == key) {
                        // Apple changed a song a copy of which it shows only now, appended
                        // before: its list cannot tell which copy it changed, nor whether it
                        // showed it.
                        added + removed
                    } else {
                        // A copy Apple adds of a song a copy of which it does not show yet,
                        // appended before, cannot be told from that copy; nor a copy it adds
                        // from one it removes in the same interval.
                        of(&added_beside_hidden).max(added.min(removed))
                    };
                    if times > 0 {
                        *ambiguous.entry(key.to_owned()).or_default() += times;
                        // The copies that may be on Apple: those it shows, and those appended.
                        let ids = world.apple.iter().chain(&world.hidden);
                        let ids = ids
                            .filter(|song| song.key == key)
                            .map(|song| song.id.clone())
                            .collect();
                        confusable.push((key.to_owned(), ids));
                    }
                }
                let held_now: Vec<String> = blind_round(&world);
                let mut replaced_now = world.replaced_keys();
                // And those of the entries that stay in Rune alone, which a state without the
                // occurrences does not tell from those Rune added.
                replaced_now.extend(world.local.iter().map(|id| id[..1].to_owned()));
                // And those Apple removed a copy of, or Rune owes a removal of: which entry the
                // removal is of is not known either.
                replaced_now.extend(removed_now.keys().cloned());
                if let Some(base) = &world.base {
                    replaced_now.extend(base.apple_removed.iter().cloned());
                }
                if let Some(base) = &world.base {
                    // Without the occurrences of Rune's entries, every removal of any song.
                    let by_count = base.rune_occurrences.len() != base.rune_tracks.len();
                    let known = base.appended_occurrences.len() == base.appended.len();
                    let unknown: HashSet<&String> = base
                        .appended
                        .iter()
                        .enumerate()
                        .filter(|(at, _)| !known || base.appended_occurrences[*at].is_empty())
                        .map(|(_, key)| key)
                        .chain(by_count.then_some(removed_now.keys()).into_iter().flatten())
                        // Nor of a song a removal is owed of, which entry is not known either.
                        .chain(&base.apple_removed)
                        .collect();
                    for key in unknown {
                        *waiting.entry(key.clone()).or_default() +=
                            removed_now.get(key).copied().unwrap_or_default();
                    }
                }
                let cut = (next(4) == 0).then(|| next(2) as usize);
                if let Some(cut) = cut {
                    log.push(format!("{round}: appending fails after {cut}"));
                }
                world.sync_cut(cut);
                // R1: a sync removes no more of a song than Apple removed of it since the last.
                // R2: nor ever an entry that stays in Rune alone.
                for key in ["a", "b"] {
                    let by_sync = World::count(&world.removed_now, key);
                    if by_sync > removed_now.get(key).copied().unwrap_or_default() {
                        sync_failures.push(format!("R1 {key} at {round}"));
                    }
                }
                // R3: each entry a sync removes is one Apple removed this round, or one its list
                // cannot tell from it (see M3 above).
                for song in &world.removed_now {
                    let alike = world.alike(&song.id);
                    let removed_on_apple = apple_removed.iter().any(|(at, _, shown)| {
                        *at == round && shown.iter().any(|id| alike.contains(id))
                    });
                    let confused = confusable.iter().any(|(key, ids)| {
                        *key == song.key && ids.iter().any(|id| alike.contains(id))
                    });
                    let by_order = told_by_order.iter().any(|(at, held, keys)| {
                        *at <= round
                            && held.iter().any(|id| alike.contains(id))
                            && keys.contains(&song.key)
                    });
                    if !removed_on_apple && !confused && !by_order {
                        sync_failures.push(format!("R3 {} at {round}", song.id));
                    }
                }
                for id in &world.removed_local {
                    // Without the occurrences, which entries Rune added is told by their order
                    // alone (see M3 above).
                    let by_order = told_by_order.iter().any(|(at, held, keys)| {
                        *at <= round
                            && held.contains(id)
                            && keys.iter().any(|key| id.starts_with(key.as_str()))
                    });
                    if !by_order {
                        sync_failures.push(format!("R2 {id} at {round}"));
                    }
                }
                if blind {
                    let mut keys = world.pushing_keys();
                    keys.extend(replaced_now);
                    told_by_order.push((round, held_now, keys));
                }
                // And the entries of such a song Rune added that the sync took as the copy Apple
                // may hold, and did not append: those it holds that are not on Apple, nor
                // appended to it.
                for (key, ids) in &mut confusable[confused_from..] {
                    let lone = world.rune.iter().filter(|song| {
                        song.key == *key
                            && !world
                                .apple
                                .iter()
                                .chain(&world.hidden)
                                .any(|copy| copy.id == song.id)
                    });
                    ids.extend(lone.map(|song| song.id.clone()));
                }
                if blind {
                    note_blind(&world, &mut blind_pushes, &mut blind_refused);
                    blind_local.extend(world.local_now.iter().map(|id| id[..1].to_owned()));
                }
                blind = legacy && forget_at == round as u64;
                if blind {
                    log.push(format!("{round}: the occurrences are forgotten"));
                    world.forget_occurrences();
                }
            }
            let held_now: Vec<String> = blind_round(&world);
            let mut replaced_now = world.replaced_keys();
            replaced_now.extend(world.local.iter().map(|id| id[..1].to_owned()));
            if let Some(base) = &world.base {
                replaced_now.extend(base.apple_removed.iter().cloned());
            }
            // Apple shows everything, and lets the user append; the syncs settle, and remove
            // nothing.
            world.read_only = false;
            let mut settled = false;
            for _ in 0..6 {
                world.show(world.hidden.len());
                let changed = world.sync();
                if !world.removed_now.is_empty() {
                    sync_failures.push("R1 as the syncs settle".to_owned());
                }
                if blind {
                    note_blind(&world, &mut blind_pushes, &mut blind_refused);
                    blind_local.extend(world.local_now.iter().map(|id| id[..1].to_owned()));
                    let mut keys = world.pushing_keys();
                    keys.extend(replaced_now.iter().cloned());
                    told_by_order.push((3, held_now.clone(), keys));
                    blind = false;
                }
                if !changed && world.hidden.is_empty() {
                    settled = true;
                    break;
                }
            }
            let label = format!(
                "case {case} {log:?} -> rune={:?} apple={:?}",
                world.rune.iter().map(|song| &song.id).collect::<Vec<_>>(),
                world.apple.iter().map(|song| &song.id).collect::<Vec<_>>()
            );
            if !confusable.is_empty() {
                told_apart_by_none += 1;
            }
            for failure in &sync_failures {
                failures.push(format!("{failure} {label}"));
            }
            if !settled {
                failures.push(format!("M4 {label}"));
                continue;
            }
            for key in ["a", "b"] {
                let (rune, apple) = (
                    World::count(&world.rune, key),
                    World::count(&world.apple, key),
                );
                let slack = ambiguous.get(key).copied().unwrap_or_default();
                // Which entry a removal Apple made is of cannot be told without the occurrences,
                // while a copy of its song appended is not known by its entry, or while one is
                // owed of the song: it stays owed (see `merge_by_occurrence`), and the copy in
                // Rune.
                let waiting = waiting.get(key).copied().unwrap_or_default();
                let blind_local = blind_local.iter().filter(|local| *local == key).count();
                if rune > apple + slack + waiting + blind_local {
                    failures.push(format!("M1 {key} {label}"));
                }
                // The copies Rune removed that Apple still holds, which its API cannot remove.
                let kept_on_apple = rune_removed
                    .iter()
                    .filter(|song| song.key == key)
                    .filter(|song| {
                        let alike = world.alike(&song.id);
                        world.apple.iter().any(|copy| alike.contains(&copy.id))
                    })
                    .count();
                // A sync without the occurrences may append a copy Rune holds for one it added,
                // which Rune may remove then.
                let positional = if rune_removed.iter().any(|song| song.key == key) {
                    blind_pushes
                        .iter()
                        .filter(|(id, _)| id.starts_with(key))
                        .map(|(_, times)| times)
                        .sum()
                } else {
                    0
                };
                if apple > rune + kept_on_apple + slack + positional {
                    failures.push(format!("M2 {key} {label}"));
                }
            }
            // Every copy Rune held: those it added, and those both sides held or Rune took from
            // Apple.
            for song in &world.ever {
                let alike = world.alike(&song.id);
                let removed_on_apple = apple_removed
                    .iter()
                    .any(|(_, _, shown)| shown.iter().any(|id| alike.contains(id)));
                let told_by_order = told_by_order.iter().any(|(at, held, pushed)| {
                    held.iter().any(|id| alike.contains(id))
                        && pushed.contains(&song.key)
                        && apple_removed
                            .iter()
                            .any(|(round, key, _)| round >= at && *key == song.key)
                });
                // A copy of a song Apple changed so at a round that a sync could not tell from
                // the copy Apple changed.
                let confused = confusable
                    .iter()
                    .any(|(key, ids)| *key == song.key && ids.iter().any(|id| alike.contains(id)));
                if confused {
                    copies_confused += 1;
                } else {
                    copies_checked += 1;
                }
                if !removed_on_apple
                    && !told_by_order
                    && !confused
                    && !rune_removed.iter().any(|gone| gone.id == song.id)
                    && !world.rune.iter().any(|kept| kept.id == song.id)
                {
                    failures.push(format!("M3 {} {label}", song.id));
                }
            }
            // Without the occurrences, which entries Rune added is told by their order alone, and
            // a sync may take one appended before to append for another: once for each time it
            // does. No other copy is appended twice, and no more copies of a song are appended
            // than Rune added.
            for (id, times) in &world.pushes {
                let blind = blind_pushes.get(id).copied().unwrap_or_default()
                    + usize::from(blind_refused.contains(id));
                if *times > 1 + blind {
                    failures.push(format!("M5 {id} {label}"));
                }
            }
            for key in ["a", "b"] {
                let appended: usize = world
                    .pushes
                    .iter()
                    .filter(|(id, _)| id.starts_with(key))
                    .map(|(_, times)| times)
                    .sum();
                if appended > World::count(&added, key) {
                    failures.push(format!("M5 {key} appended {appended} {label}"));
                }
            }
        }
        // Some histories leave copies out of M3, but most are checked in full.
        assert!(
            told_apart_by_none < histories / 4 && copies_confused < copies_checked / 4,
            "{told_apart_by_none} of {histories} histories with copies left out of M3, \
             {copies_confused} copies left out and {copies_checked} checked"
        );
        assert!(
            failures.is_empty(),
            "{} of {histories} cases fail, as {:#?}",
            failures.len(),
            &failures[..failures.len().min(8)]
        );
    }

    /// R27 and R31 reviews: a state kept before occurrences were noted, with a copy of `a`
    /// appended that Apple does not show yet; Apple removes the copy of `a` it held, and shows the
    /// other at a later sync. Which entry Apple removed cannot be told even then: the removal
    /// stays owed, kept from sync to sync, and Rune removing a copy itself answers it.
    #[test]
    fn a_removal_put_off_while_a_copy_waits_stays_owed_until_rune_answers_it() {
        let mut world = World::new();
        for key in ["b", "a"] {
            let song = world.song(key);
            world.rune.push(song.clone());
            world.apple.push(song);
        }
        world.sync();
        let added = world.song("a");
        world.rune.push(added.clone());
        world.sync();
        assert_eq!(world.hidden.len(), 1);
        world.forget_occurrences();
        world.apple.retain(|song| song.key != "a");
        world.sync();
        assert_eq!(World::count(&world.rune, "a"), 2);
        let shown: Vec<Song> = std::mem::take(&mut world.hidden);
        world.apple.extend(shown);
        world.sync();
        world.sync();
        assert_eq!(World::count(&world.rune, "a"), 2);
        assert_eq!(World::count(&world.apple, "a"), 1);
        assert_eq!(world.base.as_ref().unwrap().apple_removed, ["a"]);
        let at = world.rune.iter().position(|song| song.key == "a").unwrap();
        world.rune.remove(at);
        world.sync();
        assert_eq!(World::count(&world.rune, "a"), 1);
        assert!(world.base.as_ref().unwrap().apple_removed.is_empty());
    }

    /// R28 review: the removal Rune owes Apple is named as the state names its songs, so one owed
    /// of a song first known by its library track, then by its catalog track, is still owed under
    /// its new name, and Rune removing a copy of it answers it.
    #[test]
    fn a_removal_owed_of_a_song_named_anew_is_still_owed() {
        let mut world = World::new();
        for key in ["b", "i.1"] {
            let song = world.song(key);
            world.rune.push(song.clone());
            world.apple.push(song);
        }
        world.sync();
        let added = world.song("i.1");
        world.rune.push(added);
        world.sync();
        world.forget_occurrences();
        world.apple.retain(|song| song.key != "i.1");
        world.sync();
        assert_eq!(world.base.as_ref().unwrap().apple_removed, ["i.1"]);
        // The song is known by its catalog id from now on, and the state is named so, as a
        // sync names it (see `SyncState::name_songs_by`).
        for song in world
            .rune
            .iter_mut()
            .chain(&mut world.apple)
            .chain(&mut world.hidden)
        {
            if song.key == "i.1" {
                song.key = "catalog:1".to_owned();
            }
        }
        let mut keys = super::super::state::SongKeys::default();
        keys.note("i.1", Some("1"));
        let mut state = super::super::state::SyncState {
            playlists: vec![world.base.take().unwrap()],
            ..Default::default()
        };
        state.name_songs_by(&keys);
        world.base = state.playlists.pop();
        let shown: Vec<Song> = std::mem::take(&mut world.hidden);
        world.apple.extend(shown);
        world.sync();
        world.sync();
        assert_eq!(world.base.as_ref().unwrap().apple_removed, ["catalog:1"]);
        let at = world
            .rune
            .iter()
            .position(|song| song.key == "catalog:1")
            .unwrap();
        world.rune.remove(at);
        world.sync();
        assert_eq!(World::count(&world.rune, "catalog:1"), 1);
        assert_eq!(World::count(&world.apple, "catalog:1"), 1);
        assert!(world.base.as_ref().unwrap().apple_removed.is_empty());
    }

    /// R30 review: Apple held `a`; Rune put a copy of `a` before it, appended and not shown yet,
    /// and the state lost which entry that was. Apple removes its `a`: the entry Rune added may
    /// be the one appended, so it is not removed while Apple does not show it, however many syncs
    /// run. Nor once Apple shows it: which entry Apple removed its list cannot tell, so the
    /// removal stays owed, and both entries stay where the user put them. A copy Rune adds
    /// meanwhile is none the removal may be of, and stays too (R31 review).
    #[test]
    fn an_entry_that_may_be_one_appended_is_not_removed_for_a_guess() {
        let mut world = World::new();
        let (b, old) = (world.song("b"), world.song("a"));
        world.rune.extend([b.clone(), old.clone()]);
        world.apple.extend([b.clone(), old.clone()]);
        world.sync();
        let new = world.song("a");
        world.rune.insert(0, new.clone());
        world.sync();
        assert_eq!(world.hidden.len(), 1);
        world.forget_occurrences();
        world.apple.retain(|song| song.id != old.id);
        let ids = |songs: &[Song]| songs.iter().map(|song| song.id.clone()).collect::<Vec<_>>();
        let entries = [new.id.clone(), b.id.clone(), old.id.clone()];
        for _ in 0..3 {
            world.sync();
            assert_eq!(ids(&world.rune), entries);
        }
        world.show(1);
        world.sync();
        world.sync();
        assert_eq!(ids(&world.rune), entries);
        assert_eq!(ids(&world.apple), [b.id, new.id]);
        assert_eq!(world.base.as_ref().unwrap().apple_removed, ["a"]);
    }

    /// R32 review: from a state kept before occurrences were noted, Apple removes its `a`, which
    /// Rune owes, of the one entry it held. Rune adds a new `a`, which Apple shows. Then Rune
    /// removes the old entry, which answers what it owes, as Apple removes the new copy, which
    /// is removed: Rune holds `b` alone, and owes nothing.
    #[test]
    fn a_removal_owed_is_answered_by_the_entry_rune_removes_beside_another_apple_makes() {
        let mut world = World::new();
        let (b, old) = (world.song("b"), world.song("a"));
        world.rune.extend([b.clone(), old.clone()]);
        world.apple.extend([b.clone(), old.clone()]);
        world.sync();
        world.forget_occurrences();
        world.apple.retain(|song| song.id != old.id);
        world.sync();
        assert_eq!(world.base.as_ref().unwrap().apple_removed, ["a"]);
        let new = world.song("a");
        world.rune.push(new.clone());
        world.sync();
        world.show(1);
        world.sync();
        world.rune.retain(|song| song.id != old.id);
        world.apple.retain(|song| song.id != new.id);
        let ids = |songs: &[Song]| songs.iter().map(|song| song.id.clone()).collect::<Vec<_>>();
        for _ in 0..2 {
            world.sync();
            assert_eq!(ids(&world.rune), std::slice::from_ref(&b.id));
            assert!(world.base.as_ref().unwrap().apple_removed.is_empty());
        }
    }

    /// R33 review: from a state kept before occurrences were noted, Apple removes its `a`, which
    /// Rune owes; at a later sync Apple adds a new copy of `a`. That copy comes in, and what Rune
    /// owes stays owed: one does not answer the other.
    #[test]
    fn a_copy_apple_adds_of_a_song_rune_owes_a_removal_of_comes_in() {
        let mut world = World::new();
        let (b, old) = (world.song("b"), world.song("a"));
        world.rune.extend([b.clone(), old.clone()]);
        world.apple.extend([b.clone(), old.clone()]);
        world.sync();
        world.forget_occurrences();
        world.apple.retain(|song| song.id != old.id);
        world.sync();
        assert_eq!(world.base.as_ref().unwrap().apple_removed, ["a"]);
        let new = world.song("a");
        world.apple.push(new.clone());
        world.sync();
        world.sync();
        let ids = |songs: &[Song]| songs.iter().map(|song| song.id.clone()).collect::<Vec<_>>();
        assert_eq!(ids(&world.rune), [b.id, old.id, new.id]);
        assert_eq!(world.base.as_ref().unwrap().apple_removed, ["a"]);
    }

    /// R33 review: what Rune owes of a song is answered by the user removing any entry of it in
    /// Rune, not only one it may be of, as the sync report tells.
    #[test]
    fn a_removal_owed_is_answered_by_any_entry_of_its_song_rune_removes() {
        let mut world = World::new();
        let (b, old) = (world.song("b"), world.song("a"));
        world.rune.extend([b.clone(), old.clone()]);
        world.apple.extend([b.clone(), old.clone()]);
        world.sync();
        world.forget_occurrences();
        world.apple.retain(|song| song.id != old.id);
        world.sync();
        let new = world.song("a");
        world.rune.push(new.clone());
        world.sync();
        world.show(1);
        world.sync();
        world.rune.retain(|song| song.id != new.id);
        world.sync();
        world.sync();
        assert!(world.base.as_ref().unwrap().apple_removed.is_empty());
        let ids = |songs: &[Song]| songs.iter().map(|song| song.id.clone()).collect::<Vec<_>>();
        assert_eq!(ids(&world.rune), [b.id, old.id]);
    }

    /// R34 review: an entry that stayed in Rune alone, noted as appended by a sync that stopped
    /// before it kept its base, is appended, whether Apple shows it yet or not: it is not
    /// appended again.
    #[test]
    fn an_entry_noted_as_appended_is_not_taken_for_one_rune_alone_holds() {
        let ids = |list: &[&str]| list.iter().map(|id| (*id).to_owned()).collect::<Vec<_>>();
        let base = PlaylistBase {
            apple_id: "p".into(),
            rune_id: "r".into(),
            name: "N".into(),
            group: "G".into(),
            rune_name: "N".into(),
            rune_group: "G".into(),
            can_edit: true,
            apple_tracks: keys("b"),
            apple_removed: Vec::new(),
            apple_removed_from: Vec::new(),
            rune_tracks: keys("b a"),
            rune_occurrences: ids(&["eb", "el"]),
            appended: keys("a"),
            appended_occurrences: ids(&["el"]),
            appended_maybe: Vec::new(),
            rune_local: ids(&["el"]),
            rune_local_tracks: keys("a"),
            pending_import: false,
        };
        for apple in [keys("b"), keys("b a")] {
            let plan = plan_songs(Some(&base), &apple, &keys("b a"), &ids(&["eb", "el"]), true);
            assert!(plan.merge.push.is_empty(), "{apple:?} {:?}", plan.merge);
            assert_eq!(plan.merge.rune, [Merged::Kept(0), Merged::Kept(1)]);
        }
    }

    /// R34 review: from a state kept before occurrences were noted, Rune owes a removal of `a`,
    /// of its old entry. Rune adds a new `a`, which Apple shows. Then both sides remove the new
    /// copy: that is one removal, which answers nothing more. The old entry stays, still owed.
    #[test]
    fn a_copy_both_sides_remove_is_one_removal() {
        let mut world = World::new();
        let (b, old) = (world.song("b"), world.song("a"));
        world.rune.extend([b.clone(), old.clone()]);
        world.apple.extend([b.clone(), old.clone()]);
        world.sync();
        world.forget_occurrences();
        world.apple.retain(|song| song.id != old.id);
        world.sync();
        let new = world.song("a");
        world.rune.push(new.clone());
        world.sync();
        world.show(1);
        world.sync();
        world.rune.retain(|song| song.id != new.id);
        world.apple.retain(|song| song.id != new.id);
        world.sync();
        world.sync();
        let ids = |songs: &[Song]| songs.iter().map(|song| song.id.clone()).collect::<Vec<_>>();
        assert_eq!(ids(&world.rune), [b.id, old.id]);
        assert_eq!(world.base.as_ref().unwrap().apple_removed, ["a"]);
    }

    /// R34 review: what Rune owes of a song is answered by the user removing an entry of it
    /// that Apple never held too: one that stays in Rune alone, or one appended that Apple does
    /// not show yet.
    #[test]
    fn a_removal_owed_is_answered_by_an_entry_apple_never_held_that_rune_removes() {
        for alone in [true, false] {
            let mut world = World::new();
            let (b, old) = (world.song("b"), world.song("a"));
            world.rune.extend([b.clone(), old.clone()]);
            world.apple.extend([b.clone(), old.clone()]);
            world.sync();
            world.forget_occurrences();
            world.apple.retain(|song| song.id != old.id);
            world.sync();
            world.read_only = alone;
            let new = world.song("a");
            world.rune.push(new.clone());
            world.sync();
            world.rune.retain(|song| song.id != new.id);
            world.sync();
            assert!(
                world.base.as_ref().unwrap().apple_removed.is_empty(),
                "{alone}"
            );
        }
    }

    /// R33 review (Opus): Apple lets the user append no longer, and Rune adds `a`, which stays in
    /// Rune alone. Apple adds a copy of `a` of its own, then removes it: that copy comes in and
    /// goes, and Rune's own stays, however the playlist may be appended to by then.
    #[test]
    fn a_copy_rune_alone_holds_is_none_apple_adds_and_removes() {
        for can_edit_last in [false, true] {
            let mut world = World::new();
            let b = world.song("b");
            world.rune.push(b.clone());
            world.apple.push(b.clone());
            world.read_only = true;
            world.sync();
            let mine = world.song("a");
            world.rune.push(mine.clone());
            world.sync();
            let theirs = world.song("a");
            world.apple.push(theirs.clone());
            world.sync();
            world.apple.retain(|song| song.id != theirs.id);
            world.read_only = !can_edit_last;
            world.sync();
            world.show(1);
            world.sync();
            assert!(
                world.rune.iter().any(|song| song.id == mine.id),
                "{can_edit_last}"
            );
            assert_eq!(World::count(&world.rune, "a"), 1, "{can_edit_last}");
        }
    }

    /// R32 review: both sides held `b a`; Apple lets the user append no longer, and Rune puts a
    /// new copy of `a` first, which stays in Rune alone. Apple removes its `a`: the copy both
    /// sides held goes, and Rune's own stays.
    #[test]
    fn a_removal_on_apple_takes_no_entry_that_stays_in_rune_alone() {
        let mut world = World::new();
        let (b, old) = (world.song("b"), world.song("a"));
        world.rune.extend([b.clone(), old.clone()]);
        world.apple.extend([b.clone(), old.clone()]);
        world.sync();
        world.read_only = true;
        let new = world.song("a");
        world.rune.insert(0, new.clone());
        world.sync();
        assert!(world.hidden.is_empty());
        world.apple.retain(|song| song.id != old.id);
        world.sync();
        world.sync();
        let ids = |songs: &[Song]| songs.iter().map(|song| song.id.clone()).collect::<Vec<_>>();
        assert_eq!(ids(&world.rune), [new.id, b.id]);
    }

    /// R31 review: as above, while Apple does not show the copy appended yet; then Apple lets
    /// the user append no longer, and Rune adds another copy of `a`, which stays in Rune alone.
    /// The removal owed is of the entries Rune held as Apple made it: never of that copy.
    #[test]
    fn a_removal_owed_takes_no_entry_added_after_it() {
        let mut world = World::new();
        let (b, old) = (world.song("b"), world.song("a"));
        world.rune.extend([b.clone(), old.clone()]);
        world.apple.extend([b.clone(), old.clone()]);
        world.sync();
        let new = world.song("a");
        world.rune.insert(0, new.clone());
        world.sync();
        world.forget_occurrences();
        world.apple.retain(|song| song.id != old.id);
        world.sync();
        world.read_only = true;
        let later = world.song("a");
        world.rune.push(later.clone());
        let ids = |songs: &[Song]| songs.iter().map(|song| song.id.clone()).collect::<Vec<_>>();
        for _ in 0..3 {
            world.sync();
            assert_eq!(
                ids(&world.rune),
                [
                    new.id.clone(),
                    b.id.clone(),
                    old.id.clone(),
                    later.id.clone()
                ]
            );
        }
        assert_eq!(world.base.as_ref().unwrap().apple_removed, ["a"]);
    }

    /// R30 review (Opus): both sides held `a1 a2`; Rune put `a3` between them, appended and not
    /// shown yet, and the state lost which entry that was. Both sides remove `a2`. Rune's removal
    /// answers Apple's, whichever entry may be the one appended: `a1`, which neither side
    /// removed, stays.
    #[test]
    fn a_copy_neither_side_removed_stays_while_the_entry_appended_is_not_known() {
        let mut world = World::new();
        let (a1, a2) = (world.song("a"), world.song("a"));
        world.rune.extend([a1.clone(), a2.clone()]);
        world.apple.extend([a1.clone(), a2.clone()]);
        world.sync();
        let a3 = world.song("a");
        world.rune.insert(1, a3.clone());
        world.sync();
        world.forget_occurrences();
        world.sync();
        world.rune.retain(|song| song.id != a2.id);
        world.apple.retain(|song| song.id != a2.id);
        world.sync();
        world.show(1);
        world.sync();
        world.sync();
        let ids = |songs: &[Song]| songs.iter().map(|song| song.id.clone()).collect::<Vec<_>>();
        assert_eq!(ids(&world.rune), [a1.id.clone(), a3.id.clone()]);
        assert_eq!(ids(&world.apple), [a1.id, a3.id]);
    }

    /// R29 and R30 reviews: from a state kept before occurrences were noted, with a copy of `a`
    /// appended, Apple removes a copy of `a` it held and shows the one appended in the same
    /// interval, which its list cannot tell, and removes one more later. Any entry of `a` Rune
    /// held may be the one appended, which Apple may not show yet: none is removed, and the
    /// removals wait, however many syncs run. The user removing the copies in Rune settles them,
    /// with nothing left waiting.
    #[test]
    fn a_removal_takes_no_entry_that_may_be_one_appended() {
        let mut world = World::new();
        for _ in 0..2 {
            let song = world.song("a");
            world.rune.push(song.clone());
            world.apple.push(song);
        }
        world.sync();
        let added = world.song("a");
        world.rune.push(added);
        world.sync();
        world.forget_occurrences();
        world.apple.remove(0);
        world.show(1);
        world.sync();
        world.apple.remove(0);
        for _ in 0..3 {
            world.sync();
            assert_eq!(World::count(&world.rune, "a"), 3);
        }
        assert_eq!(World::count(&world.apple, "a"), 1);
        world.rune.truncate(1);
        world.sync();
        world.sync();
        assert_eq!(World::count(&world.rune, "a"), 1);
        assert_eq!(World::count(&world.apple, "a"), 1);
        assert!(world.base.as_ref().unwrap().apple_removed.is_empty());
    }

    /// R29 review: both sides held `a`; Rune appended a copy of it and removed that copy, still
    /// not shown, at a sync before; then Apple removes its `a`, and Rune adds `b`. The copy Rune
    /// removed before Apple showed it is no copy Apple held beyond Rune's: Rune's `a` goes. Nor
    /// is it a copy Rune removed since.
    #[test]
    fn a_copy_removed_at_a_sync_before_apple_showed_it_answers_no_later_removal_of_apple_s() {
        let mut world = World::new();
        let held = world.song("a");
        world.rune.push(held.clone());
        world.apple.push(held);
        world.sync();
        let sent = world.song("a");
        world.rune.push(sent);
        world.sync();
        assert_eq!(world.hidden.len(), 1);
        world.rune.pop();
        world.sync();
        world.apple.clear();
        let added = world.song("b");
        world.rune.push(added.clone());
        world.sync();
        let rune: Vec<&str> = world.rune.iter().map(|song| song.id.as_str()).collect();
        assert_eq!(rune, [added.id.as_str()]);
        // Nor does it count as one Rune removed since: both sides removing one of two `a`
        // leaves one.
        let mut world = World::new();
        for _ in 0..2 {
            let held = world.song("a");
            world.rune.push(held.clone());
            world.apple.push(held);
        }
        world.sync();
        let sent = world.song("a");
        world.rune.push(sent);
        world.sync();
        world.rune.pop();
        world.sync();
        world.rune.remove(0);
        world.apple.remove(1);
        world.sync();
        assert_eq!(World::count(&world.rune, "a"), 1);
    }

    /// R28 review, found by the simulation: Apple held a copy of `a` Rune removed before, which
    /// its API could not remove, and a copy Rune holds; the user removes one of them on Apple, and
    /// adds a copy of `a` in Rune. Which copy Apple removed cannot be told, so it counts as the one
    /// Rune removed before: Rune keeps both of its copies and appends the new one.
    #[test]
    fn a_removal_on_apple_of_a_song_rune_removed_a_copy_of_before_takes_that_copy_first() {
        let (base_apple, base_rune) = (keys("a a"), keys("a"));
        let merge = merge_tracks(
            Some((&base_apple, &base_rune)),
            &keys("a"),
            &keys("a a"),
            Some(&[true, false]),
            true,
        );
        assert_eq!(merge.rune, [Merged::Kept(0), Merged::Kept(1)], "{merge:?}");
        assert_eq!(merge.push, [1]);
        let by_count = merge_tracks(
            Some((&base_apple, &base_rune)),
            &keys("a"),
            &keys("a a"),
            None,
            true,
        );
        assert_eq!(
            by_count.rune,
            [Merged::Kept(0), Merged::Kept(1)],
            "{by_count:?}"
        );
        assert_eq!(by_count.push, [1]);
    }

    /// R28 review: both sides held two copies of `a`; Rune removed one, and Apple added one:
    /// each side changed what it did, so Rune keeps its copy and takes the one Apple added. But a
    /// copy Rune appended and removed before Apple showed it is not taken back when Apple shows
    /// it, as a sync tells it from one Apple added (see `PlaylistBase::confirm_appended_at`).
    #[test]
    fn a_copy_apple_added_beside_one_rune_removed_of_its_song_comes_in() {
        let base = keys("a a");
        let merge = merge_tracks(
            Some((&base, &base)),
            &keys("a a a"),
            &keys("a"),
            Some(&[true]),
            true,
        );
        assert_eq!(merge.rune.len(), 2, "{merge:?}");
        assert_eq!(merge.pulled, 1);
        let by_count = merge_tracks(Some((&base, &base)), &keys("a a a"), &keys("a"), None, true);
        assert_eq!(by_count.rune.len(), 2, "{by_count:?}");
        // Rune held `a` and a copy of it appended, and removed that copy; Apple shows it later.
        // The copy shown is the one appended, not one Apple added: Rune does not take it back.
        let mut world = World::new();
        let held = world.song("a");
        world.rune.push(held.clone());
        world.apple.push(held);
        world.sync();
        let sent = world.song("a");
        world.rune.push(sent);
        world.sync();
        world.rune.pop();
        world.sync();
        world.show(1);
        world.sync();
        world.sync();
        assert_eq!(World::count(&world.rune, "a"), 1);
        assert_eq!(World::count(&world.apple, "a"), 2);
    }

    /// R26 review: Apple held `b a`, with a copy of `a` appended that it does not show yet, and
    /// removed its `a`; Rune holds the copy appended first, then `b`, then the copy Apple held:
    /// that one goes, and the copy waiting for Apple stays.
    #[test]
    fn the_copy_apple_removed_goes_and_the_one_it_does_not_show_yet_stays() {
        let (base_apple, base_rune) = (keys("b a"), keys("a b a"));
        let merge = merge_tracks_with(
            Some((&base_apple, &base_rune)),
            &keys("b"),
            &keys("a b a"),
            Some(Occurrences {
                was: &[Was::Sent, Was::Held, Was::Held],
                unknown: &[],
                sent_held: &keys("a"),
                owed_from: None,
                owed_answered: &[],
                removed_unseen: &[],
            }),
            &keys("a"),
            &[],
            true,
        );
        assert_eq!(merge.rune, [Merged::Kept(0), Merged::Kept(1)]);
        assert_eq!(merge.push, Vec::<usize>::new());
        assert_eq!(merge.removed, 1);
    }

    #[test]
    fn a_merge_holds_of_each_song_between_what_the_sides_hold() {
        // However the sides and their bases stand, Rune is left with no fewer of a song than
        // both sides hold, and no more than either does: no song is removed twice, nor added
        // twice.
        let lists = lists();
        for base_apple in &lists {
            for base_rune in &lists {
                for apple in &lists {
                    for rune in &lists {
                        let merge =
                            merge_tracks(Some((base_apple, base_rune)), apple, rune, None, true);
                        let kept: Vec<&str> = merge
                            .rune
                            .iter()
                            .map(|merged| match merged {
                                Merged::Kept(at) => rune[*at].as_str(),
                                Merged::Pulled(at) => apple[*at].as_str(),
                            })
                            .collect();
                        for key in ["a", "b"] {
                            let count =
                                |list: &[String]| list.iter().filter(|kept| *kept == key).count();
                            let held = kept.iter().filter(|kept| **kept == key).count();
                            let (apple, rune) = (count(apple), count(rune));
                            assert!(
                                apple.min(rune) <= held && held <= apple.max(rune),
                                "{base_apple:?} {base_rune:?} {apple} {rune}: {held} of {key}"
                            );
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn a_field_follows_the_side_that_changed_and_keeps_runes_change() {
        assert_eq!(
            merge_field(Some(("A", "A")), "B", "A", None),
            FieldMerge::TakeApple
        );
        assert_eq!(
            merge_field(Some(("A", "A")), "A", "R", None),
            FieldMerge::Drift
        );
        assert_eq!(
            merge_field(Some(("A", "A")), "B", "R", None),
            FieldMerge::Drift
        );
        assert_eq!(
            merge_field(Some(("A", "A")), "B", "B", None),
            FieldMerge::Keep
        );
        // Drift from before is kept, and not counted again, until Apple changes it once more.
        assert_eq!(
            merge_field(Some(("A", "R")), "A", "R", None),
            FieldMerge::Keep
        );
        assert_eq!(
            merge_field(Some(("A", "R")), "B", "R", None),
            FieldMerge::TakeApple
        );
        // Bound for the first time.
        assert_eq!(merge_field(None, "A", "A", None), FieldMerge::Keep);
        assert_eq!(merge_field(None, "A", "R", None), FieldMerge::Drift);
        assert_eq!(
            merge_field(None, "Work", "Apple Music", Some("Apple Music")),
            FieldMerge::TakeApple
        );
    }
}
