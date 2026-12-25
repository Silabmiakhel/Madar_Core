from unittest.mock import patch
from django.contrib.auth import get_user_model
from django.test import TestCase
from django.urls import reverse

class WorkspaceTests(TestCase):
    def test_requires_staff(self):
        for name in ('knowledge-base','model-control'):
            self.assertEqual(self.client.get(reverse(name)).status_code,302)

    @patch('model_control.views.list_models', return_value=[{'name':'test.gguf','bytes':100}])
    def test_tabs(self, models):
        self.client.force_login(get_user_model().objects.create_user(username='staff',is_staff=True))
        self.assertContains(self.client.get(reverse('model-control')), 'test.gguf')
        self.assertContains(self.client.get(reverse('model-control')+'?tab=settings'), 'Context size')
        self.assertContains(self.client.get(reverse('knowledge-base')), 'Upload documents')
        self.assertContains(self.client.get(reverse('knowledge-base')+'?tab=vectors'), 'Vectorized Books')
