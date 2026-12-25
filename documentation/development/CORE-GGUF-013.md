# CORE-GGUF-013

Replaced Ollama transport with llama.cpp loopback OpenAI-compatible chat endpoint. Added Rust inventory and foreground runtime launch, filename allowlist, ignored local weights and runtime binaries, web inventory. CPU baseline context 2048, one slot, port 18081. Model selection via CLI; web selection, settings, lifecycle supervision and history pending. No runtime binary downloaded, no compile or inference verified. Reference: https://github.com/ggml-org/llama.cpp/tree/master/tools/server

Owner execution confirms release build and inventory, successful model load and listening on loopback 18081. No inference result yet. Runtime warns about no API key/permissive CORS and overrides token type for token 128247. Local Cargo.lock updated during build.
