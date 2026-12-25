# CORE-STATIC-011

Owner screenshot shows admin without CSS. Existing DEBUG=False prevents normal development static serving. Added explicit DJANGO_DEBUG environment setting, default false, documented in .env.example. Local loopback runserver with opt-in debug enables Django staticfiles development serving. No production debug enablement or Rust changes. Browser verification pending. Guide updated. Reference: https://docs.djangoproject.com/en/5.2/howto/static-files/

Owner screenshot confirms styled admin, MySQL Available, FAISS Available and Rust bridge Responding. Health probes verified; full ingestion/inference not yet verified.
