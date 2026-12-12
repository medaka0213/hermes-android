"""Read-only checks on an explicitly selected trial handset. Does not grant permissions or start apps."""
import os
import subprocess
import unittest

SERIAL = os.environ.get('TRIAL_DEVICE')
PACKAGE = 'io.github.medaka0213.hermes.trial'

@unittest.skipUnless(SERIAL,'TRIAL_DEVICE must name the approved device')
class DeviceTest(unittest.TestCase):
    def shell(self,*args):
        return subprocess.run(['adb','-s',SERIAL,'shell',*args],stdout=subprocess.PIPE,text=True,timeout=15).stdout

    def test_trial_is_installed(self):
        other = os.environ.get('TRIAL_FOREGROUND_APP')
        if other:
            self.assertRegex(other, r'^[a-zA-Z0-9_.]+$')
            self.assertNotEqual(other, PACKAGE)
            self.assertIn('package:', self.shell('pm', 'path', other))
        self.assertIn('package:',self.shell('pm','path',PACKAGE))

    def test_app_visibility(self):
        if not os.environ.get('EXPECT_TRIAL'):self.skipTest('not checking the UI')
        self.assertIn(PACKAGE, self.shell('dumpsys window | grep mCurrentFocus'))
        hierarchy=subprocess.check_output(['adb','-s',SERIAL,'exec-out','uiautomator','dump','/dev/tty'],text=True,timeout=15)
        self.assertTrue('hierarchy rotation="1"' in hierarchy or 'hierarchy rotation="3"' in hierarchy, 'trial must stay landscape like the Dashboard')
        self.assertIn('Hermes',hierarchy)
        self.assertIn('送信',hierarchy)
        self.assertIn('接続済み',hierarchy)