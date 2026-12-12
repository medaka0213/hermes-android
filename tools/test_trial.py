import unittest
from pathlib import Path
import importlib.util

class ProjectionTest(unittest.TestCase):
    def test_only_designated_image_becomes_a_preview(self):
        self.assertTrue(importlib.util.find_spec('trial'), 'trial projection absent')
        from trial import project
        image = Path('/test/example.png')
        snap = {'running':False, 'messages':[
            {'role':'system', 'content':'hidden'},
            {'role':'user', 'content':'MEDIA:/test/example.png'},
            {'role':'assistant', 'content':'A\nMEDIA:/test/example.png\nB\nMEDIA:/not-permitted.png'},
            {'role':'tool', 'content':'private'}]}
        view = project(snap,image)
        self.assertEqual([r['role'] for r in view['messages']], ['user','assistant','image','assistant'])
        self.assertEqual(view['messages'][0]['text'], 'MEDIA:/test/example.png')
        self.assertNotIn('not-permitted',str(view))
        self.assertNotIn('private',str(view))

    def test_question_is_generation_bound_and_old_answers_are_refused(self):
        import trial
        q = {'prompt_id':'q1', 'execution_generation':4, 'kind':'clarify', 'question':'Which?'}
        state = trial.project({'running': True, 'prompts':[q]},None)
        self.assertIn('question',state)
        payload = {'text':'Blue','prompt':'q1','generation':4}
        self.assertEqual(trial.command(state,payload), ('clarify.respond', {'prompt_id':'q1', 'execution_generation':4,'answer':'Blue'}))
        with self.assertRaises(ValueError): trial.command(state,dict(payload,generation=3))
        with self.assertRaises(ValueError): trial.command({'running':False},payload)
        with self.assertRaises(ValueError): trial.command({'running':True},{'text':'X'})
