from django.contrib import admin
from django.urls import path
from django.views.generic import RedirectView

from .core_status import core_status
from .dashboard import core_dashboard
from users.views import user_management
from chat.views import chat_page
from knowledge.views import knowledge_base
from model_control.views import model_control

admin.site.site_header = 'MADAR Core Administration'
urlpatterns = [path('knowledge/', knowledge_base, name='knowledge-base'), path('models/', model_control, name='model-control'), path('chat/', chat_page, name='model-chat'), path('admin/chat/', RedirectView.as_view(pattern_name='model-chat', permanent=False)), path('admin/users/', user_management, name='user-management'), path('admin/core-status/', core_status, name='core-status'), path('admin/core/', core_dashboard, name='core-dashboard'), path('', RedirectView.as_view(url='/chat/', permanent=False)), path('admin/', admin.site.urls)]
