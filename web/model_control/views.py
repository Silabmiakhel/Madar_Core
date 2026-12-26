from django.contrib.admin.views.decorators import staff_member_required
from django.shortcuts import render, redirect
from django.views.decorators.http import require_http_methods
from chat.bridge import list_models
from .bridge import control

@staff_member_required(login_url='login')
@require_http_methods(['GET','POST'])
def model_control(request):
    tab = 'settings' if request.GET.get('tab') == 'settings' else 'models'
    error = None
    if request.method == 'POST':
        action = request.POST.get('action')
        if action in ('load','unload','restart'):
            result = control(action, model=request.POST.get('model',''))
        elif action == 'settings':
            try:
                result = control(action, **{k:int(request.POST[k]) for k in ('threads','context','gpu')})
            except (ValueError, KeyError):
                result = {'error':'invalid_settings'}
        else:
            result = {'error':'invalid_action'}
        error = result.get('error')
        if not error:
            return redirect(request.path + '?tab=' + tab)
    state = control('status')
    return render(request, 'model_control/index.html', {'section':'models','tab':tab,'models':list_models() if tab == 'models' else [],'state':state,'error':error})
