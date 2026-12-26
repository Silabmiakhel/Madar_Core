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
