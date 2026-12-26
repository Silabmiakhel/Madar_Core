from django.contrib import admin
from django.contrib.auth.views import LoginView, LogoutView
from django.contrib.admin.forms import AdminAuthenticationForm
from django.urls import path
from django.views.generic import RedirectView

from .core_status import core_status
from .operations import operations
from .dashboard import core_dashboard, home
from users.views import user_management
from chat.views import chat_page
from knowledge.views import knowledge_base
from model_control.views import model_control

admin.site.site_header = 'MADAR Core Administration'
urlpatterns = [
    path('login/', LoginView.as_view(template_name='login.html', authentication_form=AdminAuthenticationForm), name='login'),
    path('logout/', LogoutView.as_view(next_page='login'), name='logout'),
    path('knowledge/', knowledge_base, name='knowledge-base'),
    path('models/', model_control, name='model-control'),
    path('core/<slug:page>/', operations, name='core-operations'),
    path('chat/', chat_page, name='model-chat'),
    path('admin/chat/', RedirectView.as_view(pattern_name='model-chat', permanent=False)),
    path('admin/users/', user_management, name='user-management'),
    path('admin/core-status/', core_status, name='core-status'),
    path('admin/core/', core_dashboard, name='core-dashboard'),
    path('', home, name='home'),
    path('admin/', admin.site.urls)]
