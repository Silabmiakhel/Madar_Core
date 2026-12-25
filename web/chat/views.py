from django.contrib.admin.views.decorators import staff_member_required
from django.shortcuts import render, redirect
from django.views.decorators.http import require_http_methods
from .bridge import ask_core, list_models
from model_control.bridge import control

@staff_member_required
@require_http_methods(['GET', 'POST'])
def chat_page(request):
    history = request.session.get('diagnostic_chat', [])
    context = {'section': 'chat', 'runtime': control('status'), 'models': list_models(), 'history': history}
    if request.method == 'POST':
        if request.POST.get('action') == 'clear':
            request.session.pop('diagnostic_chat', None)
            return redirect('model-chat')
        message = request.POST.get('message', '').strip()
        context['message'] = message[:4000]
        if not message or len(message) > 4000:
            context['error'] = 'Enter a message of 1–4000 characters.'
        else:
            reply, error = ask_core(message)
            if error:
                context['error'] = error
            else:
                history = (history + [{'prompt': message, 'reply': reply[:32768]}])[-20:]
                request.session['diagnostic_chat'] = history
                context.update(history=history, message='')
    return render(request, 'chat/index.html', context)
