# Relationships

Browser -> Django authenticated dashboard -> fixed local subprocess core_control health -> MySQL SELECT 1 and FAISS in-memory probe. Django also uses MySQL core for its own tables. Rust FAISS -> faiss-sys -> native OpenBLAS and GNU C++ runtime. Pipeline source references MySQL, FAISS, document, chunking and embedding; active compilation and integration require verification. No persistent inference service established.

OpenBLAS discovery: MADAR_OPENBLAS_ROOT override, valid vendored directory, then C:\msys64\mingw64. GNU runtime PATH must be consistent; rebuild validation pending.

Dashboard -> users management -> Django auth User/Group/Permission -> existing MySQL auth tables.

Local Django static serving: django.contrib.staticfiles with opt-in DJANGO_DEBUG=true and loopback runserver. Production debug remains false.

Staff web chat -> Django bridge -> core_control chat stdin -> Rust chat -> loopback Ollama API. No KB grounding yet.

CORE-GGUF-013 supersedes Ollama: Rust launches llama-server on loopback 18081; Rust chat uses /v1/chat/completions; web lists Rust inventory.

Standalone chat uses Django staff auth, CSRF, session display history (20 turns) and existing Rust bridge; no external UI dependencies.

Workspace shares staff auth and local CSS. Model Control reads Rust inventory; Knowledge Base is UI scaffold only.

Django -> core_control model-control -> authenticated loopback TCP 18082 -> Rust-owned llama-server child on 18081 with API key. Chat checks supervisor readiness before inference.

CORE-MODEL-017 uses std filesystem and existing sysinfo 0.33; state/ ignored. References https://docs.rs/sysinfo/0.33/sysinfo/struct.System.html and https://doc.rust-lang.org/std/fs/fn.rename.html.

Conversation CLI uses existing mysql crate and authenticated Django user ID; local OS trust boundary. Rust owns history table.
