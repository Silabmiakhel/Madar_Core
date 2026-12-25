from django.contrib import admin
from django.contrib.admin.views.decorators import staff_member_required
from django.shortcuts import render
from django.views.decorators.http import require_http_methods
from .bridge import ask_core, list_models

@staff_member_required
@require_http_methods(['GET', 'POST'])
def chat_page(request):
    context = {**admin.site.each_context(request), 'title': 'Model chat', 'models': list_models()}
    if request.method == 'POST':
        message = request.POST.get('message', '').strip()
        context['message'] = message[:4000]
        if not message or len(message) > 4000:
            context['error'] = 'Enter a message of 1–4000 characters.'
        else:
            context['reply'], context['error'] = ask_core(message)
    return render(request, 'chat/index.html', context)
