from django.contrib import admin
from django.urls import path
from django.views.generic import RedirectView

from .core_status import core_status
from .dashboard import core_dashboard
from users.views import user_management

admin.site.site_header = 'MADAR Core Administration'
urlpatterns = [path('admin/users/', user_management, name='user-management'), path('admin/core-status/', core_status, name='core-status'), path('admin/core/', core_dashboard, name='core-dashboard'), path('', RedirectView.as_view(url='/admin/core/', permanent=False)), path('admin/', admin.site.urls)]
