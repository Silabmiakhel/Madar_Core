# CORE-SETUP-002

## Changes
- mysql.rs: default database changed from madar to core; no database migration performed.
- .gitignore: exclude virtual environments, secrets, Python cache and Rust targets.
- requirements.txt and .env.example: Django 5.2, mysqlclient, dotenv, httpx and shared settings template.
- web/manage.py and web/config: Django admin bootstrap with MySQL and required secret key.
- model_core/src/bin/core_control.rs: read-only MySQL SELECT 1 and FAISS add/search health command.
- web/config/core_status.py and urls.py: staff-only status endpoint, fixed subprocess arguments and timeout.

## Decisions and limits
MySQL and FAISS retained. Rust owns computation; Django owns management. Local CLI is the initial bridge, not a persistent inference service. Custom Cargo target paths may need configuration. No credentials committed. No tests run; full acceptance pending. Last setup commit 2c27047.

Architecture: docs/architecture/CORE-SETUP-002.md.
