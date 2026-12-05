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
}

/// What a sync knows of the entries of a Rune playlist by their occurrences (see `Was`).
#[derive(Clone, Copy, Debug)]
pub(crate) struct Occurrences<'a> {
    /// What each entry was, in order.
    pub(crate) was: &'a [Was],
    /// Whether the entries appended that Apple does not show yet are told as `Was::Sent`. When
    /// they are not, no entry of such a song is removed as Apple removed it: which entry Apple
    /// holds, and which it may show later, cannot be told.
    pub(crate) sent_known: bool,
    /// Which entries the removals Rune owes Apple (see `TrackMerge::deferred`) may be of, in
    /// order; None when that is not known, and any entry Rune held may be.
    pub(crate) owed_from: Option<&'a [bool]>,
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
        sent_known: true,
        owed_from: None,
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
/// last sync, but not a song Rune removed itself; what Rune added since that Apple lacks is
/// appended on Apple. What each entry was is told by its occurrence, when `occurrences` are known
/// (see `merge_by_occurrence`), else by the counts of each song (see `merge_by_count`).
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
            !owed.is_empty(),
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
    let (push, read_only_adds) = if can_edit {
        (missing, 0)
    } else {
        (Vec::new(), missing.len())
    };
    TrackMerge {
        rune: merged,
        push,
        pulled: pulled.len(),
        read_only_adds,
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
    if apple == base_apple && rune == base_rune {
        return Some(TrackMerge {
            rune: (0..rune.len()).map(Merged::Kept).collect(),
            ..TrackMerge::default()
        });
    }
    // Not while Rune owes Apple a removal: what Apple held is told by its songs and those owed.
    if rune != base_rune || rune != base_apple || !awaiting.is_empty() || owing {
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
/// since, pulled into Rune unless Rune removed the song or keeps as many of it as Apple holds,
/// the counts of drift, and the merge.
#[allow(clippy::too_many_arguments)]
fn merge_rest(
    (base_apple, base_rune): (&[String], &[String]),
    apple: &[String],
    rune: &[String],
    removing: &HashSet<usize>,
    rune_removed: &HashMap<&str, usize>,
    push: Vec<usize>,
    deferred: Vec<String>,
    can_edit: bool,
) -> TrackMerge {
    let apple_counts = counts(apple);
    let mut merged: Vec<Merged> = (0..rune.len())
        .filter(|at| !removing.contains(at))
        .map(Merged::Kept)
        .collect();
    let mut holds: HashMap<&str, usize> = HashMap::new();
    for at in (0..rune.len()).filter(|at| !removing.contains(at)) {
        *holds.entry(rune[at].as_str()).or_default() += 1;
    }
    let mut pulled = 0;
    for at in added_positions(apple, &counts(base_apple)) {
        let key = apple[at].as_str();
        let held = holds.entry(key).or_default();
        if rune_removed.contains_key(key) || *held >= apple_counts[key] {
            continue;
        }
        *held += 1;
        merged.push(Merged::Pulled(at));
        pulled += 1;
    }
    let (push, read_only_adds) = if can_edit {
        (push, 0)
    } else {
        (Vec::new(), push.len())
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
        read_only_adds,
        deferred,
        deferred_from: Vec::new(),
    }
}

/// Merges a playlist as `merge_tracks_with` does, the entries told apart by the counts of each
/// song alone: what Apple removed since is removed in Rune, its first entries of the song first,
/// but for as many of the song as Rune removed itself, never below what Apple holds of it, and
/// never more than Rune still holds of what it held: both removing one of two leaves one, whether
/// at one sync or at two. The later copies of a song count as those Rune added. No entry of a
/// song is removed while one appended of it, `deferred`, waits for Apple to show it, as which
/// entry Apple holds cannot be told.
fn merge_by_count(
    base: (&[String], &[String]),
    apple: &[String],
    rune: &[String],
    deferred: &HashMap<&str, usize>,
    owing: bool,
    can_edit: bool,
) -> TrackMerge {
    if let Some(merge) = merge_unchanged(base, apple, rune, deferred, owing) {
        return merge;
    }
    let (base_apple, base_rune) = base;
    let (apple_counts, rune_counts) = (counts(apple), counts(rune));
    let base_rune_counts = counts(base_rune);
    let rune_removed = removed_counts(&base_rune_counts, &rune_counts);
    let mut apple_removed = removed_counts(&counts(base_apple), &apple_counts);
    for (key, left) in &mut apple_removed {
        let rune_gone = rune_removed.get(key).copied().unwrap_or_default();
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
            .saturating_sub(rune_gone)
            .min(above_apple)
            .min(based_left);
    }
    let held_off = defer(&mut apple_removed, |key| deferred.contains_key(key));
    let mut removing = HashSet::new();
    for (at, key) in rune.iter().enumerate() {
        if let Some(left) = apple_removed.get_mut(key.as_str())
            && *left > 0
        {
            *left -= 1;
            removing.insert(at);
        }
    }
    // What Rune added since the last sync, unless Apple holds as many of the song already.
    let added: HashSet<usize> = added_positions(rune, &base_rune_counts)
        .into_iter()
        .collect();
    let deferred_from: Vec<usize> = (0..rune.len())
        .filter(|at| !added.contains(at) && held_off.contains(&rune[*at]))
        .collect();
    let mut on_apple = apple_counts.clone();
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
            &rune_removed,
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
/// - Of what Apple removed since, but for as many of the song as Rune removed itself, and never
///   below what Apple holds of it, Rune removes the entries it held that Apple held too, first to
///   last: never one it added, nor one appended that Apple does not show yet, which Apple did not
///   remove. While those cannot be told (see `Occurrences::sent_known`), no entry of such a song
///   is removed.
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
    // Which entry of a song Apple shows, and which it may show later, cannot be told.
    let deferred = |key: &str| !occurrences.sent_known && awaiting.contains_key(key);
    if (0..rune.len()).all(|at| was(at) == Was::Held) {
        let deferred: HashMap<&str, usize> = awaiting
            .iter()
            .filter(|(key, _)| deferred(key))
            .map(|(key, count)| (*key, *count))
            .collect();
        if let Some(merge) = merge_unchanged(base, apple, rune, &deferred, owing) {
            return merge;
        }
    }
    let (base_apple, base_rune) = base;
    let (apple_counts, rune_counts) = (counts(apple), counts(rune));
    let held_counts = counts(
        rune.iter()
            .enumerate()
            .filter(|(at, _)| was(*at) != Was::Added)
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
    let mut apple_removed = removed_counts(&counts(base_apple), &apple_counts);
    for (key, left) in &mut apple_removed {
        let sent_removed = if occurrences.sent_known {
            awaiting
                .get(key)
                .copied()
                .unwrap_or_default()
                .saturating_sub(sent_now.get(key).copied().unwrap_or_default())
        } else {
            0
        };
        let rune_gone = rune_removed
            .get(key)
            .copied()
            .unwrap_or_default()
            .saturating_sub(sent_removed);
        let above_apple = rune_counts
            .get(key)
            .copied()
            .unwrap_or_default()
            .saturating_sub(apple_counts.get(key).copied().unwrap_or_default());
        *left = left.saturating_sub(rune_gone).min(above_apple);
    }
    // Put off, a removal Rune owed before may be of the entries it was before, and one Apple
    // made since of any entry Rune held.
    let fresh: HashSet<&str> = apple_removed
        .iter()
        .filter(|(key, left)| **left > owed.get(**key).copied().unwrap_or_default())
        .map(|(key, _)| *key)
        .collect();
    let held_off = defer(&mut apple_removed, deferred);
    let deferred_from: Vec<usize> = (0..rune.len())
        .filter(|at| {
            let key = rune[*at].as_str();
            held_off.iter().any(|owed| owed == key)
                && was(*at) != Was::Added
                && (owed_from(*at) && owed.contains_key(key) || fresh.contains(key))
        })
        .collect();
    // What Rune owed is removed from the entries it may be of first, then what Apple removed
    // since from any entry Rune held.
    let mut removing = HashSet::new();
    let mut owing_now: HashMap<&str, usize> = owed
        .iter()
        .map(|(key, owed)| {
            let left = apple_removed.get(key).copied().unwrap_or_default();
            (*key, (*owed).min(left))
        })
        .collect();
    for (at, key) in rune.iter().enumerate() {
        if was(at) == Was::Held
            && owed_from(at)
            && let Some(owe) = owing_now.get_mut(key.as_str())
            && *owe > 0
            && let Some(left) = apple_removed.get_mut(key.as_str())
            && *left > 0
        {
            *owe -= 1;
            *left -= 1;
            removing.insert(at);
        }
    }
    // What is owed of entries Rune no longer holds was answered by Rune removing them.
    for (key, owe) in &owing_now {
        if let Some(left) = apple_removed.get_mut(key) {
            *left = left.saturating_sub(*owe);
        }
    }
    for (at, key) in rune.iter().enumerate() {
        if was(at) == Was::Held
            && !removing.contains(&at)
            && let Some(left) = apple_removed.get_mut(key.as_str())
            && *left > 0
        {
            *left -= 1;
            removing.insert(at);
        }
    }
    let mut wanted: HashMap<&str, usize> = HashMap::new();
    for at in (0..rune.len()).filter(|at| !removing.contains(at)) {
        *wanted.entry(rune[at].as_str()).or_default() += 1;
    }
    for (key, wanted) in &mut wanted {
        let on_apple = apple_counts.get(key).copied().unwrap_or_default()
            + awaiting.get(key).copied().unwrap_or_default();
        *wanted = wanted.saturating_sub(on_apple);
    }
    let mut push = Vec::new();
    for (at, key) in rune.iter().enumerate() {
        if was(at) == Was::Added
            && let Some(left) = wanted.get_mut(key.as_str())
            && *left > 0
        {
            *left -= 1;
            push.push(at);
        }
    }
    TrackMerge {
        deferred_from,
        ..merge_rest(
            base,
            apple,
            rune,
            &removing,
            &rune_removed,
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
    /// The occurrences of their entries, when known.
    unconfirmed_occurrences: Option<Vec<String>>,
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
            unconfirmed_occurrences: Some(Vec::new()),
            confirmed: None,
        };
    };
    let (confirmed, missing) = base.confirm_appended_at(apple);
    let unconfirmed: Vec<String> = missing
        .iter()
        .map(|at| base.appended[*at].clone())
        .collect();
    let sent = if missing.is_empty() {
        Some(Vec::new())
    } else {
        base.appended_occurrences_at(&missing)
    };
    let was = base.entries_were(occurrences, sent.as_deref().unwrap_or_default());
    // The entries the removals Rune owes Apple may be of, when they are known.
    let owed_from: Option<Vec<bool>> = (!base.apple_removed_from.is_empty()).then(|| {
        occurrences
            .iter()
            .map(|occurrence| base.apple_removed_from.contains(occurrence))
            .collect()
    });
    let merge = merge_tracks_with(
        Some((&confirmed, &base.rune_tracks)),
        apple,
        rune,
        was.as_deref().map(|was| Occurrences {
            was,
            sent_known: sent.is_some(),
            owed_from: owed_from.as_deref(),
        }),
        &unconfirmed,
        &base.apple_removed,
        can_edit,
    );
    SongsPlan {
        merge,
        unconfirmed,
        unconfirmed_occurrences: sent,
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
        let unpushed: HashSet<usize> = pushing[pushed..]
            .iter()
            .copied()
            .chain(held_back.iter().copied())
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
        let appended = self
            .unconfirmed
            .iter()
            .cloned()
            .chain(pushing[..pushed].iter().map(|at| rune[*at].clone()))
            .collect();
        // Known only while those of the songs not shown yet are.
        let appended_occurrences = match &self.unconfirmed_occurrences {
            Some(sent) => sent
                .iter()
                .cloned()
                .chain(pushing[..pushed].iter().map(|at| occurrences[*at].clone()))
                .collect(),
            None => Vec::new(),
        };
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

    fn merge(base: Option<(&str, &str)>, apple: &str, rune: &str, can_edit: bool) -> Case {
        let (apple, rune) = (keys(apple), keys(rune));
        let base = base.map(|(apple, rune)| (keys(apple), keys(rune)));
        let merge = merge_tracks(
            base.as_ref()
                .map(|(apple, rune)| (apple.as_slice(), rune.as_slice())),
            &apple,
            &rune,
            None,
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
        let merge = merge_tracks(Some((&rune, &rune)), &keys("a a b"), &rune, None, true);
        assert_eq!(
            merge.rune,
            [Merged::Kept(0), Merged::Kept(2), Merged::Kept(1)]
        );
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
        // A song Apple added that Rune removed meanwhile stays removed.
        let case = merge(Some(("a b", "a b")), "a b b", "a", true);
        assert_eq!(case.merged, "a");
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
                sent_known: true,
                owed_from: None,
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
    fn reference_merge(
        (base_apple, base_rune): (&[String], &[String]),
        apple: &[String],
        rune: &[String],
        was: &[Was],
        awaiting: &[String],
        removed_held: &[String],
        sent_known: bool,
    ) -> (Vec<Merged>, Vec<usize>, Vec<String>) {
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
        let deferred = |key: &str| !sent_known && count(awaiting, key) > 0;
        // Nothing changed, or Rune held just what Apple held: as it was, or as Apple has it.
        if copies.iter().all(|copy| copy.was == Was::Held) {
            if apple == base_apple && rune == base_rune {
                return (
                    (0..rune.len()).map(Merged::Kept).collect(),
                    Vec::new(),
                    Vec::new(),
                );
            }
            if rune == base_rune && rune == base_apple && !awaiting.iter().any(|key| deferred(key))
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
            let rune_gone = if sent_known {
                count(removed_held, key)
            } else {
                count(base_rune, key).saturating_sub(of(key, &[Was::Held, Was::Sent]))
            };
            let apple_gone = count(base_apple, key).saturating_sub(count(apple, key));
            let mut remove = apple_gone
                .saturating_sub(rune_gone)
                .min(count(rune, key).saturating_sub(count(apple, key)));
            if deferred(key) {
                held_off.extend(std::iter::repeat_n(key.to_owned(), remove));
                remove = 0;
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
            let mut wanted = kept(key).saturating_sub(count(apple, key) + count(awaiting, key));
            for copy in &copies {
                if wanted > 0 && copy.key == key && copy.was == Was::Added {
                    pushed.push(copy.at);
                    wanted -= 1;
                }
            }
        }
        pushed.sort_unstable();
        // What Apple added since, the later copies of a song beyond what it held, unless Rune
        // removed the song, or keeps as many of it as Apple holds.
        let mut seen: HashMap<&str, usize> = HashMap::new();
        let mut holds: HashMap<&str, usize> =
            ["a", "b"].iter().map(|key| (*key, kept(key))).collect();
        for (at, key) in apple.iter().enumerate() {
            let seen = seen.entry(key).or_default();
            *seen += 1;
            if *seen <= count(base_apple, key) {
                continue;
            }
            let rune_gone = count(base_rune, key).saturating_sub(of(key, &[Was::Held, Was::Sent]));
            let held = holds.entry(key).or_default();
            if rune_gone > 0 || *held >= count(apple, key) {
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
    /// songs, merged with occurrences known, or with those of the entries Apple does not show yet
    /// unknown: every way through the merge keeps, in order, and sends to Apple just what the
    /// reference merge does, copy by copy; and that keeps a copy Rune added (I1), removes no more
    /// of a song than Apple removed (I2), sends only copies Rune added and kept (I4), never beyond
    /// what Rune keeps over what Apple holds or may show (I5), and as many as that (I6).
    ///
    /// The test run by default takes the Rune bases and the Apple lists of up to two songs; the
    /// whole range, which takes a minute or more, runs with
    /// `cargo test -p hub --lib merges_with_occurrences_match_the_reference_merge_whole --
    /// --ignored`.
    #[test]
    fn merges_with_occurrences_match_the_reference_merge() {
        assert!(check_against_reference(2, 2) > 0);
    }

    #[test]
    #[ignore = "the whole range takes a minute or more; run it with --ignored"]
    fn merges_with_occurrences_match_the_reference_merge_whole() {
        assert!(check_against_reference(3, 3) > 0);
    }

    /// Checks every merge of the test above whose Rune base holds up to `base_rune_songs` songs,
    /// and whose Apple list up to `apple_songs`, against the reference merge; answers how many
    /// cases it checked.
    fn check_against_reference(base_rune_songs: usize, apple_songs: usize) -> usize {
        let lists = lists();
        let mut failures: Vec<String> = Vec::new();
        let mut cases = 0usize;
        for base_apple in &lists {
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
                            if !sent_known && awaiting.is_empty() {
                                continue;
                            }
                            // Unknown, the entries waiting are told as held.
                            let told: Vec<Was> = was
                                .iter()
                                .map(|was| match was {
                                    Was::Sent if !sent_known => Was::Held,
                                    was => *was,
                                })
                                .collect();
                            for apple in lists.iter().filter(|list| list.len() <= apple_songs) {
                                cases += 1;
                                let merge = merge_tracks_with(
                                    Some((base_apple, base_rune)),
                                    apple,
                                    &rune,
                                    Some(Occurrences {
                                        was: &told,
                                        sent_known,
                                        owed_from: None,
                                    }),
                                    &awaiting,
                                    &[],
                                    true,
                                );
                                let label = || {
                                    format!(
                                        "base_apple={base_apple:?} base_rune={base_rune:?} \
                                         rune={rune_entries:?} was={told:?} \
                                         sent_known={sent_known} apple={apple:?} -> {:?} push={:?}",
                                        merge.rune, merge.push
                                    )
                                };
                                let (merged, pushed, held_off) = reference_merge(
                                    (base_apple, base_rune),
                                    apple,
                                    &rune,
                                    &told,
                                    &awaiting,
                                    &removed_held,
                                    sent_known,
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
                                    let apple_gone =
                                        count(base_apple, key).saturating_sub(count(apple, key));
                                    if removed > apple_gone {
                                        failures.push(format!("I2 of {key}: {}", label()));
                                    }
                                    let on_apple = count(apple, key) + count(&awaiting, key);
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
                                    if pushed != kept_count.saturating_sub(on_apple).min(added_kept)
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
    /// shows what a sync appends at once or later.
    struct World {
        rune: Vec<Song>,
        apple: Vec<Song>,
        /// Appended, and not shown yet.
        hidden: Vec<Song>,
        base: Option<PlaylistBase>,
        made: usize,
    }

    impl World {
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
            let apple: Vec<String> = self.apple.iter().map(|song| song.key.clone()).collect();
            let rune: Vec<String> = self.rune.iter().map(|song| song.key.clone()).collect();
            let occurrences: Vec<String> = self.rune.iter().map(|song| song.id.clone()).collect();
            let plan = plan_songs(self.base.as_ref(), &apple, &rune, &occurrences, true);
            let merged: Vec<Song> = plan
                .merge
                .rune
                .iter()
                .map(|merged| match merged {
                    Merged::Kept(at) => self.rune[*at].clone(),
                    Merged::Pulled(at) => {
                        let key = apple[*at].clone();
                        self.song(&key)
                    }
                })
                .collect();
            let pushing = plan.merge.push.clone();
            for at in &pushing {
                self.hidden.push(self.rune[*at].clone());
            }
            let merged_occurrences: Vec<String> =
                merged.iter().map(|song| song.id.clone()).collect();
            let noted = plan.noted(
                &apple,
                &rune,
                &occurrences,
                &merged_occurrences,
                &pushing,
                pushing.len(),
                &HashSet::new(),
            );
            let changed = !pushing.is_empty() || merged_occurrences != occurrences;
            self.rune = merged;
            self.base = Some(PlaylistBase {
                apple_id: "p".into(),
                rune_id: "r".into(),
                name: "N".into(),
                group: "G".into(),
                rune_name: "N".into(),
                rune_group: "G".into(),
                can_edit: true,
                apple_tracks: noted.apple_tracks,
                apple_removed: noted.apple_removed,
                apple_removed_from: noted.apple_removed_from,
                rune_tracks: noted.rune_tracks,
                rune_occurrences: noted.rune_occurrences,
                appended: noted.appended,
                appended_occurrences: noted.appended_occurrences,
                pending_import: false,
            });
            changed
        }

        /// Forgets the occurrences, as a state kept before they were noted.
        fn forget_occurrences(&mut self) {
            if let Some(base) = &mut self.base {
                base.rune_occurrences.clear();
                base.appended_occurrences.clear();
            }
        }

        fn count(songs: &[Song], key: &str) -> usize {
            songs.iter().filter(|song| song.key == key).count()
        }
    }

    /// R27 review: playlists of up to three songs of `a` and `b`, synced over three rounds in
    /// each of which Rune adds a song at either end or removes one, Apple adds one or removes one
    /// it shows, and Apple shows what was appended, or not yet; with the occurrences noted, or a
    /// state kept before they were. Once Apple shows everything and the syncs change nothing
    /// more: Rune holds no more of a song than Apple (M1); Apple holds no more of it than Rune
    /// but for the copies Rune removed, which Apple's API cannot remove (M2); a copy Rune added
    /// stays while Apple removed none of its song since (M3); and the syncs settle (M4).
    ///
    /// Left out are the cases no list of Apple's can tell apart: Apple adds a copy of a song a
    /// copy of which it does not show yet, appended before, or changes such a song in the
    /// interval it shows that copy in. Apple lists songs, not copies, so either reads as the
    /// other. In such a case a copy may stay one more on either side; none is lost, and none is
    /// appended again and again.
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

    /// Plays `histories` histories of the test above, and checks how each settles.
    fn play_rounds(histories: usize) {
        let mut seed: u64 = 0x5eed_1234_abcd_0001;
        let mut next = |bound: u64| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed % bound
        };
        let key = |pick: u64| if pick == 0 { "a" } else { "b" };
        let mut failures = Vec::new();
        let (mut checked, mut told_apart_by_none) = (0, 0);
        for case in 0..histories {
            // The round after whose sync the occurrences are forgotten, as a state kept before
            // they were noted is read, if any.
            let legacy = next(2) == 0;
            let forget_at = next(4);
            let mut world = World {
                rune: Vec::new(),
                apple: Vec::new(),
                hidden: Vec::new(),
                base: None,
                made: 0,
            };
            let mut log = Vec::new();
            let mut ambiguous = false;
            for _ in 0..next(4) {
                let song = world.song(key(next(2)));
                world.rune.push(song.clone());
                world.apple.push(song);
            }
            world.sync();
            if legacy && forget_at == 3 {
                world.forget_occurrences();
            }
            // How many copies of each song Rune removed; the songs Apple removed a copy of, by
            // the round it did; and the copies Rune added, by the round it did.
            let mut rune_removed: HashMap<String, usize> = HashMap::new();
            let mut apple_removed: Vec<(usize, String)> = Vec::new();
            let mut added: Vec<(usize, Song)> = Vec::new();
            for round in 0..3 {
                let mut removed_now = Vec::new();
                let mut changed_on_apple: Vec<String> = Vec::new();
                match next(4) {
                    0 if !world.rune.is_empty() => {
                        let at = next(world.rune.len() as u64) as usize;
                        let song = world.rune.remove(at);
                        *rune_removed.entry(song.key.clone()).or_default() += 1;
                        log.push(format!("{round}: Rune removes {}", song.id));
                        removed_now.push(song.key);
                    }
                    1 | 2 => {
                        let song = world.song(key(next(2)));
                        log.push(format!("{round}: Rune adds {}", song.id));
                        added.push((round, song.clone()));
                        if next(2) == 0 {
                            world.rune.insert(0, song);
                        } else {
                            world.rune.push(song);
                        }
                    }
                    _ => {}
                }
                match next(3) {
                    0 if !world.apple.is_empty() => {
                        let at = next(world.apple.len() as u64) as usize;
                        let song = world.apple.remove(at);
                        changed_on_apple.push(song.key.clone());
                        log.push(format!("{round}: Apple removes {}", song.id));
                        apple_removed.push((round, song.key));
                    }
                    1 => {
                        let song = world.song(key(next(2)));
                        // Not a song Rune removed this round, which Rune does not take back.
                        if !removed_now.contains(&song.key) {
                            changed_on_apple.push(song.key.clone());
                            // A copy Apple adds of a song a copy of which it does not show yet,
                            // appended before, cannot be told from that copy.
                            ambiguous |= World::count(&world.hidden, &song.key) > 0;
                            log.push(format!("{round}: Apple adds {}", song.id));
                            world.apple.push(song);
                        }
                    }
                    _ => {}
                }
                if next(2) == 0 {
                    // Apple changed a song a copy of which it shows only now, appended before:
                    // its list alone cannot tell which copy it changed.
                    ambiguous |= changed_on_apple
                        .iter()
                        .any(|key| World::count(&world.hidden, key) > 0);
                    log.push(format!("{round}: Apple shows what was appended"));
                    let shown: Vec<Song> = std::mem::take(&mut world.hidden);
                    world.apple.extend(shown);
                }
                world.sync();
                if legacy && forget_at == round as u64 {
                    log.push(format!("{round}: the occurrences are forgotten"));
                    world.forget_occurrences();
                }
            }
            // Apple shows everything; the syncs settle.
            let shown: Vec<Song> = std::mem::take(&mut world.hidden);
            world.apple.extend(shown);
            let mut settled = false;
            for _ in 0..4 {
                let changed = world.sync();
                let shown: Vec<Song> = std::mem::take(&mut world.hidden);
                world.apple.extend(shown);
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
            if ambiguous {
                told_apart_by_none += 1;
                continue;
            }
            checked += 1;
            if !settled {
                failures.push(format!("M4 {label}"));
                continue;
            }
            for key in ["a", "b"] {
                let (rune, apple) = (
                    World::count(&world.rune, key),
                    World::count(&world.apple, key),
                );
                if rune > apple {
                    failures.push(format!("M1 {key} {label}"));
                }
                if apple > rune + rune_removed.get(key).copied().unwrap_or_default() {
                    failures.push(format!("M2 {key} {label}"));
                }
            }
            for (round, song) in &added {
                let removed_since = apple_removed
                    .iter()
                    .any(|(at, key)| at >= round && *key == song.key);
                let removed_by_rune = log.iter().any(|line| {
                    line.ends_with(&format!(" {}", song.id)) && line.contains("Rune removes")
                });
                if !removed_since
                    && !removed_by_rune
                    && !world.rune.iter().any(|kept| kept.id == song.id)
                {
                    failures.push(format!("M3 {} {label}", song.id));
                }
            }
        }
        assert!(
            checked > histories * 3 / 4,
            "{checked} checked, {told_apart_by_none} left out"
        );
        assert!(
            failures.is_empty(),
            "{} of {checked} cases fail, as {:#?}",
            failures.len(),
            &failures[..failures.len().min(8)]
        );
    }

    /// R27 review: a state kept before occurrences were noted, with a copy of `a` appended that
    /// Apple does not show yet; Apple removes the copy of `a` it held, and shows the other at a
    /// later sync: the removal, put off until then, is made then, and both sides hold one `a`.
    #[test]
    fn a_removal_put_off_while_a_copy_waits_is_made_once_apple_shows_it() {
        let mut world = World {
            rune: Vec::new(),
            apple: Vec::new(),
            hidden: Vec::new(),
            base: None,
            made: 0,
        };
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
        assert_eq!(World::count(&world.rune, "a"), 1);
        assert_eq!(World::count(&world.apple, "a"), 1);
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
                sent_known: true,
                owed_from: None,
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
