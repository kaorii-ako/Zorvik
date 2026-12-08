import unittest
from clamp import clamp
class T(unittest.TestCase):
    def test(self): self.assertEqual([clamp(5,0,10), clamp(-1,0,10), clamp(11,0,10)], [5,0,10])
