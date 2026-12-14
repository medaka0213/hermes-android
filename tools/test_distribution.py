"""Cross-check the public Android package against the companion without a device."""
from pathlib import Path
import re
import unittest
import xml.etree.ElementTree as ET

import companion


ROOT = Path(__file__).resolve().parents[1]
ANDROID = '{http://schemas.android.com/apk/res/android}'


class DistributionTest(unittest.TestCase):
    def test_companion_targets_public_apk(self):
        gradle = (ROOT / 'app/build.gradle').read_text(encoding='utf-8')
        package = re.search(r"applicationId '([^']+)'", gradle).group(1)
        self.assertEqual(package, 'io.github.medaka0213.hermes.trial')
        self.assertEqual(companion.PACKAGE, package)

    def test_receiving_images_does_not_require_media_access(self):
        manifest = ET.parse(ROOT / 'app/src/main/AndroidManifest.xml')
        requested = {p.attrib[ANDROID + 'name'] for p in manifest.findall('uses-permission')}
        self.assertEqual(requested, {'android.permission.INTERNET',
                                     'android.permission.POST_NOTIFICATIONS',
                                     'android.permission.FOREGROUND_SERVICE',
                                     'android.permission.FOREGROUND_SERVICE_REMOTE_MESSAGING'})
