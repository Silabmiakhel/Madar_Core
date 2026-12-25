from django.contrib.auth import get_user_model
from django.contrib.auth.models import Permission
from django.test import TestCase
from django.urls import reverse


class UserManagementTests(TestCase):
    def test_anonymous_redirect(self):
        self.assertEqual(self.client.get(reverse('user-management')).status_code, 302)

    def test_staff_without_permission_denied(self):
        user = get_user_model().objects.create_user(username='staff', is_staff=True)
        self.client.force_login(user)
        self.assertEqual(self.client.get(reverse('user-management')).status_code, 403)

    def test_user_view_permission(self):
        user = get_user_model().objects.create_user(username='reader', is_staff=True)
        user.user_permissions.add(Permission.objects.get(content_type__app_label='auth', codename='view_user'))
        self.client.force_login(user)
        response = self.client.get(reverse('user-management'))
        self.assertContains(response, reverse('admin:auth_user_changelist'))
        self.assertFalse(response.context['can_groups'])

    def test_superuser(self):
        user = get_user_model().objects.create_superuser(username='root', password='test-only-password')
        self.client.force_login(user)
        response = self.client.get(reverse('user-management'))
        self.assertContains(response, reverse('admin:auth_group_changelist'))
