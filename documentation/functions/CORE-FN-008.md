# CORE-FN-008
Foreground single worker polls uploaded active TXT/DOCX rows, uses existing Pipeline::index_book with explicit local hash baseline. MySQL named lock limits cooperating workers. Interrupted rows marked failed, no automatic destructive retry. PDF deferred pending parser resource isolation. Lock does not protect unrelated writers or future retrieval processes.
