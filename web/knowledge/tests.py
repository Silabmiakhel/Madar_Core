import re
from pathlib import Path
from tempfile import TemporaryDirectory
from unittest.mock import patch
from uuid import uuid4
from django.contrib.auth import get_user_model
from django.core.files.uploadedfile import SimpleUploadedFile
from django.test import Client, TestCase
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
        dict(title='Ready book',status='indexed',vectors=1,graph_nodes=165,graph_edges=420),
        dict(title='Legacy book',status='indexed',vectors=1),
        dict(title='Waiting book',status='uploaded',vectors=0,graph_nodes=999,graph_edges=999)]})
    def test_vectors(self, registry):
        response=self.client.get(self.url+'?tab=vectors')
        self.assertContains(response,'Ready book')
        self.assertContains(response,'Graph (Nodes / Edges)')
        self.assertContains(response,'165 nodes / 420 edges')
        self.assertContains(response,'0 nodes / 0 edges')
        self.assertNotContains(response,'999 nodes / 999 edges')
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


class CoreSettingsTests(TestCase):
    def setUp(self):
        self.user = get_user_model().objects.create_user('settings_operator', is_staff=True)
        self.client.force_login(self.user)
        self.url = reverse('knowledge-base') + '?tab=core-settings'
        self.payload = dict(embedding_model='local-hash-embed',
                            embedding_model_id='local-blake2b-128',
                            embedding_version='1.0', embedding_model_path='')
        self.status = dict(protocol=1, status='ok', settings=self.payload,
                           reindex_required=True, runtime_supported=True)

    @patch('knowledge.views.get_kb_embedding_settings')
    def test_display(self, get):
        get.return_value = self.status
        response = self.client.get(self.url)
        self.assertContains(response, 'Core Settings')
        self.assertContains(response, 'local-blake2b-128')
        self.assertContains(response, 'Reindex required')
        self.assertContains(response, 'Runtime supported')
        self.assertContains(response, 'confirm_stopped')

    @patch('knowledge.views.save_kb_embedding_settings')
    @patch('knowledge.views.get_kb_embedding_settings')
    def test_nonstaff_forbidden(self, get, save):
        self.user.is_staff = False
        self.user.save()
        self.assertEqual(self.client.get(self.url).status_code, 403)
        self.assertEqual(self.client.post(self.url, {'action': 'save_embedding_settings',
                                                    'confirm_stopped': 'yes', **self.payload}).status_code, 403)
        get.assert_not_called()
        save.assert_not_called()

    @patch('knowledge.views.save_kb_embedding_settings')
    @patch('knowledge.views.get_kb_embedding_settings')
    def test_csrf_and_save(self, get, save):
        from django.test import Client
        get.return_value = self.status
        save.return_value = dict(status='ok', reindex_required=True, runtime_supported=True)
        client = Client(enforce_csrf_checks=True)
        client.force_login(self.user)
        data = {'action': 'save_embedding_settings', **self.payload}
        self.assertEqual(client.post(self.url, {**data, 'confirm_stopped': 'yes'}).status_code, 403)
        save.assert_not_called()
        page = client.get(self.url)
        self.assertEqual(page.status_code, 200)
        # Read the rendered form token, independent of CSRF_COOKIE_NAME.
        match = re.search(r'name="csrfmiddlewaretoken" value="([A-Za-z0-9]+)"',
                          page.content.decode(page.charset))
        self.assertIsNotNone(match, "Core Settings form must contain a CSRF token")
        token = match.group(1)
        self.assertEqual(client.post(self.url, {**data, 'csrfmiddlewaretoken': token}).status_code, 302)
        save.assert_not_called()
        response = client.post(self.url, {**data, 'csrfmiddlewaretoken': token,
                                          'confirm_stopped': 'yes'}, follow=True)
        self.assertContains(response, 'Embedding settings saved.')
        save.assert_called_once_with({**self.payload, 'embedding_model_path': None}, confirm_stopped=True)


class BackupRestoreTests(TestCase):
    def setUp(self):
        self.user = get_user_model().objects.create_user('backup_operator',
                                                        is_staff=True, is_superuser=True)
        self.client.force_login(self.user)
        self.url = reverse('knowledge-base') + '?tab=vectors'
        self.tmp = TemporaryDirectory()
        self.backup_root = Path(self.tmp.name)

    def tearDown(self):
        self.tmp.cleanup()

    def test_requires_superuser(self):
        self.user.is_superuser = False
        self.user.save()
        self.assertEqual(
            self.client.post(self.url, {'action': 'export_backup'}).status_code, 403)
        self.assertEqual(
            self.client.post(self.url, {'action': 'restore_backup',
                                       'backup_name': 'kb.json'}).status_code, 403)

    @patch('knowledge.views.export_kb_backup',
          return_value={'status': 'ok', 'sha256': 'abc', 'indexes_cleared': 0})
    def test_export_backup(self, export):
        with patch('knowledge.views.BACKUP_DIR', new=self.backup_root):
            response = self.client.post(self.url, {'action': 'export_backup'})
        self.assertRedirects(response, self.url, fetch_redirect_response=False)
        export.assert_called_once()
        called_path = export.call_args[0][0]
        self.assertTrue(called_path.startswith(str(self.backup_root)))
        self.assertTrue(called_path.endswith('.json'))

    def test_restore_path_traversal_rejected(self):
        # Directory components must never escape the backups directory.
        self.assertEqual(
            self.client.post(self.url, {'action': 'restore_backup',
                                        'backup_name': '../../etc/passwd'}).status_code, 400)
        # Missing file (even a bare name) must be rejected, not looked up.
        self.assertEqual(
            self.client.post(self.url, {'action': 'restore_backup',
                                        'backup_name': 'kb-missing.json'}).status_code, 400)
        # Non-.json files are not accepted.
        self.assertEqual(
            self.client.post(self.url, {'action': 'restore_backup',
                                        'backup_name': 'notes.txt'}).status_code, 400)

    @patch('knowledge.views.restore_kb_backup',
          return_value={'status': 'ok', 'indexes_cleared': 3})
    @patch('knowledge.views._resolve_backup', return_value=Path('/tmp/fake-kb.json'))
    def test_restore_backup(self, resolve, restore):
        response = self.client.post(self.url, {'action': 'restore_backup',
                                               'backup_name': 'kb-x.json'})
        self.assertRedirects(response, self.url, fetch_redirect_response=False)
        resolve.assert_called_once_with('kb-x.json')
        restore.assert_called_once_with('/tmp/fake-kb.json')

    @patch('knowledge.views.export_kb_backup',
          return_value={'status': 'ok', 'sha256': 'abc', 'indexes_cleared': 0})
    def test_csrf_protection(self, export):
        client = Client(enforce_csrf_checks=True)
        client.force_login(self.user)
        page = client.get(self.url)
        self.assertEqual(page.status_code, 200)
        match = re.search(r'name="csrfmiddlewaretoken" value="([A-Za-z0-9]+)"',
                          page.content.decode(page.charset))
        self.assertIsNotNone(match, 'Backup form must contain a CSRF token')
        token = match.group(1)
        with patch('knowledge.views.BACKUP_DIR', new=self.backup_root):
            self.assertEqual(
                client.post(self.url, {'action': 'export_backup'}).status_code, 403)
            export.assert_not_called()
            response = client.post(self.url, {'action': 'export_backup',
                                              'csrfmiddlewaretoken': token}, follow=True)
        self.assertContains(response, 'Knowledge backup written')
        export.assert_called_once()
