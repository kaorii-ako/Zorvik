import unittest
from chunks import chunks
class T(unittest.TestCase):
    def test(self): self.assertEqual(chunks([1,2,3,4,5], 2), [[1,2],[3,4],[5]])
    def test_exact(self): self.assertEqual(chunks([1,2], 2), [[1,2]])
