# CORE-FN-006 — Model settings

Source: model_core/src/model_settings.rs. Versioned JSON, validated bounds, missing file defaults, invalid file fails closed, temporary file sync and rename before publishing in-memory values. Single supervisor writer. No secrets stored. Tests cover validation and overwrite roundtrip. Reference: https://doc.rust-lang.org/std/fs/fn.rename.html
