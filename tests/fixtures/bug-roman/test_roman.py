import unittest
from roman import roman
class T(unittest.TestCase):
    def test(self): self.assertEqual([roman("III"), roman("IV"), roman("XLII")], [3, 4, 42])
