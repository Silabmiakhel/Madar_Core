from unittest.mock import patch, Mock
from django.test import SimpleTestCase, RequestFactory
from django.contrib.auth.models import AnonymousUser
from .core_status import core_status

class CoreStatusTests(SimpleTestCase):
    def setUp(self):
        self.request = RequestFactory().get('/admin/core-status/')
        self.request.user = Mock(is_active=True, is_staff=True)

    def test_anonymous_denied(self):
        self.request.user = AnonymousUser()
        self.assertEqual(core_status(self.request).status_code, 302)

    @patch('config.core_status.Path.is_file', return_value=False)
    def test_missing_binary(self, _):
        self.assertEqual(core_status(self.request).status_code, 503)

    @patch('config.core_status.subprocess.run')
    @patch('config.core_status.Path.is_file', return_value=True)
    def test_valid_health(self, _, run):
        run.return_value.stdout = '{"protocol":1,"mysql":true,"faiss":true}'
        self.assertEqual(core_status(self.request).status_code, 200)
        self.assertFalse(run.call_args.kwargs['shell'])

    @patch('config.core_status.subprocess.run')
    @patch('config.core_status.Path.is_file', return_value=True)
    def test_invalid_health(self, _, run):
        run.return_value.stdout = '{"protocol":1,"mysql":"true","faiss":true}'
        self.assertEqual(core_status(self.request).status_code, 503)
