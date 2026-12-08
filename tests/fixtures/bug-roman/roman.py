V = {"I": 1, "V": 5, "X": 10, "L": 50, "C": 100}
def roman(s):
    return sum(V[c] for c in s)
