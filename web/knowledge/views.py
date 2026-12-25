from django.contrib.admin.views.decorators import staff_member_required
from django.shortcuts import render
from django.views.decorators.http import require_GET
from .bridge import registry

@staff_member_required
@require_GET
def knowledge_base(request):
    tab = 'vectors' if request.GET.get('tab') == 'vectors' else 'resources'
    data = registry()
    return render(request, 'knowledge/index.html', {'section':'knowledge','tab':tab,'books':data.get('books', []),'registry_error':data.get('error')})
