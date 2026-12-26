from uuid import UUID
from django.contrib import messages
from django.contrib.admin.views.decorators import staff_member_required
from django.core.exceptions import PermissionDenied
from django.http import HttpResponseBadRequest
from django.shortcuts import render, redirect
from django.views.decorators.http import require_http_methods
from .bridge import registry, upload, book_control


@staff_member_required(login_url='login')
@require_http_methods(['GET','POST'])
def knowledge_base(request):
    tab = 'vectors' if request.GET.get('tab') == 'vectors' else 'resources'
    if request.method == 'POST':
        action = request.POST.get('action','upload')
        if not request.user.is_superuser:
            raise PermissionDenied
        if action == 'upload':
            file = request.FILES.get('file')
            result = upload(file) if file else {'error': 'select_a_file'}
            success = 'Resource registered. The worker will index it automatically.'
        elif action in ('enable','disable','verify'):
            try:
                key = str(UUID(request.POST.get('book','')))
            except ValueError:
                return HttpResponseBadRequest('Invalid book')
            result = book_control(action,key)
            success = {'enable':'Resource enabled.', 'disable':'Resource disabled.',
                       'verify':'FAISS index and sidecars match the stored book vectors.'}[action]
        else:
            return HttpResponseBadRequest('Unsupported action')
        if result.get('status') in ('ok','uploaded'):
            messages.success(request,success)
        else:
            messages.error(request,result.get('error','Operation failed'))
        return redirect(request.path + '?tab=' + tab)
    data = registry()
    books = data.get('books',[])
    if tab == 'vectors':
        books = [book for book in books if book['status']=='indexed' and book['vectors']>0]
    return render(request,'knowledge/index.html',dict(section='knowledge',tab=tab,
                  books=books,registry_error=data.get('error')))
