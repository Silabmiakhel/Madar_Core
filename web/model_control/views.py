from django.contrib.admin.views.decorators import staff_member_required
from django.shortcuts import render
from django.views.decorators.http import require_GET
from chat.bridge import list_models

@staff_member_required
@require_GET
def model_control(request):
    tab = 'settings' if request.GET.get('tab') == 'settings' else 'models'
    return render(request, 'model_control/index.html', {'section':'models','tab':tab,'models':list_models() if tab == 'models' else []})
