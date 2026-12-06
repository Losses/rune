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

/// The most cells of the table `align` fills; past it, lists are aligned greedily.
const ALIGN_CELLS: usize = 2_000_000;

/// The positions of `a` and of `b` that stand for the same copies, in order: a longest common
/// subsequence of the two lists, the earlier copy of `a` taken first where several are as long,
/// so the same lists always align alike. Lists too long for that beyond their common start and
/// end are aligned greedily, each copy of `a` with the next of its song in `b`.
pub(crate) fn align(a: &[String], b: &[String]) -> Vec<(usize, usize)> {
    let start = a
        .iter()
        .zip(b)
        .take_while(|(one, other)| one == other)
        .count();
    let end = a[start..]
        .iter()
        .rev()
        .zip(b[start..].iter().rev())
        .take_while(|(one, other)| one == other)
        .count();
    let (middle_a, middle_b) = (&a[start..a.len() - end], &b[start..b.len() - end]);
    let mut pairs: Vec<(usize, usize)> = (0..start).map(|at| (at, at)).collect();
    let (n, m) = (middle_a.len(), middle_b.len());
    if n.saturating_mul(m) <= ALIGN_CELLS {
        // The longest common subsequence of the rest of each list, from each pair of positions.
        let mut longest = vec![0_u32; (n + 1) * (m + 1)];
        let cell = |i: usize, j: usize| i * (m + 1) + j;
        for i in (0..n).rev() {
            for j in (0..m).rev() {
                longest[cell(i, j)] = if middle_a[i] == middle_b[j] {
                    longest[cell(i + 1, j + 1)] + 1
                } else {
                    longest[cell(i + 1, j)].max(longest[cell(i, j + 1)])
                };
            }
        }
        let (mut i, mut j) = (0, 0);
        while i < n && j < m {
            if middle_a[i] == middle_b[j] && longest[cell(i, j)] == longest[cell(i + 1, j + 1)] + 1
            {
                pairs.push((start + i, start + j));
                i += 1;
                j += 1;
            } else if longest[cell(i + 1, j)] >= longest[cell(i, j + 1)] {
                i += 1;
            } else {
                j += 1;
            }
        }
    } else {
        let mut from = 0;
        for (i, key) in middle_a.iter().enumerate() {
            if let Some(found) = middle_b[from..].iter().position(|other| other == key) {
                pairs.push((start + i, start + from + found));
                from += found + 1;
            }
        }
    }
    pairs.extend((0..end).map(|back| (a.len() - end + back, b.len() - end + back)));
    pairs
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
    /// Rune added it before, and it stays in Rune alone, as Apple did not let a sync append it
    /// (see `PlaylistBase::rune_local`): no removal Apple makes takes it, no copy Apple adds
    /// stands for it, and it is appended once Apple lets it be.
    Local,
}

/// Merges the songs of a playlist as `merge_tracks_with` does, with what each Rune entry was,
/// `held` telling whether Rune held it at the last sync, and nothing appended that Apple does not
/// show; bound for the first time without a `base`.
#[cfg(test)]
pub(crate) fn merge_tracks(
    base: Option<(&[String], &[String])>,
    apple: &[String],
    rune: &[String],
    held: &[bool],
    can_edit: bool,
) -> TrackMerge {
    let Some(base) = base else {
        return merge_joined(apple, rune, &[], can_edit);
    };
    let was: Vec<Was> = held
        .iter()
        .map(|held| if *held { Was::Held } else { Was::Added })
        .collect();
    merge_tracks_with(base, apple, rune, &was, &[], &[], &[], &[], can_edit)
}

/// Merges a playlist bound for the first time, or one whose base does not tell its entries
/// apart (see `plan_songs`): each side gets what it lacks, and no entry is removed. `awaiting`
/// are the songs a sync appended that Apple does not show yet, which count as Apple's, so none
/// is appended again.
fn merge_joined(
    apple: &[String],
    rune: &[String],
    awaiting: &[String],
    can_edit: bool,
) -> TrackMerge {
    let mut merged: Vec<Merged> = (0..rune.len()).map(Merged::Kept).collect();
    let pulled = added_positions(apple, &counts(rune));
    merged.extend(pulled.iter().map(|at| Merged::Pulled(*at)));
    let mut on_apple = counts(apple);
    for key in awaiting {
        *on_apple.entry(key.as_str()).or_default() += 1;
    }
    let missing = added_positions(rune, &on_apple);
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
) -> Option<TrackMerge> {
    if apple == base_apple && rune == base_rune {
        return Some(TrackMerge {
            rune: (0..rune.len()).map(Merged::Kept).collect(),
            ..TrackMerge::default()
        });
    }
    if rune != base_rune || rune != base_apple {
        return None;
    }
    // Each copy Apple still holds in place keeps its entry, as the lists align; one Apple
    // moved keeps an entry of its song left, first to last.
    let mut kept: Vec<Option<usize>> = vec![None; apple.len()];
    let mut used = vec![false; rune.len()];
    for (entry, at) in align(rune, apple) {
        kept[at] = Some(entry);
        used[entry] = true;
    }
    let mut unused: HashMap<&str, Vec<usize>> = HashMap::new();
    for (at, key) in rune.iter().enumerate().rev().filter(|(at, _)| !used[*at]) {
        unused.entry(key.as_str()).or_default().push(at);
    }
    let mut pulled = 0;
    let merged: Vec<Merged> = apple
        .iter()
        .enumerate()
        .map(|(at, key)| {
            match kept[at].or_else(|| unused.get_mut(key.as_str()).and_then(Vec::pop)) {
                Some(entry) => Merged::Kept(entry),
                None => {
                    pulled += 1;
                    Merged::Pulled(at)
                }
            }
        })
        .collect();
    let removed = unused.values().map(Vec::len).sum();
    Some(TrackMerge {
        rune: merged,
        pulled,
        removed,
        ..TrackMerge::default()
    })
}

/// What a merge does once it knows which entries Rune keeps: the songs Apple added since,
/// beyond what it held at the last sync, pulled into Rune while Rune keeps fewer of the song than
/// Apple holds; the counts of drift; and the merge.
#[allow(clippy::too_many_arguments)]
fn merge_rest(
    (base_apple, base_rune): (&[String], &[String]),
    apple: &[String],
    rune: &[String],
    removing: &HashSet<usize>,
    alone: &HashSet<usize>,
    rune_removed: &HashMap<&str, usize>,
    push: Vec<usize>,
    can_edit: bool,
) -> TrackMerge {
    let apple_counts = counts(apple);
    let held_before = counts(base_apple);
    let mut merged: Vec<Merged> = (0..rune.len())
        .filter(|at| !removing.contains(at))
        .map(Merged::Kept)
        .collect();
    // The entries that stay in Rune alone stand for no copy Apple holds either.
    let mut holds: HashMap<&str, usize> = HashMap::new();
    for at in (0..rune.len()).filter(|at| !removing.contains(at) && !alone.contains(at)) {
        *holds.entry(rune[at].as_str()).or_default() += 1;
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
    let apple_gone = removed_counts(&held_before, &apple_counts);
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
    }
}

/// Merges the songs of a playlist bound on both sides, given by song key: `apple` as Apple has
/// them, `rune` as the Rune playlist has them, each entry told by its occurrence as what it was
/// at the last sync (`was`, see `Was`), and `base`, what each side held at the last sync, Apple's
/// then Rune's. Apple's API can only append songs to a playlist the user can change
/// (`can_edit`), so a song Rune removed or moved stays where it is on Apple and in Rune's merged
/// songs, which is drift the summary counts. `awaiting` are the songs a sync appended that Apple
/// does not show yet (see `PlaylistBase::confirm_appended`), and `sent_held` the songs of those
/// whose entries Rune held at the last sync, one key for each: not those Rune removed at a sync
/// before. `unknown` are the songs of those whose entries are not known, one key for each, as a
/// version before the occurrences were noted appended them (see `plan_songs`). `removed_on_apple`
/// tells, of each entry, whether the copy it stood for at the last sync is one Apple no longer
/// holds where it held it, as Apple's list then and now align (see `align`).
///
/// While Rune holds just the entries it held, and the entry of each song appended is known, a
/// playlist as the last sync left it, or one that held on Rune's side just what Apple held,
/// merges as `merge_unchanged` does: Rune takes Apple's songs as they are, in Apple's order.
/// Else Rune keeps its songs in its order:
///
/// - Rune removed of a song as many of the entries it held as it holds no longer.
/// - Of what Apple removed since, but for as many of the song as Rune removed itself, before the
///   last sync (which Apple still held then) or since, and never below what Apple holds of it,
///   Rune removes the entries it held that Apple held too, those whose copy Apple removed as the
///   lists align first, then first to last: never one it added,
///   nor one appended that Apple does not show yet, which Apple did not remove. Of a song
///   appended whose entry is not known, any entry may be that one: none is removed while Apple
///   does not show it, and Rune keeps the copy Apple removed.
/// - Of the entries Rune added, as many of each song go to Apple as Rune keeps beyond what Apple
///   holds and may show yet (`awaiting`), first to last; and each entry that stays in Rune alone.
/// - What Apple added since comes in while Rune keeps fewer of the song than Apple holds (see
///   `merge_rest`). A copy Rune appended and removed before Apple showed it is no copy Apple
///   added once Apple shows it (see `PlaylistBase::confirm_appended_at`), and stays on Apple
///   alone.
#[allow(clippy::too_many_arguments)]
pub(crate) fn merge_tracks_with(
    base: (&[String], &[String]),
    apple: &[String],
    rune: &[String],
    was: &[Was],
    sent_held: &[String],
    awaiting: &[String],
    unknown: &[String],
    removed_on_apple: &[bool],
    can_edit: bool,
) -> TrackMerge {
    let was = |at: usize| was.get(at).copied().unwrap_or(Was::Added);
    if (0..rune.len()).all(|at| was(at) == Was::Held)
        && unknown.is_empty()
        && let Some(merge) = merge_unchanged(base, apple, rune)
    {
        return merge;
    }
    let (base_apple, base_rune) = base;
    let (apple_counts, rune_counts) = (counts(apple), counts(rune));
    let held_counts = counts(
        rune.iter()
            .enumerate()
            .filter(|(at, _)| matches!(was(*at), Was::Held | Was::Sent))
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
    let sent_held = counts(sent_held);
    let base_apple_counts = counts(base_apple);
    let drift = drift_counts(&base_apple_counts, &counts(base_rune), &sent_held);
    let count_of = |counts: &HashMap<&str, usize>, key: &str| counts.get(key).copied().unwrap_or(0);
    let mut apple_removed: HashMap<&str, usize> = HashMap::new();
    for (key, held_then) in &base_apple_counts {
        // What Apple removed since, but for the copies Rune removed before the last sync.
        let fresh = held_then
            .saturating_sub(count_of(&apple_counts, key))
            .saturating_sub(count_of(&drift, key));
        // A copy both sides removed is one removal: each entry Rune removed since that Apple
        // held answers one of Apple's.
        let sent_removed = count_of(&sent_held, key).saturating_sub(count_of(&sent_now, key));
        let gone = count_of(&rune_removed, key).saturating_sub(sent_removed);
        let above_apple = count_of(&rune_counts, key).saturating_sub(count_of(&apple_counts, key));
        // Which entry of a song appended whose entry is not known Apple removed cannot be told.
        let unknown = unknown.iter().any(|unknown| unknown == key);
        let removing = if unknown {
            0
        } else {
            fresh.saturating_sub(gone).min(above_apple)
        };
        apple_removed.insert(key, removing);
    }
    // The entries whose copy Apple no longer holds where it held it, as the lists align, go
    // first; then the others of the song, first to last.
    let removed_on_apple = |at: usize| removed_on_apple.get(at).copied().unwrap_or(false);
    let mut removing = HashSet::new();
    for first in [true, false] {
        for (at, key) in rune.iter().enumerate() {
            if was(at) == Was::Held
                && removed_on_apple(at) == first
                && let Some(left) = apple_removed.get_mut(key.as_str())
                && *left > 0
            {
                *left -= 1;
                removing.insert(at);
            }
        }
    }
    let mut wanted: HashMap<&str, usize> = HashMap::new();
    for at in (0..rune.len()).filter(|at| !removing.contains(at) && was(*at) != Was::Local) {
        *wanted.entry(rune[at].as_str()).or_default() += 1;
    }
    let awaiting = counts(awaiting);
    for (key, wanted) in &mut wanted {
        let on_apple = count_of(&apple_counts, key) + count_of(&awaiting, key);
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
    merge_rest(
        base,
        apple,
        rune,
        &removing,
        &alone,
        &rune_removed,
        push,
        can_edit,
    )
}

/// What a sync makes of the songs of a playlist bound on both sides, by song key (see
/// `plan_songs`).
pub(crate) struct SongsPlan {
    pub(crate) merge: TrackMerge,
    /// The songs the last sync appended that Apple does not show yet.
    pub(crate) unconfirmed: Vec<String>,
    /// The occurrences of their entries: an empty one where it is not known.
    unconfirmed_occurrences: Vec<String>,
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
    pub(crate) rune_tracks: Vec<String>,
    pub(crate) rune_occurrences: Vec<String>,
    pub(crate) appended: Vec<String>,
    pub(crate) appended_occurrences: Vec<String>,
    pub(crate) rune_local: Vec<String>,
    pub(crate) rune_local_tracks: Vec<String>,
}

/// Plans the merge of the songs of a playlist (see `merge_tracks_with`): `apple` as Apple has
/// them, `rune` as the Rune playlist has them, each with its occurrence in `occurrences`, and
/// `base` as the last sync left them, unless they are bound for the first time.
///
/// A base kept by a version before the occurrences were noted may not note those of its
/// entries, nor those of the songs it appended (see `PlaylistBase::knows_occurrences`). Without
/// those of its entries, it cannot tell which entry of a song Rune held: the sides are joined as
/// they are when bound for the first time, which removes no entry. Of a song appended that Apple
/// does not show yet whose entry is not known, any entry may be it: none is removed until Apple
/// shows the song (see `merge_tracks_with`). Either way, the songs appended that Apple does not
/// show yet count as Apple's, so none is appended again, and they are noted as such, with their
/// entries where known, until a read shows them.
pub(crate) fn plan_songs(
    base: Option<&PlaylistBase>,
    apple: &[String],
    rune: &[String],
    occurrences: &[String],
    can_edit: bool,
) -> SongsPlan {
    let Some(base) = base else {
        return SongsPlan {
            merge: merge_joined(apple, rune, &[], can_edit),
            unconfirmed: Vec::new(),
            unconfirmed_occurrences: Vec::new(),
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
    if !base.knows_occurrences() {
        return SongsPlan {
            merge: merge_joined(apple, rune, &unconfirmed, can_edit),
            unconfirmed,
            unconfirmed_occurrences: sent,
            local_before: Vec::new(),
            confirmed: Some(confirmed),
        };
    }
    // The songs of those whose entries Rune held at the last sync, and of those whose entries are
    // not known.
    let sent_held: Vec<String> = sent
        .iter()
        .zip(&unconfirmed)
        .filter(|(occurrence, _)| base.rune_occurrences.contains(occurrence))
        .map(|(_, key)| key.clone())
        .collect();
    let unknown: Vec<String> = sent
        .iter()
        .zip(&unconfirmed)
        .filter(|(occurrence, _)| occurrence.is_empty())
        .map(|(_, key)| key.clone())
        .collect();
    let was = base.entries_were(occurrences, &sent);
    let removed_on_apple = removed_on_apple(&confirmed, apple, base, occurrences);
    let merge = merge_tracks_with(
        (&confirmed, &base.rune_tracks),
        apple,
        rune,
        &was,
        &sent_held,
        &unconfirmed,
        &unknown,
        &removed_on_apple,
        can_edit,
    );
    SongsPlan {
        merge,
        unconfirmed,
        unconfirmed_occurrences: sent,
        local_before: base.local_entries().map(str::to_owned).collect(),
        confirmed: Some(confirmed),
    }
}

/// Of each Rune entry, by its occurrence in `occurrences`, whether the copy it stood for at the
/// last sync is one Apple no longer holds where it held it: Apple's list as the last sync left it
/// with the songs appended it shows, `confirmed`, aligned with its list now, `apple`, tells which
/// copies it removed, and with the songs of the entries Rune held then, which entries those
/// were.
fn removed_on_apple(
    confirmed: &[String],
    apple: &[String],
    base: &PlaylistBase,
    occurrences: &[String],
) -> Vec<bool> {
    let mut gone = vec![true; confirmed.len()];
    for (at, _) in align(confirmed, apple) {
        gone[at] = false;
    }
    let gone_entries: HashSet<&str> = align(confirmed, &base.rune_tracks)
        .into_iter()
        .filter(|(at, _)| gone[*at])
        .map(|(_, entry)| base.rune_occurrences[entry].as_str())
        .collect();
    occurrences
        .iter()
        .map(|occurrence| gone_entries.contains(occurrence.as_str()))
        .collect()
}

impl SongsPlan {
    /// What both sides hold once the plan is carried out on `apple`, `rune` and its
    /// `occurrences`, and the first `pushed` of the entries `pushing` were appended: the entries
    /// of the merge, each with its occurrence in `merged_occurrences`, but for those not
    /// appended, as those after the first `pushed` and those `held_back` are, which the next sync
    /// counts as added in Rune, and appends. Apple holds the songs appended once a read shows
    /// them.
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
        let appended_occurrences: Vec<String> = self
            .unconfirmed_occurrences
            .iter()
            .cloned()
            .chain(pushing[..pushed].iter().map(|at| occurrences[*at].clone()))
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
        let noted = NotedSongs {
            apple_tracks: apple.to_vec(),
            rune_tracks,
            rune_occurrences,
            appended,
            appended_occurrences,
            rune_local,
            rune_local_tracks,
        };
        debug_assert!(
            noted.knows_occurrences(),
            "a base notes the occurrence of each of its entries: {noted:?}"
        );
        noted
    }
}

impl NotedSongs {
    /// Whether it notes the occurrence of each entry it holds (see
    /// `PlaylistBase::knows_occurrences`).
    fn knows_occurrences(&self) -> bool {
        super::state::knows_occurrences(
            [
                (&self.rune_tracks[..], &self.rune_occurrences[..]),
                (&self.rune_local_tracks[..], &self.rune_local[..]),
            ],
            (&self.appended[..], &self.appended_occurrences[..]),
        )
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
            held.as_deref().unwrap_or_default(),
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
        let merge = merge_tracks(Some((&rune, &rune)), &keys("a a b"), &rune, &held, true);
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
                &held,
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
            &[true, false],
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
            &[false, true],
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
            let merge = merge_tracks(Some((&base, &base)), &keys("a"), &keys("a a"), &held, true);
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
            &[false, true],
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
            (&base_apple, &base_rune),
            &keys("b"),
            &keys("b a"),
            &[Was::Held, Was::Held],
            &keys("a"),
            &keys("a"),
            &[],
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
        (awaiting, sent_held): (&[String], &[String]),
        removed_held: &[String],
        removed_on_apple: &[bool],
    ) -> (Vec<Merged>, Vec<usize>) {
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
        // Nothing changed, or Rune held just what Apple held: as it was, or as Apple has it.
        if copies.iter().all(|copy| copy.was == Was::Held) {
            if apple == base_apple && rune == base_rune {
                return ((0..rune.len()).map(Merged::Kept).collect(), Vec::new());
            }
            if rune == base_rune && rune == base_apple {
                // Each copy Apple holds in place keeps its entry; one it moved, one of its song left.
                let mut used = vec![false; rune.len()];
                let mut kept = vec![None; apple.len()];
                for (entry, at) in align(rune, apple) {
                    used[entry] = true;
                    kept[at] = Some(entry);
                }
                let merged = apple
                    .iter()
                    .enumerate()
                    .map(|(at, key)| {
                        let entry = kept[at].or_else(|| {
                            (0..rune.len()).find(|entry| !used[*entry] && rune[*entry] == *key)
                        });
                        match entry {
                            Some(entry) => {
                                used[entry] = true;
                                Merged::Kept(entry)
                            }
                            None => Merged::Pulled(at),
                        }
                    })
                    .collect();
                return (merged, Vec::new());
            }
        }
        let mut removed = vec![false; rune.len()];
        for key in ["a", "b"] {
            // The copies Rune removed that Apple held answer as many of Apple's removals, copy
            // by copy, as a copy both sides removed is one removal; those Rune removed that Apple
            // did not show yet answer none.
            let rune_gone = count(removed_held, key);
            // And before the last sync: the copies Apple held then beyond those Rune held, but
            // those appended that Rune held.
            let drift = count(base_apple, key)
                .saturating_sub(count(base_rune, key).saturating_sub(count(sent_held, key)));
            let fresh = count(base_apple, key)
                .saturating_sub(count(apple, key))
                .saturating_sub(drift);
            let mut remove = fresh
                .saturating_sub(rune_gone)
                .min(count(rune, key).saturating_sub(count(apple, key)));
            // Those whose copy Apple removed as the lists align first.
            for first in [true, false] {
                for copy in &copies {
                    if remove > 0
                        && copy.key == key
                        && copy.was == Was::Held
                        && removed_on_apple[copy.at] == first
                        && !removed[copy.at]
                    {
                        removed[copy.at] = true;
                        remove -= 1;
                    }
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
        // What Apple added since, the later copies of a song beyond what it held, while Rune
        // keeps fewer of it than Apple holds.
        let mut seen: HashMap<&str, usize> = HashMap::new();
        let mut holds: HashMap<&str, usize> =
            ["a", "b"].iter().map(|key| (*key, kept(key))).collect();
        for (at, key) in apple.iter().enumerate() {
            let seen = seen.entry(key).or_default();
            *seen += 1;
            if *seen <= count(base_apple, key) {
                continue;
            }
            let held = holds.entry(key).or_default();
            if *held >= count(apple, key) {
                continue;
            }
            *held += 1;
            merged.push(Merged::Pulled(at));
        }
        (merged, pushed)
    }

    /// R25 and R26 reviews: every base of up to three songs of `a` and `b` on each side, every
    /// Rune list of up to three entries made of entries Rune held then (each at most once), some
    /// of which wait for Apple to show them, and new copies, and every Apple list of up to three
    /// songs, with a copy of `a` appended that Rune removed at a sync before Apple showed it or
    /// none: every way through the merge keeps, in order, and sends to Apple just what the
    /// reference merge does, copy by copy; and that keeps a copy Rune added (I1), removes no more
    /// of a song than Apple removed (I2), sends only copies Rune added and kept (I4), never beyond
    /// what Rune keeps over what Apple holds or may show (I5), and as many as that (I6).
    ///
    /// The test run by default takes the bases and the Apple lists of up to two songs; the whole
    /// range, which takes a few minutes, runs with
    /// `cargo test -p hub --lib merges_with_occurrences_match_the_reference_merge_whole --
    /// --ignored`.
    #[test]
    fn merges_with_occurrences_match_the_reference_merge() {
        assert!(check_against_reference(2, 2, 2, &["", "a"]) > 0);
    }

    #[test]
    #[ignore = "the whole range takes a few minutes; run it with --ignored"]
    fn merges_with_occurrences_match_the_reference_merge_whole() {
        assert!(check_against_reference(3, 3, 3, &["", "a"]) > 0);
    }

    /// Checks every merge of the test above whose Apple base holds up to `base_songs` songs, whose
    /// Rune base up to `base_rune_songs`, and whose Apple list up to `apple_songs`, with each of
    /// `gone`, the songs of a copy appended that Rune removed before Apple showed it, against the
    /// reference merge; answers how many cases it checked.
    fn check_against_reference(
        base_songs: usize,
        base_rune_songs: usize,
        apple_songs: usize,
        gone: &[&str],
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
                        // And a copy of `a` appended that Rune removed at a sync before Apple
                        // showed it.
                        for (gone, apple) in gone.iter().flat_map(|gone| {
                            lists
                                .iter()
                                .filter(|list| list.len() <= apple_songs)
                                .map(move |apple| (gone, apple))
                        }) {
                            let gone = keys(gone);
                            let all_awaiting: Vec<String> =
                                awaiting.iter().chain(&gone).cloned().collect();
                            // The entries whose copy Apple removed as the lists align.
                            let mut shown = vec![false; base_apple.len()];
                            for (at, _) in align(base_apple, apple) {
                                shown[at] = true;
                            }
                            let removed_entries: HashSet<usize> = align(base_apple, base_rune)
                                .into_iter()
                                .filter(|(at, _)| !shown[*at])
                                .map(|(_, entry)| entry)
                                .collect();
                            let removed_on_apple: Vec<bool> = rune_entries
                                .iter()
                                .map(|(held, _)| {
                                    held.is_some_and(|at| removed_entries.contains(&at))
                                })
                                .collect();
                            cases += 1;
                            let merge = merge_tracks_with(
                                (base_apple, base_rune),
                                apple,
                                &rune,
                                &was,
                                &awaiting,
                                &all_awaiting,
                                &[],
                                &removed_on_apple,
                                true,
                            );
                            let label = || {
                                format!(
                                    "base_apple={base_apple:?} gone={gone:?} \
                                     base_rune={base_rune:?} rune={rune_entries:?} \
                                     was={was:?} apple={apple:?} -> {:?} push={:?}",
                                    merge.rune, merge.push
                                )
                            };
                            let (merged, pushed) = reference_merge(
                                (base_apple, base_rune),
                                apple,
                                &rune,
                                &was,
                                (&all_awaiting, &awaiting),
                                &removed_held,
                                &removed_on_apple,
                            );
                            if merge.rune != merged || merge.push != pushed {
                                failures.push(format!(
                                    "reference {merged:?} push={pushed:?}: {}",
                                    label()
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
                                if pushed != kept_count.saturating_sub(on_apple).min(added_kept) {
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
        /// Every entry Rune held at a sync, first held first.
        ever: Vec<Song>,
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
                ever: Vec::new(),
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
            let pushed = cut.map_or(pushing.len(), |cut| cut.min(pushing.len()));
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
            self.synced = self.apple.iter().map(|copy| copy.id.clone()).collect();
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
                rune_tracks: noted.rune_tracks,
                rune_occurrences: noted.rune_occurrences,
                appended: noted.appended,
                appended_occurrences: noted.appended_occurrences,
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

        fn count(songs: &[Song], key: &str) -> usize {
            songs.iter().filter(|song| song.key == key).count()
        }
    }

    /// R27 to R35 reviews: playlists of up to three songs of `a` and `b`, synced over three
    /// rounds in each of which Rune and Apple each make up to two changes (add a copy anywhere,
    /// remove one, or move one), Apple shows the first of what was appended, as many as it does,
    /// and an append may fail after some of its copies, or Apple may let the user append no
    /// longer from some round on (what Rune adds then stays in Rune alone until it lets the user
    /// append again); the base kept as the state file keeps it. Each sync removes no more of a
    /// song than Apple removed of it since the last (R1), never an entry that stays in Rune
    /// alone (R2), and only an entry Apple removed, or one its list cannot tell from it (R3).
    /// Once Apple shows everything and the syncs change nothing more:
    ///
    /// - M1: Rune holds no more of a song than Apple.
    /// - M2: Apple holds no more of a song than Rune, but for the copies Rune removed that Apple
    ///   still holds, which Apple's API cannot remove.
    /// - M3: every copy Rune held, whether both sides held it, Rune added it or took it from
    ///   Apple, stays, unless Rune removed it, or Apple removed it, or removed a copy of its song
    ///   while it showed this one too, as its list cannot tell which, or while this one stood for
    ///   a copy appended that Rune removed before Apple showed it. A sync takes the copy each side
    ///   added of a song as one (see `World::twins`), and so does this check.
    /// - M4: the syncs settle.
    /// - M5: no more copies of a song are appended than Rune added, and no copy twice.
    ///
    /// No list of Apple's can tell apart some changes: Apple adds a copy of a song a copy of
    /// which it does not show yet, appended before, or changes such a song in the interval it
    /// shows that copy in, or removes a copy of a song and adds one in the same interval. Apple
    /// lists songs, not copies, so each reads as another, and a copy may stay one more on either
    /// side; none is lost, and none is appended again and again. M1 and M2 allow one copy more of
    /// the song for each copy Apple changed so, and M3 does not check the copies of the song that
    /// may be on Apple at that round, nor those Rune added that the sync took as such a copy and
    /// did not append; every other copy, and every other song, is checked in full.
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
            seed % bound.max(1)
        };
        let key = |pick: u64| if pick == 0 { "a" } else { "b" };
        let mut failures = Vec::new();
        let (mut told_apart_by_none, mut copies_checked, mut copies_confused) = (0, 0, 0);
        for case in 0..histories {
            // Whether Apple lets the user append to the playlist, or not, from round to round.
            let toggles = next(3) == 0;

            let mut world = World::new();
            let mut log = Vec::new();
            // How many copies of each song Apple changed so that no list of Apple's can tell it,
            // and for each round it did, the song and the copies of it a sync cannot tell apart
            // then.
            let mut ambiguous: HashMap<String, usize> = HashMap::new();
            let mut confusable: Vec<(String, Vec<String>)> = Vec::new();
            // Whether each such change still stands unresolved: whether the base still counts
            // other copies of its song than Apple holds and may show, as it did then.
            let mut unresolved: Vec<bool> = Vec::new();
            let mut sync_failures: Vec<String> = Vec::new();
            for _ in 0..next(4) {
                let song = world.song(key(next(2)));
                world.rune.push(song.clone());
                world.apple.push(song);
            }
            world.sync();
            // The copies Rune removed; for each copy Apple removed, the round, and the copies of
            // its song Rune cannot tell it from; and the copies Rune added.
            let mut rune_removed: Vec<Song> = Vec::new();
            let mut apple_removed: Vec<(usize, String, Vec<String>)> = Vec::new();
            let mut added: Vec<Song> = Vec::new();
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
                        unresolved.push(true);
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
                // cannot tell from it while that stands unresolved (see M3 above).
                for song in &world.removed_now {
                    let alike = world.alike(&song.id);
                    let removed_on_apple = apple_removed.iter().any(|(at, _, shown)| {
                        *at == round && shown.iter().any(|id| alike.contains(id))
                    });
                    let confused = confusable
                        .iter()
                        .zip(&unresolved)
                        .any(|((key, ids), open)| {
                            *open && *key == song.key && ids.iter().any(|id| alike.contains(id))
                        });
                    if !removed_on_apple && !confused {
                        sync_failures.push(format!("R3 {} at {round}", song.id));
                    }
                }
                for id in &world.removed_local {
                    sync_failures.push(format!("R2 {id} at {round}"));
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
                // A change Apple's list could not tell is resolved once the base counts as many
                // copies of its song as Apple holds and may show.
                for ((key, _), open) in confusable.iter().zip(&mut unresolved) {
                    let base = world.base.as_ref().unwrap();
                    let noted = base
                        .apple_tracks
                        .iter()
                        .chain(&base.appended)
                        .filter(|noted| *noted == key)
                        .count();
                    let held = World::count(&world.apple, key) + World::count(&world.hidden, key);
                    *open = *open && noted != held;
                }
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
                if rune > apple + slack {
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
                if apple > rune + kept_on_apple + slack {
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
                    && !confused
                    && !rune_removed.iter().any(|gone| gone.id == song.id)
                    && !world.rune.iter().any(|kept| kept.id == song.id)
                {
                    failures.push(format!("M3 {} {label}", song.id));
                }
            }
            // No copy is appended twice, and no more copies of a song are appended than Rune
            // added.
            for (id, times) in &world.pushes {
                if *times > 1 {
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

    /// R34 review: an entry that stayed in Rune alone, noted as appended by a sync that stopped
    /// before it kept its base, is appended, whether Apple shows it yet or not: it is not
    /// appended again. R35 review: nor at the syncs after, once Apple shows it: the base the
    /// sync notes holds it as appended, not as Rune's alone.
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
            rune_tracks: keys("b a"),
            rune_occurrences: ids(&["eb", "el"]),
            appended: keys("a"),
            appended_occurrences: ids(&["el"]),
            rune_local: ids(&["el"]),
            rune_local_tracks: keys("a"),
            pending_import: false,
        };
        let (rune, occurrences) = (keys("b a"), ids(&["eb", "el"]));
        for apple in [keys("b"), keys("b a")] {
            let mut base = base.clone();
            let mut apple_now = apple.clone();
            for sync in 0..3 {
                let plan = plan_songs(Some(&base), &apple_now, &rune, &occurrences, true);
                assert!(
                    plan.merge.push.is_empty(),
                    "{apple:?} {sync} {:?}",
                    plan.merge
                );
                assert_eq!(plan.merge.rune, [Merged::Kept(0), Merged::Kept(1)]);
                let noted = plan.noted(
                    &apple_now,
                    &rune,
                    &occurrences,
                    &occurrences,
                    &[],
                    0,
                    &HashSet::new(),
                );
                assert!(noted.rune_local.is_empty(), "{apple:?} {sync} {noted:?}");
                base = PlaylistBase {
                    apple_tracks: noted.apple_tracks,
                    rune_tracks: noted.rune_tracks,
                    rune_occurrences: noted.rune_occurrences,
                    appended: noted.appended,
                    appended_occurrences: noted.appended_occurrences,
                    rune_local: noted.rune_local,
                    rune_local_tracks: noted.rune_local_tracks,
                    ..base
                };
                // Apple shows it from the next sync on.
                apple_now = keys("b a");
            }
        }
    }

    /// R35 and R36 reviews: a base kept by a version before the occurrences were noted, without
    /// those of its entries, or noted with a request made before them, joins the sides as a first
    /// sync does: no entry is removed. With those of its entries, but not of the songs it
    /// appended, no entry of such a song is removed while Apple does not show it. Either way, of
    /// the songs it appended that Apple does not show yet none is appended again, and the base
    /// the sync notes keeps them as appended, whose entries are not known.
    #[test]
    fn a_base_that_does_not_tell_its_entries_apart_removes_none_of_them() {
        let lists = lists();
        let mut cases = 0;
        for base_apple in &lists {
            for base_rune in &lists {
                for appended in &lists {
                    for apple in lists.iter().filter(|list| list.len() <= 2) {
                        for rune in &lists {
                            let bases = [
                                (Vec::new(), Vec::new()),
                                (
                                    (0..base_rune.len()).map(|at| format!("e{at}")).collect(),
                                    vec![String::new(); appended.len()],
                                ),
                            ];
                            for (rune_occurrences, appended_occurrences) in bases {
                                let base = PlaylistBase {
                                    apple_id: "p".into(),
                                    rune_id: "r".into(),
                                    name: "N".into(),
                                    group: "G".into(),
                                    rune_name: "N".into(),
                                    rune_group: "G".into(),
                                    can_edit: true,
                                    apple_tracks: base_apple.clone(),
                                    rune_tracks: base_rune.clone(),
                                    rune_occurrences,
                                    appended: appended.clone(),
                                    appended_occurrences,
                                    rune_local: Vec::new(),
                                    rune_local_tracks: Vec::new(),
                                    pending_import: false,
                                };
                                let joined = !base.knows_occurrences();
                                let (_, missing) = base.confirm_appended_at(apple);
                                if !joined && missing.is_empty() {
                                    continue;
                                }
                                cases += 1;
                                // The entries Rune held, as far as their songs tell, and new ones.
                                let occurrences: Vec<String> = (0..rune.len())
                                    .map(|at| match base_rune.get(at) {
                                        Some(key) if *key == rune[at] => format!("e{at}"),
                                        _ => format!("r{at}"),
                                    })
                                    .collect();
                                let plan = plan_songs(Some(&base), apple, rune, &occurrences, true);
                                let label = format!(
                                    "{base_apple:?} {base_rune:?} {appended:?} {apple:?} \
                                     {rune:?} joined={joined}: {:?}",
                                    plan.merge
                                );
                                let unknown: Vec<&String> =
                                    missing.iter().map(|at| &appended[*at]).collect();
                                let kept: HashSet<usize> = plan
                                    .merge
                                    .rune
                                    .iter()
                                    .filter_map(|merged| match merged {
                                        Merged::Kept(at) => Some(*at),
                                        Merged::Pulled(_) => None,
                                    })
                                    .collect();
                                for (at, key) in rune.iter().enumerate() {
                                    if joined || unknown.contains(&key) {
                                        assert!(kept.contains(&at), "{at} {label}");
                                    }
                                }
                                if joined {
                                    let in_order: Vec<Merged> =
                                        (0..rune.len()).map(Merged::Kept).collect();
                                    assert_eq!(plan.merge.rune[..rune.len()], in_order, "{label}");
                                }
                                // Of a song, no more goes to Apple than what Rune holds beyond
                                // what Apple holds or may show yet; joined, just that.
                                for key in ["a", "b"] {
                                    let count =
                                        |list: &[String]| list.iter().filter(|k| *k == key).count();
                                    let awaiting =
                                        unknown.iter().filter(|unknown| **unknown == key).count();
                                    let pushed = plan
                                        .merge
                                        .push
                                        .iter()
                                        .filter(|at| rune[**at] == key)
                                        .count();
                                    let beyond =
                                        count(rune).saturating_sub(count(apple) + awaiting);
                                    assert!(
                                        pushed <= beyond && (!joined || pushed == beyond),
                                        "{key} {label}"
                                    );
                                }
                                // The base the sync notes tells its entries apart, and keeps the
                                // songs appended that Apple does not show yet.
                                let pushing = plan.merge.push.clone();
                                let merged_occurrences: Vec<String> = (0..plan.merge.rune.len())
                                    .map(|at| format!("m{at}"))
                                    .collect();
                                let noted = plan.noted(
                                    apple,
                                    rune,
                                    &occurrences,
                                    &merged_occurrences,
                                    &pushing,
                                    pushing.len(),
                                    &HashSet::new(),
                                );
                                assert_eq!(
                                    noted.appended.len(),
                                    missing.len() + pushing.len(),
                                    "{label}"
                                );
                            }
                        }
                    }
                }
            }
        }
        assert!(cases > 0);
    }

    /// R36 review: a base kept by a version before the occurrences were noted, Rune holding a new
    /// copy of `a` appended that Apple does not show yet before `b` and the copy both sides held.
    /// The first sync joins the sides and removes nothing. At the next, Apple removes the copy it
    /// shows: which entry that was cannot be told while Apple does not show the other, so both
    /// stay. Once Apple shows it, nothing more changes, and nothing is appended again.
    #[test]
    fn a_copy_appended_before_the_occurrences_were_noted_keeps_its_song_s_entries() {
        let mut world = World::new();
        let (b, old) = (world.song("b"), world.song("a"));
        world.rune.extend([b.clone(), old.clone()]);
        world.apple.extend([b.clone(), old.clone()]);
        world.sync();
        let new = world.song("a");
        world.rune.insert(0, new.clone());
        world.sync();
        assert_eq!(world.hidden.len(), 1);
        // As a version before the occurrences were noted kept it.
        if let Some(base) = &mut world.base {
            base.rune_occurrences.clear();
            base.appended_occurrences.clear();
        }
        let ids = |songs: &[Song]| songs.iter().map(|song| song.id.clone()).collect::<Vec<_>>();
        let entries = [new.id.clone(), b.id.clone(), old.id.clone()];
        world.sync();
        assert_eq!(ids(&world.rune), entries);
        world.apple.retain(|song| song.id != old.id);
        for _ in 0..2 {
            world.sync();
            assert_eq!(ids(&world.rune), entries);
        }
        world.show(1);
        for _ in 0..2 {
            world.sync();
            assert_eq!(ids(&world.rune), entries);
        }
        assert_eq!(ids(&world.apple), [b.id, new.id]);
        assert!(
            world.pushes.values().all(|times| *times == 1),
            "{:?}",
            world.pushes
        );
    }

    /// R45 review: both sides hold `a` `b` `a`. Apple removes the later `a`, and Rune adds `y`:
    /// the later `a` goes from Rune too, as the lists align, and the earlier stays in its place.
    /// Apple removing the earlier `a` instead, with Rune as it was, the earlier goes.
    #[test]
    fn the_copy_apple_removed_of_two_goes_as_the_lists_align() {
        let ids = |songs: &[Song]| songs.iter().map(|song| song.id.clone()).collect::<Vec<_>>();
        for (removed, added) in [(2, true), (0, false), (2, false), (0, true)] {
            let mut world = World::new();
            let (left, b, right) = (world.song("a"), world.song("b"), world.song("a"));
            world.rune.extend([left.clone(), b.clone(), right.clone()]);
            world.apple.extend([left.clone(), b.clone(), right.clone()]);
            world.sync();
            world.apple.remove(removed);
            let mut expected = vec![left.id.clone(), b.id.clone(), right.id.clone()];
            expected.remove(removed);
            if added {
                let y = world.song("y");
                world.rune.push(y.clone());
                expected.push(y.id.clone());
            }
            world.sync();
            assert_eq!(ids(&world.rune), expected, "{removed} {added}");
            world.show(world.hidden.len());
            world.sync();
            assert_eq!(ids(&world.rune), expected, "{removed} {added}");
        }
    }

    #[test]
    fn lists_align_by_the_longest_run_of_the_same_songs_in_order() {
        let pairs = |a: &str, b: &str| align(&keys(a), &keys(b));
        assert_eq!(pairs("a b a", "a b"), [(0, 0), (1, 1)]);
        assert_eq!(pairs("a b a", "b a"), [(1, 0), (2, 1)]);
        assert_eq!(pairs("a a", "a"), [(0, 0)]);
        assert_eq!(
            pairs("x a b a y", "x b a y"),
            [(0, 0), (2, 1), (3, 2), (4, 3)]
        );
        assert_eq!(pairs("", "a"), []);
    }

    /// R35 review: joined as a first sync, of the songs a base appended that Apple does not
    /// show yet none is appended again; what Rune holds beyond them is.
    #[test]
    fn a_join_appends_no_song_apple_may_show_yet() {
        let merge = merge_joined(&keys("b"), &keys("a b a"), &keys("a"), true);
        assert_eq!(
            merge.rune,
            [Merged::Kept(0), Merged::Kept(1), Merged::Kept(2)]
        );
        assert_eq!(merge.push, [2]);
        let merge = merge_joined(&keys("b"), &keys("a b a"), &keys("a a"), true);
        assert!(merge.push.is_empty());
        assert_eq!(merge.removed, 0);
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
            &[true, false],
            true,
        );
        assert_eq!(merge.rune, [Merged::Kept(0), Merged::Kept(1)], "{merge:?}");
        assert_eq!(merge.push, [1]);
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
            &[true],
            true,
        );
        assert_eq!(merge.rune.len(), 2, "{merge:?}");
        assert_eq!(merge.pulled, 1);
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
            (&base_apple, &base_rune),
            &keys("b"),
            &keys("a b a"),
            &[Was::Sent, Was::Held, Was::Held],
            &keys("a"),
            &keys("a"),
            &[],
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
                        // The later entries of a song beyond those Rune held count as added.
                        let added: HashSet<usize> = added_positions(rune, &counts(base_rune))
                            .into_iter()
                            .collect();
                        let held: Vec<bool> =
                            (0..rune.len()).map(|at| !added.contains(&at)).collect();
                        let merge =
                            merge_tracks(Some((base_apple, base_rune)), apple, rune, &held, true);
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
