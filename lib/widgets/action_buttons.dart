import 'package:fluent_ui/fluent_ui.dart';

import '../widgets/library_task_button.dart';
import '../utils/l10n.dart';

class ActionButtons extends StatelessWidget {
  const ActionButtons({
    super.key,
    required this.reloadData,
    required this.hasRecommendation,
  });

  final VoidCallback reloadData;
  final bool hasRecommendation;

  @override
  Widget build(BuildContext context) {
    return Wrap(
      alignment: WrapAlignment.center,
      spacing: 12,
      runSpacing: 8,
      children: [
        ScanLibraryButton(
          title: S.of(context).scanLibrary,
          onFinished: reloadData,
        ),
        if (hasRecommendation)
          AnalyzeLibraryButton(
            title: S.of(context).analyzeTracks,
            onFinished: reloadData,
          ),
      ],
    );
  }
}
