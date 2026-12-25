from unittest.mock import patch
from django.contrib.auth import get_user_model
from django.test import TestCase
from django.urls import reverse

class ChatTests(TestCase):
    def test_anonymous_denied(self):
        self.assertEqual(self.client.get(reverse('model-chat')).status_code, 302)

    @patch('chat.views.ask_core')
    def test_staff_chat(self, ask):
        self.client.force_login(get_user_model().objects.create_user(username='staff', is_staff=True))
        ask.return_value = ('reply', None)
        response = self.client.post(reverse('model-chat'), {'message':'hello'})
        self.assertContains(response, 'reply')
        ask.assert_called_once_with('hello')

    @patch('chat.views.ask_core')
    def test_invalid_input(self, ask):
        self.client.force_login(get_user_model().objects.create_user(username='staff', is_staff=True))
        self.assertContains(self.client.post(reverse('model-chat'), {'message':' '}), 'Enter a message')
        ask.assert_not_called()

    @patch('chat.views.list_models', return_value=[])
    def test_new_chat_clears_history(self, models):
        self.client.force_login(get_user_model().objects.create_user(username='staff', is_staff=True))
        session = self.client.session
        session['diagnostic_chat'] = [{'prompt':'old','reply':'old reply'}]
        session.save()
        self.assertRedirects(self.client.post(reverse('model-chat'), {'action':'clear'}), reverse('model-chat'))
        self.assertNotIn('diagnostic_chat', self.client.session)
