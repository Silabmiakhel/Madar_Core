# CORE-UI-003 — Initial management dashboard

Purpose: expose read-only core health in Django.

Changed files:
- web/config/templates/admin/core_dashboard.html: component status table and manual refresh; displays MySQL, FAISS and Rust bridge separately; unknown status on failures.
- web/config/dashboard.py: staff-only GET view using Django admin context.
- web/config/settings.py: register project template directory.
- web/config/urls.py: named status route, dashboard at /admin/core/, root redirect to dashboard.

No new dependencies. Existing local subprocess bridge retained. No automatic polling or state-changing controls. No inference, learning or resource settings implemented. Tests not executed; aggregate acceptance pending. Implementation commit 4bb377d.

Next: verify local build target and shared environment, add acceptance tests and run owner validation.
