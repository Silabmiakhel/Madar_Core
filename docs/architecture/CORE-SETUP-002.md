# CORE-SETUP-002 — Local management bootstrap

MySQL (database core) and FAISS are retained. Rust owns computation; Django owns authenticated management. CORE-FN-001 is a read-only CLI health probe and CORE-FN-002 invokes it using a fixed executable and arguments, no shell, and a five-second timeout. This is an initial local IPC choice, not a persistent inference runtime. No network listener is introduced.

Build from model_core with cargo build --release --bin core_control (default target). If a custom target is required, the executable path must be adjusted before acceptance. Configure .env locally from .env.example with a real database account and generated Django secret. Django loads these values and passes the environment to its child process. Never commit credentials.

Acceptance: Django check and migrations, admin login, authenticated GET /admin/core-status/, MySQL SELECT 1 and FAISS add/search probe, full Rust tests. The endpoint does not establish readiness of the reasoning or learning modules. No tests have yet been executed against this implementation.

References: https://doc.rust-lang.org/cargo/reference/cargo-targets.html ; https://docs.python.org/3/library/subprocess.html ; https://docs.djangoproject.com/en/5.2/topics/auth/default/ ; https://docs.rs/mysql/28/mysql/struct.OptsBuilder.html
