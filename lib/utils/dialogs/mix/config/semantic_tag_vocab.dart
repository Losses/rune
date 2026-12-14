import '../../../../bindings/bindings.dart';
import '../../../../l10n/app_localizations.dart';
import '../utils/mix_editor_data.dart';

/// Legacy V1 stock-music MTG tags hidden from default suggestions if still
/// present in an un-reanalyzed library's tag frequencies, unless explicitly
/// searched for or already selected in a mix.
const Set<String> kHiddenNoisySemanticTags = {
  'corporate',
  'advertising',
  'commercial',
  'trailer',
  'documentary',
  'background',
};

const List<String> kSemanticMoodTags = [
  'film',
  'mellow',
  'relaxing',
  'emotional',
  'energetic',
  'happy',
  'love',
  'epic',
  'dark',
  'melancholic',
  'meditative',
  'sad',
  'ballad',
  'melodic',
  'groovy',
  'romantic',
  'dream',
  'calm',
  'upbeat',
  'inspiring',
  'fun',
  'space',
  'uplifting',
  'deep',
  'slow',
  'heavy',
  'summer',
  'party',
  'sexy',
  'drama',
  'dramatic',
  'soft',
  'soundscape',
  'children',
  'positive',
  'powerful',
  'motivational',
  'action',
  'funny',
  'adventure',
  'christmas',
  'sport',
  'cool',
  'nature',
  'hopeful',
  'travel',
  'retro',
  'warm',
  'fast',
  'holiday',
  'atmospheric',
  'peaceful',
  'acoustic',
  'minimal',
  'abstract',
  'horror',
  'comedy',
  'spiritual',
  'nostalgic',
];

const List<String> kSemanticGenreTags = [
  'rock',
  'pop',
  'electronic',
  'cinematic',
  'ambient',
  'folk',
  'indie',
  'metal',
  'classical',
  'techno',
  'jazz',
  'hip_hop',
  'chillout',
  'experimental',
  'soundtrack',
  'game',
  'easy_listening',
  'rnb',
  'house',
  'world',
  'dance',
  'instrumental',
  'punk',
  'downtempo',
  'blues',
  'funk',
  'soul',
  'singer_songwriter',
  'trance',
  'reggae',
  'cyberpunk',
  'psychedelic',
  'lounge',
  'hardcore',
  'lo_fi',
  'country',
  'dubstep',
  'industrial',
  'trip_hop',
  'latin',
  'disco',
  'kpop',
  'post_rock',
  'new_age',
  'shoegaze',
  'trap',
  'idm',
  'drum_and_bass',
  'synthwave',
  'bossa_nova',
  'edm',
  'math_rock',
  'noise',
  'jpop',
  'avant_garde',
  'ska',
  'drone',
  'chiptune',
  'dark_ambient',
  'glitch',
  'anime',
  'garage',
  'phonk',
  'acid_jazz',
];

const List<String> kSemanticInstrumentTags = [
  'vocals',
  'synthesizer',
  'piano',
  'bass',
  'drums',
  'guitar',
  'female_vocals',
  'electric_guitar',
  'percussion',
  'strings',
  'violin',
  'acoustic_guitar',
  'trumpet',
  'keyboard',
  'flute',
  'harp',
  'saxophone',
  'cello',
  'drum_machine',
  'male_vocals',
  'organ',
  'sampler',
  'electric_piano',
  'orchestra',
  'choir',
  'classical_guitar',
  'accordion',
  'brass',
  'acoustic_bass',
  'viola',
  'bells',
  '808',
];

String formatSemanticTagTerm(String term) {
  final spaced = term.replaceAll('_', ' ').trim();
  if (spaced.isEmpty) return spaced;
  return '${spaced[0].toUpperCase()}${spaced.substring(1)}';
}

String formatSemanticTagLabel(AppLocalizations? s, SemanticTagSelection tag) {
  final formatted = formatSemanticTagTerm(tag.term);
  final kind = tag.kind;
  if (kind == null) return formatted;
  final kindLabel = switch (kind) {
    'mood' => s?.tagKindMood ?? 'Mood',
    'genre' => s?.tagKindGenre ?? 'Genre',
    'instrument' => s?.tagKindInstrument ?? 'Instrument',
    _ => formatSemanticTagTerm(kind),
  };
  return '$formatted ($kindLabel)';
}

List<SemanticTagSelection> buildSemanticTagSuggestions({
  required List<SemanticTagFrequency> libraryFrequencies,
  Iterable<SemanticTagSelection> selectedTags = const [],
  String query = '',
}) {
  final selectedSet = selectedTags.toSet();
  final trimmedQuery = query.trim().toLowerCase();
  final normalizedQuery = trimmedQuery.replaceAll('_', ' ');
  final isSearching = trimmedQuery.isNotEmpty;

  final countByKey = <String, int>{};
  for (final freq in libraryFrequencies) {
    final kind = freq.kind.trim().toLowerCase();
    final term = freq.term.trim().toLowerCase();
    if (kind.isEmpty || term.isEmpty) continue;
    countByKey['$kind:$term'] = freq.count;
  }

  final allCandidates = <SemanticTagSelection>[
    for (final term in kSemanticMoodTags)
      SemanticTagSelection(kind: 'mood', term: term),
    for (final term in kSemanticGenreTags)
      SemanticTagSelection(kind: 'genre', term: term),
    for (final term in kSemanticInstrumentTags)
      SemanticTagSelection(kind: 'instrument', term: term),
  ];

  final seenKeys = allCandidates.map((t) => t.key).toSet();
  for (final freq in libraryFrequencies) {
    final kind = freq.kind.trim().toLowerCase();
    final term = freq.term.trim().toLowerCase();
    if (kind.isEmpty || term.isEmpty) continue;
    final tag = SemanticTagSelection(kind: kind, term: term);
    if (seenKeys.add(tag.key)) {
      allCandidates.add(tag);
    }
  }
  for (final tag in selectedTags) {
    if (seenKeys.add(tag.key)) {
      allCandidates.add(tag);
    }
  }

  final filtered = allCandidates.where((tag) {
    final isNoisy = kHiddenNoisySemanticTags.contains(tag.term);
    if (isNoisy && !isSearching && !selectedSet.contains(tag)) {
      return false;
    }
    if (!isSearching) return true;

    final termLower = tag.term.toLowerCase();
    final termSpaced = termLower.replaceAll('_', ' ');
    final kindLower = (tag.kind ?? '').toLowerCase();
    return termLower.contains(trimmedQuery) ||
        termSpaced.contains(normalizedQuery) ||
        kindLower.contains(trimmedQuery);
  }).toList();

  final orderIndex = <String, int>{
    for (var i = 0; i < allCandidates.length; i++) allCandidates[i].key: i,
  };

  filtered.sort((a, b) {
    final countA = countByKey[a.key] ?? 0;
    final countB = countByKey[b.key] ?? 0;
    if (countA != countB) {
      return countB.compareTo(countA);
    }
    return (orderIndex[a.key] ?? 0).compareTo(orderIndex[b.key] ?? 0);
  });

  return filtered;
}
