from unittest.mock import patch
from uuid import uuid4
from django.contrib.auth import get_user_model
from django.core.files.uploadedfile import SimpleUploadedFile
from django.test import TestCase
from django.urls import reverse


class KnowledgeTests(TestCase):
    def setUp(self):
        self.user = get_user_model().objects.create_user('operator', is_staff=True, is_superuser=True)
        self.client.force_login(self.user)
        self.url = reverse('knowledge-base')

    @patch('knowledge.views.upload',return_value={'status':'uploaded'})
    def test_upload(self, register):
        result = self.client.post(self.url, {'file': SimpleUploadedFile('book.txt',b'book')})
        self.assertRedirects(result,self.url+'?tab=resources',fetch_redirect_response=False)
        self.assertEqual(register.call_count,1)

    @patch('knowledge.views.book_control',return_value={'status':'ok'})
    def test_controls(self, command):
        book = str(uuid4())
        for action in ('enable','disable','verify'):
            response = self.client.post(self.url+'?tab=vectors',{'action':action,'book':book})
            command.assert_called_with(action,book)
            self.assertRedirects(response,self.url+'?tab=vectors',fetch_redirect_response=False)
        self.assertEqual(self.client.post(self.url,{'action':'disable','book':'bad'}).status_code,400)
        self.user.is_superuser=False
        self.user.save()
        self.assertEqual(self.client.post(self.url,{'action':'disable','book':book}).status_code,403)
        self.assertEqual(command.call_count,3)

    @patch('knowledge.views.book_control', return_value={'status':'ok'})
    def test_delete_requires_confirmation_and_superuser(self, command):
        book = str(uuid4())
        data = {'action': 'delete', 'book': book}
        self.assertEqual(self.client.post(self.url, data).status_code, 400)
        self.assertEqual(self.client.post(self.url, {**data, 'confirm': str(uuid4())}).status_code, 400)
        data['confirm'] = book
        self.user.is_superuser = False
        self.user.save()
        self.assertEqual(self.client.post(self.url, data).status_code, 403)
        command.assert_not_called()
        self.user.is_superuser = True
        self.user.save()
        self.assertEqual(self.client.post(self.url, data).status_code, 302)
        command.assert_called_once_with('delete', book)

    @patch('knowledge.views.registry',return_value={'books':[
        dict(title='Ready book',status='indexed',vectors=1),dict(title='Waiting book',status='uploaded',vectors=0)]})
    def test_vectors(self, registry):
        response=self.client.get(self.url+'?tab=vectors')
        self.assertContains(response,'Ready book')
        self.assertNotContains(response,'Waiting book')
        self.assertContains(response,'Verify index')

    @patch('knowledge.bridge.registry',return_value={'books':[]})
    @patch('chat.bridge.list_models',return_value=[])
    @patch('model_control.bridge.control',return_value={'state':'stopped'})
    def test_home(self,*args):
        response=self.client.get('/')
        for section in ('model-chat','knowledge-base','model-control'):
            self.assertContains(response,reverse(section))
        self.client.logout()
        self.assertRedirects(self.client.get('/'),'/login/?next=/')
