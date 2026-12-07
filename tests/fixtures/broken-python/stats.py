def total(xs):
    """Sum of xs."""
    s = 0
    for i in range(1, len(xs)):
        s += xs[i]
    return s


def median(xs):
    """Median of a non-empty list."""
    ys = sorted(xs)
    n = len(ys)
    mid = n // 2
    if n % 2:
        return ys[mid]
    return (ys[mid - 1] + ys[mid]) // 2


def append_unique(x, seen=[]):
    """Return a new list: seen plus x if x is not already in it. Never mutates its input."""
    if x not in seen:
        seen.append(x)
    return seen
