import os
from pathlib import Path
from uuid import UUID, uuid4
from django.conf import settings
from django.contrib import messages
from django.contrib.admin.views.decorators import staff_member_required
from django.core.exceptions import PermissionDenied
from django.http import HttpResponseBadRequest
from django.shortcuts import render, redirect
from django.views.decorators.http import require_http_methods
from django.views.decorators.csrf import csrf_protect
from .bridge import (registry, upload, book_control, get_kb_embedding_settings,
                     save_kb_embedding_settings, export_kb_backup, restore_kb_backup, bulk_enqueue)

# Logical KB backups live only in this directory. All backup paths are resolved
# and confined here so user input can never escape via path traversal.
BACKUP_DIR = settings.BASE_DIR.parent / 'backups' / 'kb'


def _resolve_backup(name: str):
    """Return an absolute Path inside BACKUP_DIR for a safe filename, else None.

    Rejects anything that is not a bare filename (no directory components), is not
    a ``.json`` file, or does not resolve to a real file within BACKUP_DIR."""
    safe = os.path.basename(name)
    if not name or safe != name or not safe.endswith('.json'):
        return None
    full = (BACKUP_DIR / safe).resolve()
    if str(full).startswith(str(BACKUP_DIR.resolve())) and full.is_file():
        return full
    return None


def _project_root():
    return settings.BASE_DIR.parent.resolve()


def _resolve_bulk_source(name: str):
    """Resolve the bulk-enqueue source directory against the project root.

    Strictly confined: the directory must resolve inside the project root, must
    not BE the root, must not contain a hidden or build-system component, and
    must exist as a directory. Returns the absolute resolved path, else None.
    """
    if not isinstance(name, str) or not name.strip():
        return None
    candidate = Path(name)
    if not candidate.is_absolute():
        candidate = _project_root() / candidate
    try:
        resolved = candidate.resolve()
    except OSError:
        return None
    root = _project_root()
    if resolved == root or root not in resolved.parents:
        return None
    parts = resolved.relative_to(root).parts
    if any(part.startswith('.') or part in ('vendor', 'node_modules', 'target')
           for part in parts):
        return None
    if not resolved.is_dir():
        return None
    return resolved


def _bulk_enqueue_message(result):
    scanned = result.get('scanned', 0)
    enqueued = result.get('enqueued', 0)
    duplicates = result.get('skipped_duplicate', 0)
    unsupported = result.get('skipped_unsupported', 0)
    limited = result.get('skipped_limit', 0)
    errors = result.get('errors')
    errors = len(errors) if isinstance(errors, list) else 0
    parts = [f'{scanned} files scanned', f'{enqueued} enqueued']
    if duplicates:
        parts.append(f'{duplicates} skipped as duplicates')
    if limited:
        parts.append(f'{limited} skipped (limit)')
    if unsupported:
        parts.append(f'{unsupported} unsupported')
    if errors:
        parts.append(f'{errors} errors')
    return 'Bulk enqueue finished: ' + ' · '.join(parts)


@csrf_protect
@require_http_methods(['GET','POST'])
def knowledge_base(request):
    if request.user.is_authenticated and not (request.user.is_active and request.user.is_staff):
        raise PermissionDenied
    if not request.user.is_authenticated:
        return staff_member_required(login_url='login')(lambda req: None)(request)
    tab = request.GET.get('tab', 'resources')
    if tab not in ('resources', 'vectors', 'core-settings'):
        tab = 'resources'
    if request.method == 'POST':
        action = request.POST.get('action','upload')
        if action == 'save_embedding_settings':
            if request.POST.get('confirm_stopped') != 'yes':
                messages.error(request, 'Explicit confirmation that all other core services are stopped is required.')
            else:
                payload = {key: request.POST.get(key, '').strip() for key in
                           ('embedding_model', 'embedding_model_id', 'embedding_version', 'embedding_model_path')}
                payload['embedding_model_path'] = payload['embedding_model_path'] or None
                result = save_kb_embedding_settings(payload, confirm_stopped=True)
                if result.get('status') == 'ok':
                    messages.success(request, 'Embedding settings saved. Reindex required: ' +
                                     ('Yes' if result.get('reindex_required') else 'No'))
                    if result.get('runtime_supported') is False:
                        messages.warning(request, 'External embedding runtime is not supported yet.')
                else:
                    messages.error(request, 'Embedding settings could not be saved. Check core availability and settings.')
            return redirect(request.path + '?tab=core-settings')
        if not request.user.is_superuser:
            raise PermissionDenied
        if action == 'upload':
            file = request.FILES.get('file')
            result = upload(file) if file else {'error': 'select_a_file'}
            success = 'Resource registered. The worker will index it automatically.'
        elif action in ('enable','disable','verify','delete'):
            try:
                key = str(UUID(request.POST.get('book','')))
            except ValueError:
                return HttpResponseBadRequest('Invalid book')
            if action == 'delete' and request.POST.get('confirm') != key:
                return HttpResponseBadRequest('Confirm the selected resource first.')
            result = book_control(action,key)
            success = {'enable':'Resource enabled.', 'disable':'Resource disabled.',
                       'delete':'Resource, original file and vectors deleted.',
                       'verify':'FAISS index and sidecars match the stored book vectors.'}[action]
        elif action == 'export_backup':
            BACKUP_DIR.mkdir(parents=True, exist_ok=True)
            fname = f'kb-{uuid4().hex}.json'
            result = export_kb_backup(str(BACKUP_DIR / fname))
            success = 'Knowledge backup written to ' + fname
        elif action == 'restore_backup':
            name = request.POST.get('backup_name', '')
            target = _resolve_backup(name)
            if target is None:
                return HttpResponseBadRequest('Invalid or missing backup file')
            result = restore_kb_backup(str(target))
            success = 'Knowledge backup restored; stale indexes cleared.'
        elif action == 'bulk_enqueue':
            name = request.POST.get('source_dir', '')
            limit_raw = request.POST.get('limit', '').strip()
            batch_raw = request.POST.get('batch_size', '').strip()
            source = _resolve_bulk_source(name)
            if source is None:
                return HttpResponseBadRequest('Invalid or missing source directory')
            limit = None
            if limit_raw:
                try:
                    limit = int(limit_raw)
                except ValueError:
                    return HttpResponseBadRequest('Invalid limit')
                if limit < 1:
                    return HttpResponseBadRequest('Invalid limit')
            batch_size = None
            if batch_raw:
                try:
                    batch_size = int(batch_raw)
                except ValueError:
                    return HttpResponseBadRequest('Invalid batch size')
                if not 1 <= batch_size <= 1000:
                    return HttpResponseBadRequest('Invalid batch size')
            result = bulk_enqueue(str(source), limit, batch_size)
            success = _bulk_enqueue_message(result)
        else:
            return HttpResponseBadRequest('Unsupported action')
        if result.get('status') in ('ok','uploaded'):
            messages.success(request,success)
        else:
            errors = {
                'book_busy': 'This resource is being processed. Refresh and try again.',
                'book_control_failed': 'The operation could not finish. Refresh the list and retry.',
            }
            error = result.get('error', 'Operation failed')
            messages.error(request, errors.get(error, error))
        return redirect(request.path + '?tab=' + tab)
    if tab == 'core-settings':
        data = get_kb_embedding_settings()
        return render(request, 'knowledge/index.html', dict(section='knowledge', tab=tab,
                      core_settings=data.get('settings', {}), core_status=data,
                      core_error=data.get('error')))
    data = registry()
    books = data.get('books',[])
    if tab == 'vectors':
        books = [dict(book, graph_nodes=book.get('graph_nodes', 0),
                      graph_edges=book.get('graph_edges', 0))
                 for book in books if book['status']=='indexed' and book['vectors']>0]
    kb_backups = []
    if BACKUP_DIR.is_dir():
        kb_backups = sorted(p.name for p in BACKUP_DIR.glob('*.json'))
    return render(request,'knowledge/index.html',dict(section='knowledge',tab=tab,
                  books=books,registry_error=data.get('error'),kb_backups=kb_backups))
