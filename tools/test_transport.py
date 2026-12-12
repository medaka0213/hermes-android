import importlib.util
import unittest
import uuid
from trial import command, project

class TransferTest(unittest.TestCase):
    def test_inbound_only_real_session(self):
        self.assertTrue(importlib.util.find_spec('companion'), 'trial transport absent')
        from companion import allow_event
        self.assertFalse(allow_event('ours',{'session_id':'other', 'type':'clarify.request'}))
        self.assertFalse(allow_event('ours',{'type':'sessions.changed'}))
        self.assertTrue(allow_event('ours',{'session_id':'ours','type':'message.complete'}))
    def test_submission_id_is_stable(self):
        nonce = str(uuid.uuid4())
        body = {'id':nonce,'text':'こんにちは'}
        self.assertEqual(command(project({},None),body),('prompt.submit',{'text':body['text'],'input_id':nonce}))
        with self.assertRaises(ValueError): command({'running':False},dict(body,text=' '))
