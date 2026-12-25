# CORE-VALIDATION-004

Purpose: prepare local acceptance of the Rust/Django bootstrap.

Changed files: web/config/core_status.py supports MADAR_CORE_EXECUTABLE for custom Cargo targets; .env.example documents it; web/config/tests.py adds four mocked bridge tests covering anonymous denial, missing executable, successful protocol and malformed protocol. No new dependencies. The executable override is trusted local configuration, not a request parameter.

Run from repository root after configuring .env: python web/manage.py check; python web/manage.py test config.tests; python web/manage.py migrate; cargo build --manifest-path model_core/Cargo.toml --release --bin core_control; cargo test --manifest-path model_core/Cargo.toml --release. For a custom target, use the same target for build and test and set MADAR_CORE_EXECUTABLE accordingly. Start Django locally and verify authenticated dashboard. No tests executed remotely. Full core module integration remains pending.

## Owner acceptance evidence
Django check: no issues. Four mocked tests passed in 0.009s. MySQL migrations succeeded after configuring the existing root account locally. Rust build and test blocked by missing real native OpenBLAS import library at model_core/native/openblas/lib/libopenblas.dll.a; faiss-sys build script exited 101. Rust tests did not run. No full acceptance yet.
