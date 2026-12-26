from django.contrib.admin.views.decorators import staff_member_required
from django.shortcuts import render, redirect
from django.views.decorators.http import require_http_methods
from .bridge import conversation, list_models
from model_control.bridge import control

@staff_member_required(login_url='login')
@require_http_methods(['GET', 'POST'])
def chat_page(request):
    user = request.user.pk
    context = {'section':'chat','runtime':control('status'),'models':list_models()}
    if request.method == 'POST':
        if request.POST.get('action') == 'clear':
            result = conversation(user,'clear')
        else:
            message = request.POST.get('message','').strip()
            context['message'] = message[:4000]
            if not message or len(message)>4000:
                result = {'error':'Enter a message of 1–4000 characters.'}
            else:
                result = conversation(user,'grounded' if request.POST.get('knowledge') else 'send',message)
        if not result.get('error'):
            return redirect('model-chat')
        context['error'] = result['error']
    result = conversation(user,'history')
    context['history'] = result.get('history',[])
    if result.get('error'):
        context.setdefault('error',result['error'])
    return render(request,'chat/index.html',context)
