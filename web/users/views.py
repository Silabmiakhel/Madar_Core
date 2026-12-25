from django.contrib import admin
from django.contrib.admin.views.decorators import staff_member_required
from django.core.exceptions import PermissionDenied
from django.shortcuts import render
from django.views.decorators.http import require_GET


@staff_member_required
@require_GET
def user_management(request):
    user = request.user
    can_users = user.has_perm('auth.view_user') or user.has_perm('auth.change_user')
    can_groups = user.has_perm('auth.view_group') or user.has_perm('auth.change_group')
    if not (can_users or can_groups):
        raise PermissionDenied
    return render(request, 'users/management.html', {
        **admin.site.each_context(request),
        'title': 'User management',
        'can_users': can_users,
        'can_groups': can_groups,
    })
