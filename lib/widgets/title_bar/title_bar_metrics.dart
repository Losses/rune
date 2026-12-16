/// Height of the custom macOS title-bar row.
const double macOSTitleBarHeight = 40.0;

/// Height of the custom Windows (and Linux custom-frame) title-bar row.
const double windowsTitleBarHeight = 30.0;

/// Hit-test markers used by [ModalWindowDragLayer] to distinguish empty
/// dialog backdrop space from interactive dialog content inside
/// [ScrollableDialogFrame].
enum ModalDragHitRegion { backdrop, content }
