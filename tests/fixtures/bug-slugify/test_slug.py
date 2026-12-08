import unittest
from slug import slugify
class T(unittest.TestCase):
    def test_lower(self): self.assertEqual(slugify("Hello World"), "hello-world")
    def test_spaces(self): self.assertEqual(slugify("  a   b "), "a-b")
