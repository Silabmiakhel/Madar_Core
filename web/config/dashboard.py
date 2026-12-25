from django.contrib import admin
from django.contrib.admin.views.decorators import staff_member_required
from django.shortcuts import render
from django.views.decorators.http import require_GET

@staff_member_required
@require_GET
def core_dashboard(request):
    return render(request, 'admin/core_dashboard.html', {**admin.site.each_context(request), 'title': 'Core status'})
