from unittest.mock import patch
from django.contrib.auth import get_user_model
from django.test import TestCase
from django.urls import reverse

class ChatTests(TestCase):
    def test_anonymous_denied(self):
        self.assertEqual(self.client.get(reverse('model-chat')).status_code,302)

    @patch('chat.views.control',return_value={})
    @patch('chat.views.list_models',return_value=[])
    @patch('chat.views.conversation',return_value={'history':[]})
    def test_send_uses_authenticated_user(self, conversation, models, control):
        user=get_user_model().objects.create_user(username='staff',is_staff=True)
        self.client.force_login(user)
        response=self.client.post(reverse('model-chat'),{'message':'hello','user':999})
        self.assertEqual(response.status_code,302)
        conversation.assert_called_once_with(user.pk,'send','hello')

    @patch('chat.views.control',return_value={})
    @patch('chat.views.list_models',return_value=[])
    @patch('chat.views.conversation',return_value={'history':[]})
    def test_clear(self, conversation, models, control):
        user=get_user_model().objects.create_user(username='staff',is_staff=True)
        self.client.force_login(user)
        self.assertEqual(self.client.post(reverse('model-chat'),{'action':'clear'}).status_code,302)
        conversation.assert_called_once_with(user.pk,'clear')
