#!/usr/bin/env sh
# Run after Flutter builds the app and before signing Contents/Resources.
set -eu

: "${RUNE_MACOS_RESOURCES_DIR:?Set the app Resources directory}"
: "${LINDERA_BUILD_DICTIONARY_CACHE_DIR:?Set the Lindera build cache directory}"
case "$RUNE_MACOS_RESOURCES_DIR" in
    /*) ;;
    *) echo "RUNE_MACOS_RESOURCES_DIR must be absolute" >&2; exit 1 ;;
esac
case "$LINDERA_BUILD_DICTIONARY_CACHE_DIR" in
    /*) ;;
    *) echo "LINDERA_BUILD_DICTIONARY_CACHE_DIR must be absolute" >&2; exit 1 ;;
esac

# Lindera keys its cache by crate and dictionary format versions. Copy only the
# runtime files and license, not build_inputs.json or other cache metadata.
src=$LINDERA_BUILD_DICTIONARY_CACHE_DIR/7.4.3-fmt3/lindera-ipadic
dest=$RUNE_MACOS_RESOURCES_DIR/ipadic
set -- char_def.bin dict.trie dict.vals dict.valsidx dict.words dict.wordsidx \
    matrix.mtx metadata.json unk.bin NOTICE.txt
for file do
    if [ ! -s "$src/$file" ]; then
        echo "Missing or empty Lindera dictionary file: $src/$file" >&2
        exit 1
    fi
done

mkdir -p "$dest"
cd "$src"
cp "$@" "$dest/"
