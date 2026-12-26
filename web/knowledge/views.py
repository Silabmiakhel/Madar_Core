from uuid import UUID
from django.contrib import messages
from django.contrib.admin.views.decorators import staff_member_required
from django.core.exceptions import PermissionDenied
from django.http import HttpResponseBadRequest
from django.shortcuts import render, redirect
from django.views.decorators.http import require_http_methods
from django.views.decorators.csrf import csrf_protect
from .bridge import registry, upload, book_control, get_kb_embedding_settings, save_kb_embedding_settings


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
    return render(request,'knowledge/index.html',dict(section='knowledge',tab=tab,
                  books=books,registry_error=data.get('error')))
