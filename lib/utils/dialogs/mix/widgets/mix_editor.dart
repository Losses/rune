import 'package:provider/provider.dart';
import 'package:fluent_ui/fluent_ui.dart';

import '../../../../utils/api/fetch_collection_by_ids.dart';
import '../../../../utils/api/fetch_media_file_by_ids.dart';
import '../../../../utils/api/list_semantic_tags.dart';
import '../../../../utils/api/search_collection_summary.dart';
import '../../../../utils/api/search_for.dart';
import '../../../../utils/api/fetch_collection_group_summary_title.dart';
import '../../../../bindings/bindings.dart';
import '../../../../providers/responsive_providers.dart';
import '../../../../utils/l10n.dart';

import '../../../api/fetch_track_summary.dart';
import '../../../dialogs/mix/widgets/input_section.dart';
import '../../../dialogs/mix/widgets/editable_combo_box_section.dart';

import '../config/liked_items.dart';
import '../config/mode_select_items.dart';
import '../config/semantic_tag_vocab.dart';
import '../config/sort_order_items.dart';
import '../config/sort_select_items.dart';
import '../config/recommend_select_items.dart';
import '../utils/mix_editor_data.dart';

import 'number_section.dart';
import 'slider_section.dart';
import 'directory_section.dart';
import 'select_input_section.dart';
import 'mix_editor_controller.dart';
import 'select_buttons_section.dart';
import 'search_chip_input_section.dart';
import 'tone_range_section.dart';

class MixEditor extends StatefulWidget {
  final MixEditorController? controller;

  /// Optional suggestion data sources for isolated editor tests.
  @visibleForTesting
  final Future<List<AutoSuggestBoxItem<int>>> Function(CollectionType)?
  initialSuggestions;
  @visibleForTesting
  final Future<List<String>> Function()? groupSuggestions;
  @visibleForTesting
  final Future<List<SemanticTagFrequency>> Function()? semanticTagFrequencies;

  const MixEditor({
    super.key,
    this.controller,
    this.initialSuggestions,
    this.groupSuggestions,
    this.semanticTagFrequencies,
  });

  @override
  State<MixEditor> createState() => _MixEditorState();
}

class _MixEditorState extends State<MixEditor> {
  late MixEditorController _controller;
  late bool _ownsController;
  Future<List<SemanticTagFrequency>>? _semanticTagFrequenciesFuture;

  @override
  void initState() {
    super.initState();

    _ownsController = widget.controller == null;
    _controller = widget.controller ?? MixEditorController();
  }

  @override
  void didUpdateWidget(covariant MixEditor oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (oldWidget.controller != widget.controller) {
      if (_ownsController) _controller.dispose();
      _ownsController = widget.controller == null;
      _controller = widget.controller ?? MixEditorController();
    }
    if (oldWidget.semanticTagFrequencies != widget.semanticTagFrequencies) {
      _semanticTagFrequenciesFuture = null;
    }
  }

  @override
  void dispose() {
    if (_ownsController) {
      _controller.dispose();
    }
    super.dispose();
  }

  Future<List<AutoSuggestBoxItem<SemanticTagSelection>>>
  _getSemanticTagSuggestions(BuildContext context, {String query = ''}) async {
    _semanticTagFrequenciesFuture ??=
        (widget.semanticTagFrequencies ?? listSemanticTags)();
    final freqs = await _semanticTagFrequenciesFuture!;
    if (!context.mounted) return const [];
    final s = S.of(context);
    final selected = _controller.semanticTagsController.selectedItems
        .map((item) => item.value)
        .whereType<SemanticTagSelection>();
    final tags = buildSemanticTagSuggestions(
      libraryFrequencies: freqs,
      selectedTags: selected,
      query: query,
    );
    return tags
        .map(
          (tag) => AutoSuggestBoxItem<SemanticTagSelection>(
            value: tag,
            label: formatSemanticTagLabel(s, tag),
          ),
        )
        .toList();
  }

  @override
  Widget build(BuildContext context) {
    return SmallerOrEqualTo(
      deviceType: DeviceType.zune,
      builder: (context, isMini) {
        return ChangeNotifierProvider<MixEditorController>.value(
          key: ObjectKey(_controller),
          value: _controller,
          child: ListView(
            padding: isMini ? null : const EdgeInsets.only(right: 16),
            children: [
              InputSection(
                controller: _controller.titleController,
                title: S.of(context).title,
              ),
              EditableComboBoxSection(
                controller: _controller.groupController,
                title: S.of(context).group,
                getItems:
                    widget.groupSuggestions ??
                    () => fetchCollectionGroupSummaryTitle(CollectionType.mix),
              ),
              SearchChipInputSection<int>(
                controller: _controller.artistsController,
                title: S.of(context).artists,
                getInitResult: () =>
                    (widget.initialSuggestions ?? getInitResult)(
                      CollectionType.artist,
                    ),
                searchForItems: (query) =>
                    _searchItems(query, SearchField.artist, (x) async {
                      return (await fetchCollectionByIds(
                        CollectionType.artist,
                        x,
                      )).map((x) => (x.id, x.name)).toList();
                    }),
              ),
              SearchChipInputSection<int>(
                controller: _controller.albumsController,
                title: S.of(context).albums,
                getInitResult: () =>
                    (widget.initialSuggestions ?? getInitResult)(
                      CollectionType.album,
                    ),
                searchForItems: (query) =>
                    _searchItems(query, SearchField.album, (x) async {
                      return (await fetchCollectionByIds(
                        CollectionType.album,
                        x,
                      )).map((x) => (x.id, x.name)).toList();
                    }),
              ),
              SearchChipInputSection<int>(
                controller: _controller.genresController,
                title: S.of(context).genres,
                getInitResult: () =>
                    (widget.initialSuggestions ?? getInitResult)(
                      CollectionType.genre,
                    ),
                searchForItems: (query) =>
                    _searchItems(query, SearchField.genre, (x) async {
                      return (await fetchCollectionByIds(
                        CollectionType.genre,
                        x,
                      )).map((x) => (x.id, x.name)).toList();
                    }),
              ),
              SearchChipInputSection<int>(
                controller: _controller.playlistsController,
                title: S.of(context).playlists,
                getInitResult: () =>
                    (widget.initialSuggestions ?? getInitResult)(
                      CollectionType.playlist,
                    ),
                searchForItems: (query) =>
                    _searchItems(query, SearchField.playlist, (x) async {
                      return (await fetchCollectionByIds(
                        CollectionType.playlist,
                        x,
                      )).map((x) => (x.id, x.name)).toList();
                    }),
              ),
              SearchChipInputSection<int>(
                controller: _controller.tracksController,
                title: S.of(context).tracks,
                getInitResult: () async {
                  if (widget.initialSuggestions != null) {
                    return widget.initialSuggestions!(CollectionType.track);
                  }
                  return (await fetchTrackSummary(context))
                      .map(
                        (x) =>
                            AutoSuggestBoxItem<int>(value: x.$1, label: x.$2),
                      )
                      .toList();
                },
                searchForItems: (query) =>
                    _searchItems(query, SearchField.track, (x) async {
                      final files = await fetchMediaFileByIds(x, false);
                      if (!context.mounted) return <(int, String)>[];
                      return files.map((x) => (x.id, x.title)).toList();
                    }),
              ),
              SearchChipInputSection<SemanticTagSelection>(
                controller: _controller.semanticTagsController,
                title: S.of(context).semanticTags,
                getInitResult: () => _getSemanticTagSuggestions(context),
                searchForItems: (query) =>
                    _getSemanticTagSuggestions(context, query: query),
              ),
              NumberSection(
                controller: _controller.randomTrackController,
                title: S.of(context).randomTracks,
              ),
              DirectorySection(controller: _controller.directoryController),
              SliderSection(
                title: S.of(context).amount,
                controller: _controller.limitController,
              ),
              SelectInputSection(
                controller: _controller.modeController,
                title: S.of(context).mode,
                items: (context) => modeSelectItems(
                  context,
                  selectedValue: _controller.modeController.selectedValue,
                ),
                defaultValue: keepModeSelectValue,
              ),
              SelectInputSection(
                controller: _controller.recommendationController,
                title: S.of(context).recommendation,
                items: recommendSelectItems,
                defaultValue: '',
              ),
              SelectInputSection(
                controller: _controller.sortByController,
                title: S.of(context).sortBy,
                items: sortSelectItems,
                defaultValue: 'default',
              ),
              SelectButtonsSection(
                controller: _controller.sortOrderController,
                title: S.of(context).sortOrder,
                items: sortOrderItems,
                defaultValue: 'true',
                disabled:
                    _controller.sortByController.selectedValue == 'default',
              ),
              SelectButtonsSection(
                controller: _controller.likedController,
                title: S.of(context).liked,
                items: likedItems,
                defaultValue: 'false',
              ),
              ToneRangeSection(
                controller: _controller.toneRangeController,
                isMini: isMini,
              ),
            ],
          ),
        );
      },
    );
  }
}

Future<List<AutoSuggestBoxItem<int>>> getInitResult(
  CollectionType collectionType,
) async {
  final summary = await fetchCollectionSummary(collectionType);
  return summary
      .map((x) => AutoSuggestBoxItem<int>(value: x.$1, label: x.$2))
      .toList();
}

Future<List<AutoSuggestBoxItem<int>>> _searchItems<T>(
  String query,
  SearchField field,
  Future<List<(int, String)>> Function(List<int>) fetchByIds,
) async {
  final response = await searchFor(query, fields: [field]);
  final ids = switch (field) {
    SearchField.artist => response.artists,
    SearchField.album => response.albums,
    SearchField.playlist => response.playlists,
    SearchField.track => response.tracks,
    SearchField.genre => response.genres,
    SearchField.directory => response.directories,
    SearchField.mix => response.mixes,
  };

  final items = await fetchByIds(ids);
  return items
      .map((x) => AutoSuggestBoxItem<int>(value: x.$1, label: x.$2))
      .toList();
}
