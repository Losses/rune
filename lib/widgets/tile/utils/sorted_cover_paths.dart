/// Returns the cover paths of a collection sorted by their integer key so
/// unordered maps from Rust always produce a deterministic tile order.
List<String> sortedCoverArtPaths(Map<int, String> coverArtMap) {
  final entries = coverArtMap.entries.toList()
    ..sort((a, b) => a.key.compareTo(b.key));
  return [for (final entry in entries) entry.value];
}
