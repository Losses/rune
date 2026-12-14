# Sourced by the macOS build scripts. Fetches the pinned TagLib and utfcpp
# sources before `flutter build` so the cargokit Xcode script phase never
# needs network access for CMake FetchContent.
# Keep the revisions in sync with metadata/native/CMakeLists.txt.

rune_native_deps_dir="$PWD/build/native-deps"

rune_fetch_pinned_source() {
  rune_source_url="$1"
  rune_source_revision="$2"
  rune_source_dest="$rune_native_deps_dir/$3"
  if [ ! -d "$rune_source_dest/.git" ]; then
    git init --quiet "$rune_source_dest"
  fi
  if [ "$(git -C "$rune_source_dest" rev-parse HEAD 2>/dev/null)" != "$rune_source_revision" ]; then
    git -C "$rune_source_dest" fetch --quiet --depth 1 "$rune_source_url" "$rune_source_revision"
    git -C "$rune_source_dest" checkout --quiet --detach FETCH_HEAD
  fi
}

rune_fetch_pinned_source https://github.com/Losses/utfcpp.git 161c216be03e671dbc0ee8cace084d3d82b18932 utfcpp
rune_fetch_pinned_source https://github.com/Losses/taglib.git 7333be146c0a412d345f7e73554e383ebb8d6fc3 taglib

export FETCHCONTENT_SOURCE_DIR_UTFCPP="$rune_native_deps_dir/utfcpp"
export FETCHCONTENT_SOURCE_DIR_TAGLIB="$rune_native_deps_dir/taglib"