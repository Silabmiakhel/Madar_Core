from django.contrib import admin
from django.urls import path
from django.views.generic import RedirectView

from .core_status import core_status

admin.site.site_header = 'MADAR Core Administration'
urlpatterns = [path('admin/core-status/', core_status), path('', RedirectView.as_view(url='/admin/', permanent=False)), path('admin/', admin.site.urls)]
