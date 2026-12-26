# MADAR Core

Run Start_Core.bat on Windows with MySQL running. Open http://127.0.0.1:8030/ and sign in with an existing active staff account. Stop with Stop_Core.bat or Ctrl+C. This launcher is for local development only.

- Home links to Chat, Knowledge and Model Control outside Django admin.
- In Model Control load a model before chatting. The settings tab controls threads, context and GPU layers.
- In Knowledge upload TXT, DOCX or text-based PDF as a superuser. Check the vectors tab after processing to verify or disable a book. Scans require external OCR.
- Chat always searches enabled indexed books and requires source references. Local hash retrieval can miss paraphrases. Check answers against the cited passages.

## Setup

Use the project venv, local .env with MySQL settings and a private MADAR_CONTROL_TOKEN, local models and the configured llama.cpp runtime. Keep credentials out of Git. For the MinGW build add C:\msys64\mingw64\bin to PATH and set CMAKE_GENERATOR to MinGW Makefiles, CC to gcc and CXX to g++.

From model_core run `cargo build --release --locked --bin core_control -j 3`. From the repository root initialize a new database in PowerShell after checking the configured target.

```powershell
.\venv\Scripts\python.exe web\manage.py migrate
.\venv\Scripts\python.exe web\manage.py shell -c "from config.bridge import invoke; print(invoke('kb-init','--confirm'))"
.\venv\Scripts\python.exe web\manage.py check
```

Run database integration tests only against a disposable MySQL database.
