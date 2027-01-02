#![cfg(not(feature = "embed-ipadic"))]

use std::env;
use std::path::PathBuf;

use name_reading::{
    DictionarySource, Evidence, active_dictionary_source, read_name, set_external_dictionary_dir,
};

#[test]
fn external_ipadic_archive_hot_loads_without_embed_feature() {
    let Ok(raw_dir) = env::var("RUNE_TEST_EXTERNAL_IPADIC_DIR") else {
        eprintln!("Skipping external IPADIC E2E test: set RUNE_TEST_EXTERNAL_IPADIC_DIR");
        return;
    };
    let dir = PathBuf::from(raw_dir);
    assert!(
        dir.is_dir(),
        "RUNE_TEST_EXTERNAL_IPADIC_DIR must be a directory: {}",
        dir.display()
    );

    set_external_dictionary_dir(Some(dir.clone()));
    assert_eq!(
        active_dictionary_source(),
        Some(DictionarySource::External(dir))
    );
    assert_eq!(
        read_name("宇多田ヒカル", &Evidence::default()).sort_key,
        "utada hikaru"
    );
    assert_eq!(
        read_name("東京事変", &Evidence::default()).sort_key,
        "toukyou jihen"
    );
    set_external_dictionary_dir(None);
}
