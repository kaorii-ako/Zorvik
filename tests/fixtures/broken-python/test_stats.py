import unittest
from stats import total, median, append_unique


class TestStats(unittest.TestCase):
    def test_total(self):
        self.assertEqual(total([1, 2, 3]), 6)
        self.assertEqual(total([]), 0)

    def test_median(self):
        self.assertEqual(median([3, 1, 2]), 2)
        self.assertEqual(median([1, 2, 3, 4]), 2.5)

    def test_append_unique(self):
        self.assertEqual(append_unique(1), [1])
        self.assertEqual(append_unique(2), [2])
        base = [1]
        self.assertEqual(append_unique(2, base), [1, 2])
        self.assertEqual(base, [1])


if __name__ == "__main__":
    unittest.main()
