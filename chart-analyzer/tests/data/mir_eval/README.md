Fixtures copied unchanged from mir_eval (https://github.com/mir-evaluation/mir_eval, MIT licence,
Copyright (c) 2014 Colin Raffel and others), `tests/data/beat/`: `ref*.txt`, `est*.txt` and the
expected scores `output*.json`. They are read by `tests/support/metrics.rs` (through `odd_meter` and `synthetic_genres`), which checks the Rust
port of the beat metrics against them.
