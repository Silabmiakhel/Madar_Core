from django.contrib.admin.views.decorators import staff_member_required
from django.shortcuts import render, redirect
from django.contrib import messages
from django.views.decorators.http import require_http_methods
from .bridge import registry, upload

@staff_member_required
@require_GET
def knowledge_base(request):
    if request.method == 'POST':
        if not request.user.is_superuser:
            from django.core.exceptions import PermissionDenied
            raise PermissionDenied
        file = request.FILES.get('file')
        if file and upload(file):
            messages.success(request, 'Resource registered; indexing pending.')
        else:
            messages.error(request, 'Upload failed. Check registry and file format.')
        return redirect('knowledge-base')
    tab = 'vectors' if request.GET.get('tab') == 'vectors' else 'resources'
    data = registry()
    return render(request, 'knowledge/index.html', {'section':'knowledge','tab':tab,'books':data.get('books', []),'registry_error':data.get('error')})
