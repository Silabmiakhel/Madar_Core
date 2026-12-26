from unittest.mock import patch

from django.contrib.auth import get_user_model
from django.test import TestCase
from django.urls import reverse
from django.utils.html import escape

from .operations import PAGES


class CoreOperationTests(TestCase):
    def setUp(self):
        self.operator = get_user_model().objects.create_user(
            'core_operator', is_staff=True, is_superuser=True)
        self.client.force_login(self.operator)

    @patch('config.operations.invoke', return_value={'protocol': 1, 'data': {}})
    def test_all_pages(self, invoke):
        for page, (title, _, _) in PAGES.items():
            with self.subTest(page=page):
                response = self.client.get(reverse('core-operations', args=[page]))
                self.assertContains(response, escape(title))
                self.assertContains(response, 'Core operations')

    @patch('config.operations.invoke')
    def test_staff_cannot_review(self, invoke):
        self.operator.is_superuser = False
        self.operator.save()
        url = reverse('core-operations', args=['answers'])
        self.assertEqual(self.client.get(url).status_code, 403)
        self.assertEqual(self.client.post(url, {'action': 'approve'}).status_code, 403)
        invoke.assert_not_called()

    @patch('config.operations.invoke', return_value={'protocol': 1, 'data': {}})
    def test_operator_id_and_review(self, invoke):
        url = reverse('core-operations', args=['experiments'])
        self.assertEqual(self.client.post(url, {'action': 'approve'}).status_code, 400)
        self.client.post(url, {'action': 'experiment', 'operator': '999',
                               'teacher_authorized': 'yes', 'entries': ['a', 'b']})
        payload = invoke.call_args_list[0].kwargs['payload']
        self.assertEqual(payload['operator'], self.operator.pk)
        self.assertEqual(payload['entries'], ['a', 'b'])
        self.assertTrue(payload['teacher_authorized'])
        self.assertNotIn('validation_approved', payload)
