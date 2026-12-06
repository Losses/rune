//! What a sync keeps of the last one, `sync_state.json` beside Rune's playlists (see
//! `RunePlaylists::sync_state`), and the song keys it names songs by.

use std::collections::{BTreeSet, HashMap};

use anyhow::{Context, Result};
use serde::{Deserialize, Deserializer, Serialize};

use crate::apple_music_binding::{
    AppleIdKind, AppleMusicBinding, AppleSongs, Tokens, catalog_track, is_library_song_id,
    song_of_track,
};
use crate::service::rune_playlists::{StoredEntry, StoredPlaylist};

use super::merge::Was;

/// The version of the file's format. A file of another version is not used: syncs stop, and so
/// do imports, of playlists and of likes alike, which come in at a later sign-in; the file is
/// left as it is (see `read`).
pub(crate) const FORMAT: u32 = 1;

/// What the last sync saw, both sides agreeing, by song key (see `SongKeys`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct SyncState {
    pub(crate) format: u32,
    /// The songs liked on both sides; None until the likes were synced once.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) likes: Option<BTreeSet<String>>,
    /// The playlists bound on both sides.
    #[serde(default)]
    pub(crate) playlists: Vec<PlaylistBase>,
    /// The Apple playlists Rune does not bring in, nor sync again: those whose Rune playlist the
    /// user deleted, and those deleted on Apple whose Rune playlist Rune keeps as its own.
    #[serde(default)]
    pub(crate) deleted_apple_playlists: BTreeSet<String>,
    /// The Apple playlist that holds the catalog songs Rune's mixes play that are nowhere else
    /// in the user's Apple Music, once one was made or found.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) holding_playlist_id: Option<String>,
    /// The songs Rune likes that Apple dislikes, which stay liked in Rune only, by song key, so
    /// each is told of once.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub(crate) kept_likes: BTreeSet<String>,
    /// Some ids of the account the state is of (see `AccountMark`); None before it was known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) account: Option<AccountMark>,
    /// Whether a sync was made, after which an import adds nothing to the state.
    #[serde(default)]
    pub(crate) synced: bool,
    /// The Apple playlists bound to Rune's that Apple no longer listed, which a sync does not
    /// believe at once: they are deleted in Rune only when the next sync finds them missing again
    /// and Apple answers 404 for each.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub(crate) pending_deletes: BTreeSet<String>,
    /// The Apple playlists bound to Rune's that read empty while they held songs, as Apple
    /// answers for a while for one it is still making consistent: emptied in Rune only when the
    /// next sync reads them empty again.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub(crate) pending_empty: BTreeSet<String>,
    /// The Rune playlists a sync asked Apple to make and did not hear back about, which may be
    /// on Apple all the same: the next sync binds such a one to it rather than make it twice.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) pending_creates: Vec<PendingCreate>,
    /// The merges of Rune playlists a sync was writing, noted before it wrote each, until it noted
    /// the base: the next sync takes the base of each that a Rune playlist is marked as written
    /// by (see `Merging`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) merging: Vec<Merging>,
    /// Whether the library was signed in to another account than the one this state was of,
    /// since which no sync went through the likes to their end and noted them: until one does,
    /// nothing is unliked on Apple, as Rune's unlikes were made under the account before.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(crate) account_reset: bool,
    /// Whether the library's own list of songs gave songs at the last sync, apart from the songs
    /// of the playlists.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(crate) library_songs: bool,
    /// Whether the last sync read the library's own list of songs empty though the one before
    /// read songs: not believed at once, as Apple answers so for a while, but once the next sync
    /// reads it empty again.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(crate) library_read_empty: bool,
    /// The hash of the Music User Token of the sign-in the state was last of (see
    /// `Tokens::user_hash`): the same hash tells the same account, whatever the ids tell; another
    /// tells nothing, as a sign-in again gets another token.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) token_hash: Option<TokenHash>,
    /// The songs sent to the playlist that holds the songs of mixes that a read of it did not
    /// show yet, as Apple may have taken them whatever it answered: never sent again.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub(crate) holding_sent: BTreeSet<String>,
    /// The sign-in that playlist was asked of Apple under without an answer, as Apple may have
    /// made it all the same: none is asked for again until Apple lists one, nor once another
    /// account signs in, unless the ids tell the playlist was asked of another one. A state kept
    /// before it noted the sign-in notes the request alone, which the ids cannot tell.
    #[serde(
        default,
        deserialize_with = "asked_or_flag",
        skip_serializing_if = "Option::is_none"
    )]
    pub(crate) holding_asked: Option<AskedUnder>,
    /// The playlist folders a sync asked Apple to make without an answer, as Apple may have made
    /// them all the same: none is asked for again until Apple lists it (see `FolderAsk`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) folders_asked: Vec<FolderAsk>,
    /// The songs, by song key, whose like a sync sent to Apple, or whose rating it asked Apple to
    /// remove, without hearing that Apple made it or refused it: Apple may hold either, so the
    /// next sync that reads their ratings does not take what Apple holds for a change of the
    /// user's, and joins both sides for them as a first sync does, Rune's decision first.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub(crate) likes_pending: BTreeSet<String>,
}

/// A request a sync asked of Apple under `holding_asked`, as a state kept the flag of it alone.
fn asked_or_flag<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<AskedUnder>, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Kept {
        Flag(bool),
        Asked(AskedUnder),
    }
    Ok(match Option::<Kept>::deserialize(deserializer)? {
        Some(Kept::Flag(true)) => Some(AskedUnder::default()),
        Some(Kept::Asked(asked)) => Some(asked),
        Some(Kept::Flag(false)) | None => None,
    })
}

/// The sign-in a write Apple may have made without saying so was sent under, which tells the
/// libraries that may hold what it made (see `verdict`).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct AskedUnder {
    /// The hash of the Music User Token it was sent with (see `Tokens::user_hash`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) token_hash: Option<TokenHash>,
    /// The mark of the library it was sent to, with the playlists the state then knew to be of
    /// its account (see `SyncState::known_playlists`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) account: Option<AccountMark>,
}

impl AskedUnder {
    /// What account a library of the sign-in `hash` that holds `library` and `listed` is of, as
    /// to this request (see `asked_verdict`).
    pub(crate) fn verdict(
        &self,
        hash: Option<&TokenHash>,
        library: &std::collections::HashSet<&str>,
        listed: &std::collections::HashSet<&str>,
    ) -> Verdict {
        asked_verdict(
            self.token_hash.as_ref(),
            self.account.as_ref(),
            hash,
            library,
            listed,
        )
    }
}

/// What account a library of the sign-in `hash` that holds `library` and `listed` is of, as to a
/// request sent under the sign-in `asked` to a library marked `account`: the one it was asked of
/// when the sign-in is the one it was sent under, else as its mark tells; a request without a
/// mark cannot tell.
pub(crate) fn asked_verdict(
    asked: Option<&TokenHash>,
    account: Option<&AccountMark>,
    hash: Option<&TokenHash>,
    library: &std::collections::HashSet<&str>,
    listed: &std::collections::HashSet<&str>,
) -> Verdict {
    if hash.is_some() && asked == hash {
        return Verdict::Same;
    }
    account.map_or(Verdict::Unknown, |account| account.verdict(library, listed))
}

/// A playlist folder a sync asked Apple to make without an answer, by the group it stands for
/// (see `folders`), which names its parent folder and its own name.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct FolderAsk {
    pub(crate) group: String,
    #[serde(flatten)]
    pub(crate) asked: AskedUnder,
}

/// The hash of the Music User Token of a sign-in (see `Tokens::user_hash`), which is never shown:
/// its `Debug` hides it, so nothing that holds it logs it.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub(crate) struct TokenHash(String);

impl TokenHash {
    /// The hash of the Music User Token of `tokens`.
    pub(crate) fn of(tokens: &Tokens) -> Self {
        Self(tokens.user_hash())
    }
}

impl std::fmt::Debug for TokenHash {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("<redacted>")
    }
}

/// The merge of a Rune playlist a sync was writing: its id, which the Rune playlist is marked
/// with in the same write (see `StoredPlaylist::merged_by`), by which the next sync tells that
/// the write was made, and the base the sync notes once it wrote the Rune playlist, before it
/// sent Apple anything.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Merging {
    /// Empty in one noted by a version before merges had ids, which is of no write.
    #[serde(default)]
    pub(crate) id: String,
    pub(crate) base: PlaylistBase,
}

/// A Rune playlist a sync asked Apple to make, as it was asked.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct PendingCreate {
    pub(crate) rune_id: String,
    pub(crate) name: String,
    /// The group of the folder it was made in (see `folders`).
    pub(crate) group: String,
    /// The songs it was made with, by song key, in order.
    pub(crate) tracks: Vec<String>,
    /// The occurrence of the Rune entry of each song of `tracks`, in order, which the base of
    /// the playlist bound once Apple answers holds (see `PlaylistBase::rune_occurrences`); empty
    /// for a request noted before they were.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) occurrences: Vec<String>,
    /// The Apple playlists of its name there were when it was asked for, none of which is the
    /// answer.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) before: Vec<String>,
    /// The mark of the library it was asked of, with the playlists the state then knew to be of
    /// its account (see `SyncState::known_playlists`), whose account alone may hold the answer;
    /// None when not known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) account: Option<AccountMark>,
    /// The hash of the Music User Token it was sent with (see `Tokens::user_hash`), which tells
    /// a library of the same sign-in holds its answer, whatever its mark tells.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) token_hash: Option<TokenHash>,
}

impl Default for SyncState {
    fn default() -> Self {
        Self {
            format: FORMAT,
            likes: None,
            playlists: Vec::new(),
            deleted_apple_playlists: BTreeSet::new(),
            holding_playlist_id: None,
            kept_likes: BTreeSet::new(),
            account: None,
            synced: false,
            pending_deletes: BTreeSet::new(),
            pending_empty: BTreeSet::new(),
            pending_creates: Vec::new(),
            merging: Vec::new(),
            account_reset: false,
            library_songs: false,
            library_read_empty: false,
            token_hash: None,
            holding_sent: BTreeSet::new(),
            holding_asked: None,
            folders_asked: Vec::new(),
            likes_pending: BTreeSet::new(),
        }
    }
}

impl SyncState {
    /// Whether it holds a base of anything, which a sync compares Apple and Rune with.
    pub(crate) fn has_base(&self) -> bool {
        self.likes.is_some() || !self.playlists.is_empty()
    }

    /// Names every song the state names by its key as `keys` name it now, each occurrence in
    /// place: a song first named by its library track is named by its catalog track once its
    /// catalog id is known, as the lists read now name it, so neither side seems to have
    /// changed it.
    pub(crate) fn name_songs_by(&mut self, keys: &SongKeys) {
        let rename = |list: &mut Vec<String>| {
            for key in list {
                *key = keys.key(key);
            }
        };
        for base in &mut self.playlists {
            rename(&mut base.apple_tracks);
            rename(&mut base.rune_tracks);
            rename(&mut base.appended);
            rename(&mut base.rune_local_tracks);
        }
        for create in &mut self.pending_creates {
            rename(&mut create.tracks);
        }
        if let Some(likes) = &mut self.likes {
            *likes = likes.iter().map(|key| keys.key(key)).collect();
        }
        self.kept_likes = self.kept_likes.iter().map(|key| keys.key(key)).collect();
        self.likes_pending = self.likes_pending.iter().map(|key| keys.key(key)).collect();
        self.holding_sent = self.holding_sent.iter().map(|key| keys.key(key)).collect();
    }

    /// The playlists the state knows to be of its account besides those of its mark: those
    /// bound, and the one that holds the songs of mixes, which a reset clears alike. Not those
    /// deleted in Rune, which may be of the account before.
    pub(crate) fn known_playlists(&self) -> impl Iterator<Item = &str> {
        self.playlists
            .iter()
            .map(|base| base.apple_id.as_str())
            .chain(self.holding_playlist_id.as_deref())
    }

    /// The mark of the account the state is of, with every playlist it knows to be of it (see
    /// `known_playlists`), which a mark taken before a sync made them on Apple lacks; None
    /// before anything of the account was known.
    pub(crate) fn known_account(&self) -> Option<AccountMark> {
        let known: Vec<String> = self.known_playlists().map(str::to_owned).collect();
        let mut mark = match &self.account {
            Some(account) => account.clone(),
            None if known.is_empty() => return None,
            // The playlists known are all of the account the state knows of.
            None => AccountMark {
                complete: true,
                ..AccountMark::default()
            },
        };
        mark.playlists.extend(known);
        Some(mark)
    }

    /// Whether the state holds anything of an account: what a sync or an import noted, or the
    /// account or sign-in it was noted under, even of a library that held nothing, as the
    /// decisions Rune holds since may be that account's.
    fn holds_anything(&self) -> bool {
        self.has_base()
            || !self.kept_likes.is_empty()
            || self.holding_playlist_id.is_some()
            || !self.pending_deletes.is_empty()
            || !self.pending_empty.is_empty()
            || self.account.is_some()
            || self.token_hash.is_some()
            || self.library_songs
            || !self.likes_pending.is_empty()
    }

    /// Sets what the state holds of its account aside, as another account signed in since (see
    /// `account_reset`): what is left is what may have been made on Apple under a sign-in of the
    /// library of the sign-in `hash` that holds `library` and `listed`, each request as its own
    /// sign-in tells (see `AskedUnder`), for none may be made twice: the playlists asked for
    /// without an answer, the folders, and the playlist of mixes with the songs sent to it.
    /// Requests of another account are forgotten, as this one holds no answer to them.
    pub(crate) fn set_aside(
        &mut self,
        hash: Option<&TokenHash>,
        library: &std::collections::HashSet<&str>,
        listed: &std::collections::HashSet<&str>,
    ) -> SyncState {
        let ours = |asked: &AskedUnder| asked.verdict(hash, library, listed) != Verdict::Another;
        let mut pending_creates = std::mem::take(&mut self.pending_creates);
        pending_creates.retain(|create| {
            asked_verdict(
                create.token_hash.as_ref(),
                create.account.as_ref(),
                hash,
                library,
                listed,
            ) != Verdict::Another
        });
        let mut folders_asked = std::mem::take(&mut self.folders_asked);
        folders_asked.retain(|ask| ours(&ask.asked));
        let holding_asked = self.holding_asked.take().filter(|asked| ours(asked));
        let holding_sent = if holding_asked.is_some() {
            std::mem::take(&mut self.holding_sent)
        } else {
            BTreeSet::new()
        };
        SyncState {
            account_reset: true,
            pending_creates,
            folders_asked,
            holding_asked,
            holding_sent,
            ..SyncState::default()
        }
    }

    /// Which account the state is of, as to a library of the sign-in `hash` that holds the
    /// library songs `library` and the playlists `listed`: the one place a sync or an import
    /// tells it. The same when it was noted under that sign-in, as a token is one account's, or
    /// when it holds nothing; else as the ids of the account it knows tell (see
    /// `AccountMark::verdict`); and another when it holds what an account decided but no id of
    /// it, as nothing tells it is this one's, and joining both sides removes nothing.
    pub(crate) fn owner(
        &self,
        hash: Option<&TokenHash>,
        library: &std::collections::HashSet<&str>,
        listed: &std::collections::HashSet<&str>,
    ) -> Verdict {
        if hash.is_some() && self.token_hash.as_ref() == hash {
            return Verdict::Same;
        }
        if !self.holds_anything() {
            return Verdict::Same;
        }
        match self.known_account() {
            Some(mark) if !mark.is_empty() => mark.verdict(library, listed),
            _ => Verdict::Another,
        }
    }

    /// Makes the state one an import under the sign-in `hash`, of a library that holds the
    /// library songs `library` and the playlists `listed`, notes to, as `owner` tells: kept when
    /// it is of the same account; else, of another one, as when an import or a sync of another
    /// sign-in was cut short, nothing it holds of an account is believed, and it is forgotten
    /// but the requests to make playlists, told apart on their own, and the playlists deleted
    /// in Rune: the playlists it bound come in as imported without a base, kept in Rune whatever
    /// the account, and the likes are joined by the first sync, as after another account signed
    /// in (see `account_reset`): nothing Rune unliked is unliked on this one. Answers whether
    /// the import may note to it: not while the account cannot be told, which a later import
    /// tells, as a sync does.
    ///
    /// `library` is None when the import could not read the songs: playlists alone that tell
    /// another account then cannot tell it while the state knows songs of its account, as the
    /// user may have replaced every playlist and kept the songs; the import waits.
    pub(crate) fn own_for_import(
        &mut self,
        hash: Option<&TokenHash>,
        library: Option<&std::collections::HashSet<&str>>,
        listed: &std::collections::HashSet<&str>,
    ) -> bool {
        let unread = std::collections::HashSet::new();
        let verdict = self.owner(hash, library.unwrap_or(&unread), listed);
        let songs_tell = self
            .known_account()
            .is_some_and(|account| !account.songs.is_empty());
        if verdict == Verdict::Unknown
            || (verdict == Verdict::Another && library.is_none() && songs_tell)
        {
            return false;
        }
        if verdict == Verdict::Another {
            let deleted = std::mem::take(&mut self.deleted_apple_playlists);
            *self = SyncState {
                deleted_apple_playlists: deleted,
                ..self.set_aside(hash, library.unwrap_or(&unread), listed)
            };
        }
        self.token_hash = hash.cloned();
        true
    }
}

/// What a library's ids tell of the account a mark is of (see `AccountMark::verdict`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Verdict {
    /// The library holds an id of the mark's.
    Same,
    /// The library holds none of the mark's ids, of a kind both hold ids of, and the mark holds
    /// every id the library it marks held.
    Another,
    /// The ids cannot tell: no kind of ids is held on both sides, or the mark is a sample.
    Unknown,
}

/// The ids of the songs and playlists of an Apple Music library, which are its account's alone:
/// the ids of another account's library share none of them, which tells a state of the account
/// signed in before (see `apple_music_account`, which tells the account of left records alike).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct AccountMark {
    #[serde(default)]
    pub(crate) songs: Vec<String>,
    #[serde(default)]
    pub(crate) playlists: Vec<String>,
    /// Whether it holds every id the library held; a mark kept before it did holds a sample,
    /// whose ids may all be gone from the same library.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(crate) complete: bool,
}

impl AccountMark {
    /// The mark of a library that holds the library songs `songs` and the playlists `playlists`.
    pub(crate) fn of<'a>(
        songs: impl IntoIterator<Item = &'a str>,
        playlists: impl IntoIterator<Item = &'a str>,
    ) -> Self {
        let sorted = |ids: &mut dyn Iterator<Item = &'a str>| {
            let ids: BTreeSet<&str> = ids.collect();
            ids.into_iter().map(str::to_owned).collect::<Vec<_>>()
        };
        Self {
            songs: sorted(&mut songs.into_iter().filter(|id| is_library_song_id(id))),
            playlists: sorted(&mut playlists.into_iter().filter(|id| id.starts_with("p."))),
            complete: true,
        }
    }

    /// Whether a library that holds `songs` and `playlists` holds any id of this mark's.
    pub(crate) fn shares_any(
        &self,
        songs: &std::collections::HashSet<&str>,
        playlists: &std::collections::HashSet<&str>,
    ) -> bool {
        self.songs.iter().any(|id| songs.contains(id.as_str()))
            || self
                .playlists
                .iter()
                .any(|id| playlists.contains(id.as_str()))
    }

    /// Whether the mark holds no id at all, which tells nothing of an account.
    pub(crate) fn is_empty(&self) -> bool {
        self.songs.is_empty() && self.playlists.is_empty()
    }

    /// What a library that holds `songs` and `playlists` is of: the account this marks when it
    /// holds any of the mark's ids; another when it holds none, of a kind both hold ids of, and
    /// the mark is complete; else the ids cannot tell, as for a kind one side holds none of, as
    /// Apple answers a list empty for a while, or for a sample whose ids the user removed.
    pub(crate) fn verdict(
        &self,
        songs: &std::collections::HashSet<&str>,
        playlists: &std::collections::HashSet<&str>,
    ) -> Verdict {
        if self.shares_any(songs, playlists) {
            return Verdict::Same;
        }
        let comparable = (!self.songs.is_empty() && !songs.is_empty())
            || (!self.playlists.is_empty() && !playlists.is_empty());
        if comparable && self.complete {
            Verdict::Another
        } else {
            Verdict::Unknown
        }
    }
}

/// A playlist bound on both sides, as the last sync left it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct PlaylistBase {
    pub(crate) apple_id: String,
    pub(crate) rune_id: String,
    /// The Apple playlist's name.
    pub(crate) name: String,
    /// The group of the Apple playlist's folder (see `folders`).
    pub(crate) group: String,
    /// The Rune playlist's name, which differs from Apple's once Rune renamed it.
    pub(crate) rune_name: String,
    /// The Rune playlist's group, which differs from Apple's once Rune moved it.
    pub(crate) rune_group: String,
    /// Whether Apple lets the user append to the playlist.
    pub(crate) can_edit: bool,
    /// The songs of the Apple playlist, by song key, in order.
    pub(crate) apple_tracks: Vec<String>,
    /// The songs of the Rune playlist, by song key, in order.
    pub(crate) rune_tracks: Vec<String>,
    /// The occurrence of each entry of the Rune playlist that `rune_tracks` holds, in order,
    /// which tells the entries Rune held then from copies of the same song added since (see
    /// `knows_occurrences`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) rune_occurrences: Vec<String>,
    /// The songs appended to the Apple playlist that no read showed yet, by song key, in order,
    /// which count as Apple's once a read shows them (see `confirm_appended`), and are kept until
    /// then, however many reads do not.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) appended: Vec<String>,
    /// The occurrence of the Rune entry of each song of `appended`, in order, which tells the
    /// entry Apple does not show yet from the others of its song.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) appended_occurrences: Vec<String>,
    /// The occurrences of the Rune entries that stay in Rune alone, as Apple did not let the
    /// sync append them (see `Was::Local`): left out of `rune_tracks`, which no removal Apple
    /// makes is taken for, and no copy Apple adds stands for.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) rune_local: Vec<String>,
    /// The songs of those entries, by song key, in order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) rune_local_tracks: Vec<String>,
    /// Whether an import noted it before it made the Rune playlist, which may not have been
    /// made: a Rune playlist missing for it was never there, rather than deleted in Rune.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(crate) pending_import: bool,
}

impl PlaylistBase {
    /// Whether the last sync left Apple holding songs of the playlist, those it appended
    /// included.
    pub(crate) fn expects_songs(&self) -> bool {
        !self.apple_tracks.is_empty() || !self.appended.is_empty()
    }

    /// The songs of the Apple playlist as the last sync left it, with those it appended that
    /// `apple`, the songs Apple has now, shows, in order; and the appended songs it does not
    /// show yet: they stay in Rune, as songs no sync appends again, are not taken for songs
    /// Apple removed, and wait for a later read to show them.
    #[cfg(test)]
    pub(crate) fn confirm_appended(&self, apple: &[String]) -> (Vec<String>, Vec<String>) {
        let (confirmed, missing) = self.confirm_appended_at(apple);
        let missing = missing
            .into_iter()
            .map(|at| self.appended[at].clone())
            .collect();
        (confirmed, missing)
    }

    /// The songs of the Apple playlist as the last sync left it with those it appended that
    /// `apple` shows, as `confirm_appended` answers them, and where in `appended` those it does
    /// not show are.
    ///
    /// Apple lists songs, not copies, so a copy is told by the count of its song alone. When
    /// Apple changes a song, removing or adding a copy, in the same interval between two syncs as
    /// it shows a copy appended of it that it did not show before, its list reads alike either
    /// way: a copy of that song may then stay one more on either side. None is lost, and none is
    /// appended again and again.
    pub(crate) fn confirm_appended_at(&self, apple: &[String]) -> (Vec<String>, Vec<usize>) {
        let mut left: std::collections::HashMap<&str, usize> = std::collections::HashMap::new();
        for key in apple {
            *left.entry(key.as_str()).or_default() += 1;
        }
        for key in &self.apple_tracks {
            if let Some(count) = left.get_mut(key.as_str()) {
                *count = count.saturating_sub(1);
            }
        }
        let mut confirmed = self.apple_tracks.clone();
        let mut missing = Vec::new();
        for (at, key) in self.appended.iter().enumerate() {
            match left.get_mut(key.as_str()) {
                Some(count) if *count > 0 => {
                    *count -= 1;
                    confirmed.push(key.clone());
                }
                _ => missing.push(at),
            }
        }
        (confirmed, missing)
    }

    /// Whether it notes the occurrence of each entry it holds, and of each song it appended,
    /// where known, as a sync since they were noted does: one kept by a version before notes
    /// none, or not of each, and tells no entry from another of its song (see
    /// `merge::plan_songs`).
    pub(crate) fn knows_occurrences(&self) -> bool {
        knows_occurrences(
            [
                (&self.rune_tracks[..], &self.rune_occurrences[..]),
                (&self.rune_local_tracks[..], &self.rune_local[..]),
            ],
            (&self.appended[..], &self.appended_occurrences[..]),
        )
    }

    /// The occurrences of the entries of the songs appended at `at` in `appended`: an empty one
    /// where it is not known, as a version before the occurrences were noted appended them.
    pub(crate) fn appended_occurrences_at(&self, at: &[usize]) -> Vec<String> {
        let known = self.appended_occurrences.len() == self.appended.len();
        at.iter()
            .map(|at| {
                if known {
                    self.appended_occurrences[*at].clone()
                } else {
                    String::new()
                }
            })
            .collect()
    }

    /// The occurrences of the entries that stay in Rune alone (see `rune_local`): not one
    /// appended since, though a sync stopped before it noted so.
    pub(crate) fn local_entries(&self) -> impl Iterator<Item = &str> {
        self.rune_local
            .iter()
            .filter(|occurrence| !self.appended_occurrences.contains(occurrence))
            .map(String::as_str)
    }

    /// What each entry of a Rune playlist, by its occurrence in `occurrences`, was when this was
    /// noted (see `Was`): one whose occurrence `sent` names was appended, and Apple does not show
    /// it yet; one `rune_local` names stays in Rune alone. Only of a base that knows the
    /// occurrences of its entries.
    pub(crate) fn entries_were(&self, occurrences: &[String], sent: &[String]) -> Vec<Was> {
        let local: std::collections::HashSet<&str> = self.local_entries().collect();
        let held: std::collections::HashSet<&str> =
            self.rune_occurrences.iter().map(String::as_str).collect();
        occurrences
            .iter()
            .map(|occurrence| {
                if sent.contains(occurrence) {
                    Was::Sent
                } else if local.contains(occurrence.as_str()) {
                    Was::Local
                } else if held.contains(occurrence.as_str()) {
                    Was::Held
                } else {
                    Was::Added
                }
            })
            .collect()
    }

    /// Whether `playlist` is as this left it: what the user did since may not be lost.
    /// Its entries are those the base holds, by their occurrences, and none stays in Rune alone
    /// (see `rune_local`). A base that does not know the occurrences of its entries cannot tell.
    pub(crate) fn unchanged(&self, playlist: &StoredPlaylist, keys: &SongKeys) -> bool {
        let occurrences: Vec<&str> = playlist
            .entries
            .iter()
            .map(|entry| entry.occurrence.as_str())
            .collect();
        self.knows_occurrences()
            && playlist.name == self.rune_name
            && playlist.group == self.rune_group
            && keys.of_entries(&playlist.entries) == self.rune_tracks
            && occurrences == self.rune_occurrences
            && !occurrences
                .iter()
                .any(|occurrence| self.rune_local.iter().any(|local| local == occurrence))
    }
}

/// Whether each list of entries, by song key, has beside it the occurrence of each, in order,
/// none of them empty, and the songs `appended` the occurrence of the entry of each, in order:
/// an empty one where it is not known. A base of a version before the occurrences were noted
/// holds none, or, once a sync of such a version appended songs, an empty one for each of those.
pub(crate) fn knows_occurrences(
    entries: [(&[String], &[String]); 2],
    (appended, appended_occurrences): (&[String], &[String]),
) -> bool {
    appended.len() == appended_occurrences.len()
        && entries.iter().all(|(tracks, occurrences)| {
            tracks.len() == occurrences.len()
                && occurrences.iter().all(|occurrence| !occurrence.is_empty())
        })
}

/// The state the last sync kept; None when there is none. A file that cannot be read, or holds
/// what this version cannot use, as a state of another format, fails, and is left as it is: it
/// may be the only note of what a sync asked of Apple, so no sync runs as a first one over it.
pub(crate) async fn read(binding: &AppleMusicBinding) -> Result<Option<SyncState>> {
    let Some(bytes) = binding
        .rune_playlists
        .sync_state()
        .await
        .context("reading the Apple Music sync state")?
    else {
        return Ok(None);
    };
    let state = serde_json::from_slice::<SyncState>(&bytes)
        .context("reading the Apple Music sync state")?;
    if state.format != FORMAT {
        anyhow::bail!(
            "the Apple Music sync state is of format {}, which this version cannot use",
            state.format
        );
    }
    Ok(Some(state))
}

/// Keeps `state` for the next sync as `write` does, while the sign-in `changes` counts is still
/// the one (see `AppleMusicBinding::fence`). Answers whether it was kept.
pub(crate) async fn write_under(
    binding: &AppleMusicBinding,
    state: &SyncState,
    changes: u64,
) -> Result<bool> {
    let bytes = serde_json::to_vec_pretty(state)?;
    binding
        .rune_playlists
        .write_sync_state_fenced(bytes, binding.fence(changes))
        .await
        .context("saving the Apple Music sync state")
}

/// Keeps `state` for the next sync.
pub(crate) async fn write(binding: &AppleMusicBinding, state: &SyncState) -> Result<()> {
    let bytes = serde_json::to_vec_pretty(state)?;
    binding
        .rune_playlists
        .write_sync_state(bytes)
        .await
        .context("saving the Apple Music sync state")
}

/// Names each song by one key, whichever of its tracks names it: a library copy and the catalog
/// song it is a copy of are one song. The key of a song with a catalog id is its catalog track,
/// `catalog:<id>`, as a catalog id does not change while a library copy comes and goes; a song
/// of the library without one, as a song the user uploaded, is named by its library track.
#[derive(Clone, Debug, Default)]
pub(crate) struct SongKeys {
    /// The catalog id of each library song whose catalog id is known, by library id.
    catalog_of: HashMap<String, String>,
    /// The library song of the library now that is a copy of each catalog song, by catalog id.
    library_of: HashMap<String, String>,
    /// The library songs the library holds now.
    in_library: std::collections::HashSet<String>,
}

impl SongKeys {
    /// The keys the song list `songs` tells: the library's songs, and the catalog ids of those
    /// that have one.
    pub(crate) fn of_songs(songs: &AppleSongs) -> Self {
        let mut keys = Self::default();
        for (track, song) in songs.entries() {
            if !is_library_song_id(track) {
                continue;
            }
            keys.in_library.insert(track.to_owned());
            if let Some(catalog_id) = song.store_id().filter(|id| !id.is_empty()) {
                keys.catalog_of
                    .insert(track.to_owned(), catalog_id.to_owned());
            }
        }
        // The copy the song list names of a catalog song first, then each library song in the
        // order the list holds them: the copy chosen does not change from one read to the next.
        for (catalog_id, library_id) in songs.twins() {
            keys.catalog_of
                .entry(library_id.to_owned())
                .or_insert_with(|| catalog_id.to_owned());
            if keys.in_library.contains(library_id) {
                keys.library_of
                    .entry(catalog_id.to_owned())
                    .or_insert_with(|| library_id.to_owned());
            }
        }
        for (track, _) in songs.entries() {
            if let Some(catalog_id) = keys.catalog_of.get(track)
                && keys.in_library.contains(track)
            {
                keys.library_of
                    .entry(catalog_id.clone())
                    .or_insert_with(|| track.to_owned());
            }
        }
        keys
    }

    /// Notes that the library song `library_id` is a copy of the catalog song `catalog_id`, as
    /// a playlist's song or entry tells, unless that is known already.
    pub(crate) fn note(&mut self, library_id: &str, catalog_id: Option<&str>) {
        if let Some(catalog_id) = catalog_id.filter(|id| !id.is_empty())
            && is_library_song_id(library_id)
        {
            self.catalog_of
                .entry(library_id.to_owned())
                .or_insert_with(|| catalog_id.to_owned());
        }
    }

    /// Notes what the entries of Rune's playlists know of their songs' catalog ids.
    pub(crate) fn note_entries<'a>(&mut self, entries: impl IntoIterator<Item = &'a StoredEntry>) {
        for entry in entries {
            self.note(&entry.track, entry.about.catalog_id.as_deref());
        }
    }

    /// The key of the song `track` names.
    pub(crate) fn key(&self, track: &str) -> String {
        match self.catalog_of.get(track) {
            Some(catalog_id) => catalog_track(catalog_id),
            None => track.to_owned(),
        }
    }

    /// The keys of the songs of `entries`, in order.
    pub(crate) fn of_entries(&self, entries: &[StoredEntry]) -> Vec<String> {
        entries.iter().map(|entry| self.key(&entry.track)).collect()
    }

    /// The library songs the library holds now.
    pub(crate) fn library_songs(&self) -> impl Iterator<Item = &str> {
        self.in_library.iter().map(String::as_str)
    }

    /// Whether the library holds the library song `track` now.
    pub(crate) fn in_library(&self, track: &str) -> bool {
        self.in_library.contains(track)
    }

    /// The library song of the library now that the song `key` names: itself when it is one,
    /// or the library's copy of its catalog song.
    pub(crate) fn library_copy(&self, key: &str) -> Option<&str> {
        match song_of_track(key)? {
            (AppleIdKind::LibrarySong, id) => self.in_library.get(id).map(String::as_str),
            (AppleIdKind::CatalogSong, id) => self.library_of.get(id).map(String::as_str),
            _ => None,
        }
    }

    /// The catalog id of the song `key` names, if it has one.
    pub(crate) fn catalog_id<'a>(&self, key: &'a str) -> Option<&'a str> {
        match song_of_track(key)? {
            (AppleIdKind::CatalogSong, id) => Some(id),
            _ => None,
        }
    }

    /// The track Rune names the song `key` by: its library copy when the library holds one,
    /// else the key itself.
    pub(crate) fn track(&self, key: &str) -> String {
        self.library_copy(key)
            .map_or_else(|| key.to_owned(), str::to_owned)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::service::rune_playlists::TrackAbout;

    fn entry(track: &str, catalog_id: Option<&str>) -> StoredEntry {
        StoredEntry {
            occurrence: track.to_owned(),
            track: track.to_owned(),
            about: TrackAbout {
                catalog_id: catalog_id.map(str::to_owned),
                ..TrackAbout::default()
            },
        }
    }

    #[test]
    fn a_library_copy_and_its_catalog_song_share_a_key() {
        let mut keys = SongKeys::default();
        keys.in_library.insert("i.a".into());
        keys.note("i.a", Some("100"));
        keys.library_of.insert("100".into(), "i.a".into());
        keys.note_entries([&entry("i.gone", Some("200")), &entry("i.mine", None)]);
        assert_eq!(keys.key("i.a"), "catalog:100");
        assert_eq!(keys.key("catalog:100"), "catalog:100");
        // A library song no longer in the library keeps the key its entry knew.
        assert_eq!(keys.key("i.gone"), "catalog:200");
        assert_eq!(keys.library_copy("catalog:200"), None);
        // A song without a catalog id is its own key.
        assert_eq!(keys.key("i.mine"), "i.mine");
        assert_eq!(keys.track("catalog:100"), "i.a");
        assert_eq!(keys.track("catalog:200"), "catalog:200");
        assert_eq!(keys.library_copy("catalog:100"), Some("i.a"));
        assert_eq!(keys.catalog_id("catalog:100"), Some("100"));
        assert_eq!(keys.catalog_id("i.mine"), None);
        // A catalog id given later does not replace the first one known.
        keys.note("i.a", Some("999"));
        assert_eq!(keys.key("i.a"), "catalog:100");
    }

    /// R28 review: a song known by its library id is named by its catalog id in every field
    /// that holds songs by key; the occurrences of Rune's entries and the ids of the account's
    /// mark are no song keys, and stay as they are.
    #[test]
    fn every_song_the_state_holds_by_key_is_named_anew() {
        let old = || vec!["i.1".to_owned()];
        let set = || old().into_iter().collect::<BTreeSet<String>>();
        let mut state = SyncState {
            likes: Some(set()),
            kept_likes: set(),
            likes_pending: set(),
            holding_sent: set(),
            playlists: vec![PlaylistBase {
                apple_id: "p.1".into(),
                rune_id: "r1".into(),
                name: "N".into(),
                group: String::new(),
                rune_name: "N".into(),
                rune_group: String::new(),
                can_edit: true,
                apple_tracks: old(),
                rune_tracks: old(),
                rune_occurrences: vec!["e1".into()],
                appended: old(),
                appended_occurrences: vec!["e1".into()],
                rune_local: vec!["e3".into()],
                rune_local_tracks: old(),
                pending_import: false,
            }],
            pending_creates: vec![PendingCreate {
                rune_id: "r2".into(),
                name: "M".into(),
                group: String::new(),
                tracks: old(),
                occurrences: vec!["e2".into()],
                before: Vec::new(),
                account: Some(AccountMark::of(["i.1"], [])),
                token_hash: None,
            }],
            account: Some(AccountMark::of(["i.1"], [])),
            ..SyncState::default()
        };
        let mut keys = SongKeys::default();
        keys.note("i.1", Some("1"));
        state.name_songs_by(&keys);
        let new = vec!["catalog:1".to_owned()];
        let new_set: BTreeSet<String> = new.iter().cloned().collect();
        assert_eq!(state.likes, Some(new_set.clone()));
        assert_eq!(state.kept_likes, new_set);
        assert_eq!(state.likes_pending, new_set);
        assert_eq!(state.holding_sent, new_set);
        let base = &state.playlists[0];
        assert_eq!((&base.apple_tracks, &base.rune_tracks), (&new, &new));
        assert_eq!(base.appended, new);
        assert_eq!(base.rune_occurrences, ["e1"]);
        assert_eq!(base.appended_occurrences, ["e1"]);
        assert_eq!(base.rune_local, ["e3"]);
        assert_eq!(base.rune_local_tracks, new);
        assert_eq!(state.pending_creates[0].tracks, new);
        assert_eq!(
            state.pending_creates[0].account.as_ref().unwrap().songs,
            ["i.1"]
        );
        assert_eq!(state.account.as_ref().unwrap().songs, ["i.1"]);
    }

    /// R34 review: a playlist whose songs read as the base's, but by other entries, or with one
    /// that stays in Rune alone, changed since.
    #[test]
    fn a_playlist_of_other_entries_of_the_same_songs_changed() {
        let entry = |occurrence: &str, track: &str| StoredEntry {
            occurrence: occurrence.to_owned(),
            track: track.to_owned(),
            about: TrackAbout::default(),
        };
        let base = PlaylistBase {
            apple_id: "p".into(),
            rune_id: "r".into(),
            name: "N".into(),
            group: "G".into(),
            rune_name: "N".into(),
            rune_group: "G".into(),
            can_edit: false,
            apple_tracks: vec!["b".into(), "a".into()],
            rune_tracks: vec!["b".into(), "a".into()],
            rune_occurrences: vec!["eb".into(), "eold".into()],
            appended: Vec::new(),
            appended_occurrences: Vec::new(),
            rune_local: vec!["el".into()],
            rune_local_tracks: vec!["a".into()],
            pending_import: false,
        };
        let playlist = |entries: Vec<StoredEntry>| StoredPlaylist {
            id: "r".into(),
            name: "N".into(),
            group: "G".into(),
            entries,
            imported_from: Some("p".into()),
            merged_by: None,
        };
        let keys = SongKeys::default();
        assert!(base.unchanged(&playlist(vec![entry("eb", "b"), entry("eold", "a")]), &keys));
        assert!(!base.unchanged(&playlist(vec![entry("eb", "b"), entry("el", "a")]), &keys));
        assert!(!base.unchanged(&playlist(vec![entry("eb", "b"), entry("enew", "a")]), &keys));
        // R35 review: a base that does not know the occurrences of its entries cannot tell
        // whether the playlist holds the entries it held.
        let unknown = PlaylistBase {
            rune_occurrences: Vec::new(),
            rune_local: Vec::new(),
            rune_local_tracks: Vec::new(),
            ..base
        };
        assert!(!unknown.unchanged(&playlist(vec![entry("eb", "b"), entry("eold", "a")]), &keys));
    }

    /// R39 review: a merge noted by a version before merges had ids is read, as one of no write,
    /// with all else the state holds.
    #[test]
    fn a_merge_noted_without_an_id_is_read_as_of_no_write() {
        let base = PlaylistBase {
            apple_id: "p".into(),
            rune_id: "r".into(),
            name: "N".into(),
            group: "G".into(),
            rune_name: "N".into(),
            rune_group: "G".into(),
            can_edit: true,
            apple_tracks: vec!["a".into()],
            rune_tracks: vec!["a".into()],
            rune_occurrences: vec!["e".into()],
            appended: Vec::new(),
            appended_occurrences: Vec::new(),
            rune_local: Vec::new(),
            rune_local_tracks: Vec::new(),
            pending_import: false,
        };
        let mut json = serde_json::to_value(SyncState {
            playlists: vec![base.clone()],
            ..SyncState::default()
        })
        .unwrap();
        json["merging"] = serde_json::json!([{"base": base, "entries": ["e"]}]);
        let state: SyncState = serde_json::from_value(json).unwrap();
        assert_eq!(state.playlists, [base]);
        assert_eq!(state.merging.len(), 1);
        assert!(state.merging[0].id.is_empty());
    }

    #[test]
    fn a_mark_tells_another_account_by_ids_it_does_not_share() {
        use Verdict::*;
        use std::collections::HashSet;
        let mark = AccountMark::of(["i.1", "i.2", "catalog:9"], ["p.a", "pl.catalog"]);
        assert_eq!(mark.songs, ["i.1", "i.2"]);
        assert_eq!(mark.playlists, ["p.a"]);
        let set = |ids: &[&'static str]| ids.iter().copied().collect::<HashSet<&str>>();
        assert_eq!(mark.verdict(&set(&["i.2", "i.9"]), &set(&[])), Same);
        assert_eq!(mark.verdict(&set(&[]), &set(&["p.a"])), Same);
        assert_eq!(mark.verdict(&set(&["i.9"]), &set(&["p.z"])), Another);
        assert_eq!(mark.verdict(&set(&["i.9"]), &set(&[])), Another);
        assert_eq!(mark.verdict(&set(&[]), &set(&["p.z"])), Another);
        // An empty library cannot tell.
        assert_eq!(mark.verdict(&set(&[]), &set(&[])), Unknown);
        // Nor a mark of an empty library.
        let blank = AccountMark::of([], []);
        assert!(blank.is_empty());
        assert_eq!(blank.verdict(&set(&["i.9"]), &set(&[])), Unknown);
        // Nor a kind one side holds none of: songs read empty with a mark of songs alone, or
        // playlists listed none with a mark of playlists alone.
        let songs_only = AccountMark::of(["i.1"], []);
        assert_eq!(songs_only.verdict(&set(&[]), &set(&["p.new"])), Unknown);
        assert_eq!(
            songs_only.verdict(&set(&["i.9"]), &set(&["p.new"])),
            Another
        );
        let playlists_only = AccountMark::of([], ["p.a"]);
        assert_eq!(playlists_only.verdict(&set(&["i.9"]), &set(&[])), Unknown);
        assert_eq!(
            playlists_only.verdict(&set(&["i.9"]), &set(&["p.z"])),
            Another
        );
    }

    #[test]
    fn a_mark_keeps_every_id_and_a_sample_kept_before_cannot_tell_another() {
        use std::collections::HashSet;
        fn set(ids: &[String]) -> HashSet<&str> {
            ids.iter().map(String::as_str).collect()
        }
        // Seventeen songs, and no playlist: the user removes all but the last.
        let songs: Vec<String> = (10..27).map(|at| format!("i.{at}")).collect();
        let mark = AccountMark::of(songs.iter().map(String::as_str), []);
        assert_eq!(mark.songs.len(), 17);
        assert_eq!(
            mark.verdict(&set(&songs[16..]), &HashSet::new()),
            Verdict::Same
        );
        // A sample kept before, whose ids are all gone.
        let sample = AccountMark {
            songs: songs[..16].to_vec(),
            playlists: Vec::new(),
            complete: false,
        };
        assert_eq!(
            sample.verdict(&set(&songs[16..]), &HashSet::new()),
            Verdict::Unknown
        );
    }

    #[test]
    fn songs_appended_count_once_a_read_shows_them() {
        let base = PlaylistBase {
            apple_id: "p".into(),
            rune_id: "r".into(),
            name: "N".into(),
            group: "G".into(),
            rune_name: "N".into(),
            rune_group: "G".into(),
            can_edit: true,
            apple_tracks: vec!["a".into(), "b".into()],
            rune_tracks: Vec::new(),
            rune_occurrences: Vec::new(),
            appended: vec!["c".into(), "a".into(), "d".into()],
            appended_occurrences: Vec::new(),
            rune_local: Vec::new(),
            rune_local_tracks: Vec::new(),
            pending_import: false,
        };
        let keys = |list: &str| {
            list.split_whitespace()
                .map(str::to_owned)
                .collect::<Vec<_>>()
        };
        assert_eq!(
            base.confirm_appended(&keys("a b c a d")),
            (keys("a b c a d"), Vec::new())
        );
        // A second "a" Apple does not show, nor "d".
        assert_eq!(
            base.confirm_appended(&keys("a b c")),
            (keys("a b c"), keys("a d"))
        );
        assert_eq!(base.confirm_appended(&[]), (keys("a b"), keys("c a d")));
        assert!(base.expects_songs());
        let appended_only = PlaylistBase {
            apple_tracks: Vec::new(),
            ..base.clone()
        };
        assert!(appended_only.expects_songs());
        let none = PlaylistBase {
            appended: Vec::new(),
            ..appended_only
        };
        assert!(!none.expects_songs());
    }

    #[test]
    fn the_state_reads_back_and_leaves_out_what_it_lacks() {
        let state = SyncState::default();
        let written = serde_json::to_string(&state).unwrap();
        assert!(!written.contains("likes") && !written.contains("holding"));
        assert_eq!(serde_json::from_str::<SyncState>(&written).unwrap(), state);
        let bare: SyncState = serde_json::from_str(r#"{"format": 1}"#).unwrap();
        assert_eq!(bare, state);
    }
}
