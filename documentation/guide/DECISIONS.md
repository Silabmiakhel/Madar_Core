# Approved decisions

Standalone Madar_Core; Rust computation; MySQL core and FAISS retained; Django management interface. Local CLI health bridge is initial implementation, not final inference architecture. Owner executes aggregate local acceptance tests; developer maintains implementation and records. documentation is sole root documentation directory. guide is mandatory living index.

CORE-USERS-008: retain built-in Django User model and admin; users app provides management navigation, no duplicate tables.

Diagnostic chat uses existing staff auth and local Rust-controlled Ollama adapter; no model download or external service automatically.

Use local GGUF and llama.cpp native runtime under Rust control; initial foreground launch, CPU baseline, no Ollama.

CORE-RULE-004: Django only UI and user management/authentication/authorization. Rust owns all operational state and computation, including conversations.

CORE-RULE-005: KB governance and scientific answer verification are highest architectural priority; Rust owns all operations.

CORE-RULE-006: single intelligence identity, MADAR Core; all former Deputy capabilities belong to Core.

CORE-RULE-007: permanent core duties 001–015; see documentation/rules/CORE-RULE-007.md.

CORE-ARCH-025: preserve all thirteen user-specified responsibility groups and human approval gates; historical ports are not deployment changes.
