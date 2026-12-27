from pathlib import Path
from config.bridge import invoke


def registry():
    data = invoke('kb-list')
    if 'error' in data or isinstance(data.get('books'), list):
        return data
    return {'error': 'invalid_book_list'}


def upload(file):
    name = Path(file.name)
    ext = name.suffix.lower().lstrip('.')
    if ext not in ('pdf','docx','txt') or not 0 < file.size <= 10*1024*1024:
        return {'error': 'invalid_format_or_size'}
    return invoke('kb-upload', name.stem, ext, payload=file.read(10*1024*1024+1), timeout=60)


def book_control(action, book_id):
    return invoke('kb-control', action, book_id, timeout=90)


def get_kb_embedding_settings():
    """Read current Rust-owned settings; callers must enforce staff access."""
    data = invoke('kb-settings', 'get')
    if 'error' in data:
        return data
    if (data.get('status') == 'ok' and isinstance(data.get('settings'), dict)
            and isinstance(data.get('reindex_required'), bool)):
        return data
    return {'error': 'invalid_kb_settings_response'}


def export_kb_backup(file_path):
    """Write a logical KB backup (vectors + graphs) to the given absolute path."""
    return invoke('kb-backup-export', file_path, timeout=120)


def restore_kb_backup(file_path):
    """Restore a logical KB backup; caller must enforce superuser + CSRF.

    The path must already be validated against the backups directory (see
    views.py) before reaching core_control, which requires --confirm."""
    return invoke('kb-backup-restore', file_path, '--confirm', timeout=120)


def bulk_enqueue(source_dir, limit=None, batch_size=None):
    """Synchronous bulk enqueue of a directory of books.

    Callers must enforce superuser, CSRF and strict path containment first.
    `source_dir` must already be an absolute path validated against the project
    root; `limit` caps the number of books enqueued in the run (None = unlimited).
    The subprocess is synchronous: a large directory scan may take a long time.
    """
    args = ['kb-bulk-enqueue', source_dir]
    if limit is not None:
        args.extend(['--limit', str(limit)])
    if batch_size is not None:
        args.extend(['--batch-size', str(batch_size)])
    return invoke(*args, timeout=900)


def save_kb_embedding_settings(payload, confirm_stopped=False):
    """Offline save only. Caller must enforce staff, CSRF and actual service stop."""
    if confirm_stopped is not True:
        return {'error': 'stop_confirmation_required'}
    keys = {'embedding_model', 'embedding_model_id', 'embedding_version', 'embedding_model_path'}
    if not isinstance(payload, dict) or set(payload) != keys:
        return {'error': 'invalid_kb_settings'}
    if any(not isinstance(payload[key], str) for key in keys - {'embedding_model_path'}):
        return {'error': 'invalid_kb_settings'}
    if payload['embedding_model_path'] is not None and not isinstance(payload['embedding_model_path'], str):
        return {'error': 'invalid_kb_settings'}
    data = invoke('kb-settings', 'save', '--confirm-stopped', payload=payload, timeout=60)
    if 'error' in data:
        return data
    if data.get('status') == 'ok' and isinstance(data.get('reindex_required'), bool):
        return data
    return {'error': 'invalid_kb_settings_response'}
