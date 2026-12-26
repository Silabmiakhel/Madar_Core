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

    @patch('chat.views.control', return_value={'state': 'stopped', 'model': None})
    @patch('chat.views.list_models', return_value=[{'name': 'a.gguf', 'bytes': 100}])
    @patch('chat.views.conversation', return_value={'history': []})
    def test_chat_controls_are_inside_main(self, conversation, models, control):
        self.client.force_login(get_user_model().objects.create_user(username='staff', is_staff=True))
        response = self.client.get(reverse('model-chat'))
        html = response.content.decode()
        sidebar, main = html.split('</aside>', 1)
        self.assertNotIn('New chat', sidebar)
        self.assertNotIn('a.gguf', sidebar)
        self.assertIn('New chat', main.split('</header>', 1)[0])
        self.assertIn('name="model"', main.split('id="composer"', 1)[1])
        self.assertContains(response, 'a.gguf')

    @patch('chat.views.control', side_effect=[{'state': 'stopped', 'model': None},
                                              {'state': 'starting', 'model': 'a.gguf'}])
    @patch('chat.views.list_models', return_value=[{'name': 'a.gguf', 'bytes': 100}])
    @patch('chat.views.conversation', return_value={'history': []})
    def test_load_from_chat_preserves_draft(self, conversation, models, control):
        user = get_user_model().objects.create_user(username='staff', is_staff=True)
        self.client.force_login(user)
        response = self.client.post(reverse('model-chat'), {'action': 'select_model',
            'model': 'a.gguf', 'message': 'draft', 'knowledge': 'on'})
        self.assertContains(response, 'draft')
        self.assertContains(response, 'Starting a.gguf')
        self.assertContains(response, 'value="a.gguf" selected')
        control.assert_any_call('load', model='a.gguf')
        conversation.assert_called_once_with(user.pk, 'history')

    @patch('chat.views.control', side_effect=[{'state': 'ready', 'model': 'a.gguf'},
        {'state': 'stopped', 'model': None}, {'state': 'starting', 'model': 'b.gguf'}])
    @patch('chat.views.list_models', return_value=[{'name': 'a.gguf'}, {'name': 'b.gguf'}])
    @patch('chat.views.conversation', return_value={'history': []})
    def test_switch_shared_model(self, conversation, models, control):
        from unittest.mock import call
        user = get_user_model().objects.create_user(username='staff', is_staff=True)
        self.client.force_login(user)
        response = self.client.post(reverse('model-chat'), {'action': 'select_model', 'model': 'b.gguf'})
        self.assertEqual(response.status_code, 200)
        self.assertEqual(control.call_args_list, [call('status'), call('unload', model='a.gguf'), call('load', model='b.gguf')])
        conversation.assert_called_once_with(user.pk, 'history')

    @patch('chat.views.control', return_value={'state': 'ready', 'model': 'a.gguf'})
    @patch('chat.views.list_models', return_value=[{'name': 'a.gguf'}, {'name': 'b.gguf'}])
    @patch('chat.views.conversation', return_value={'history': []})
    def test_send_rejects_unloaded_selection(self, conversation, models, control):
        user = get_user_model().objects.create_user(username='staff', is_staff=True)
        self.client.force_login(user)
        response = self.client.post(reverse('model-chat'), {'model': 'b.gguf', 'message': 'hello'})
        self.assertContains(response, 'Load the selected model')
        conversation.assert_called_once_with(user.pk, 'history')

    @patch('chat.views.control', return_value={'state': 'ready', 'model': 'a.gguf'})
    @patch('chat.views.list_models', return_value=[{'name': 'a.gguf'}])
    @patch('chat.views.conversation', return_value={'history': []})
    def test_unlisted_model_cannot_be_loaded(self, conversation, models, control):
        user = get_user_model().objects.create_user(username='staff', is_staff=True)
        self.client.force_login(user)
        response = self.client.post(reverse('model-chat'), {'action': 'select_model', 'model': '../unknown.gguf'})
        self.assertContains(response, 'Select a local model.')
        self.assertTrue(all(c.args == ('status',) for c in control.call_args_list))
        conversation.assert_called_once_with(user.pk, 'history')
