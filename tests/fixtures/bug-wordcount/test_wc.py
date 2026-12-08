import unittest
from wc import word_counts
class T(unittest.TestCase):
    def test(self): self.assertEqual(word_counts("a b a"), {"a": 2, "b": 1})
