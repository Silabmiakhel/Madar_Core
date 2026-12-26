from django.contrib import admin
from django.contrib.admin.views.decorators import staff_member_required
from django.shortcuts import render
from django.views.decorators.http import require_GET

@staff_member_required
@require_GET
def core_dashboard(request):
    return render(request, 'admin/core_dashboard.html', {**admin.site.each_context(request), 'title': 'Core status'})


@staff_member_required(login_url='login')
@require_GET
def home(request):
    from model_control.bridge import control
    from chat.bridge import list_models
    from knowledge.bridge import registry
    data = registry()
    books = data.get('books', [])
    return render(request, 'home.html', {
        'section': 'home', 'runtime': control('status'),
        'model_count': len(list_models()), 'book_count': len(books),
        'indexed': sum(b['status']=='indexed' and b['vectors']>0 for b in books),
        'registry_error': data.get('error'),
    })
