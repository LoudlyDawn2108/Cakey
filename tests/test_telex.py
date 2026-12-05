import unittest

from cakey.telex import Engine, compose, to_telex

CASES = [
    ("as", "á"), ("af", "à"), ("ar", "ả"), ("ax", "ã"), ("aj", "ạ"),
    ("aa", "â"), ("aw", "ă"), ("ee", "ê"), ("oo", "ô"), ("ow", "ơ"),
    ("uw", "ư"), ("dd", "đ"), ("w", "ư"), ("ww", "w"), ("nhw", "như"),
    ("ass", "as"), ("aaa", "aa"), ("ddd", "dd"), ("aww", "aw"),
    ("asz", "a"), ("asf", "à"),
    ("tieengs", "tiếng"), ("tiengse", "tiếng"), ("vieetj", "việt"),
    ("nguwowif", "người"), ("nguoiwf", "người"), ("truowngf", "trường"),
    ("tuongw", "tương"), ("muwa", "mưa"), ("muaw", "mưa"),
    ("hoaf", "hòa"), ("thuyr", "thủy"), ("hoangf", "hoàng"),
    ("ngoaif", "ngoài"), ("khuyeens", "khuyến"), ("gif", "gì"),
    ("giaf", "già"), ("quas", "quá"), ("quaw", "quă"), ("thuowr", "thuở"),
    ("Vieetj", "Việt"), ("VIEETJ", "VIỆT"), ("DDaij", "Đại"),
    ("tama", "tâm"), ("cuar", "của"), ("hocj", "học"),
    # English words are restored when the result is not Vietnamese
    ("class", "class"), ("hocf", "hocf"), ("word", "word"), ("free", "free"),
    ("windows", "windows"), ("fix", "fix"),
]


def test_compose():
    for raw, out in CASES:
        assert compose(list(raw)) == out, (raw, compose(list(raw)), out)


def test_modern_style():
    assert compose(list("hoaf"), modern=True) == "hoà"
    assert compose(list("thuyr"), modern=True) == "thuỷ"


def test_roundtrip():
    for word in ["tiếng", "Việt", "người", "Đại", "hòa", "thuở", "ư"]:
        assert compose(to_telex(word)) == word, word


def test_engine_diff():
    e = Engine()
    assert e.feed("v") == (0, "v")
    assert e.feed("i") == (0, "i")
    assert e.feed("e") == (0, "e")
    assert e.feed("e") == (1, "ê")
    assert e.feed("t") == (0, "t")
    assert e.feed("j") == (2, "ệt")
    e.backspace()
    assert e.out == "việ"
    assert e.feed("t") == (0, "t")


class TelexTests(unittest.TestCase):
    pass


for _name, _fn in list(globals().items()):
    if _name.startswith("test_"):
        setattr(TelexTests, _name, staticmethod(_fn))

if __name__ == "__main__":
    unittest.main()
