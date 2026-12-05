"""Telex engine.

The engine keeps the raw keystrokes of the current word and recomputes the
whole word from them on every key.  The daemon diffs old/new output and sends
backspaces + replacement text (Unikey style, no preedit).
"""

# tone index: 0 none, 1 sắc, 2 huyền, 3 hỏi, 4 ngã, 5 nặng
TONE_KEYS = {"s": 1, "f": 2, "r": 3, "x": 4, "j": 5}

TONE_TABLE = {
    "a": "aáàảãạ", "ă": "ăắằẳẵặ", "â": "âấầẩẫậ",
    "e": "eéèẻẽẹ", "ê": "êếềểễệ",
    "i": "iíìỉĩị",
    "o": "oóòỏõọ", "ô": "ôốồổỗộ", "ơ": "ơớờởỡợ",
    "u": "uúùủũụ", "ư": "ưứừửữự",
    "y": "yýỳỷỹỵ",
}

HAT, BREVE, HORN, STROKE = "hat", "breve", "horn", "stroke"
MARKED = {
    ("a", HAT): "â", ("a", BREVE): "ă", ("e", HAT): "ê", ("o", HAT): "ô",
    ("o", HORN): "ơ", ("u", HORN): "ư", ("d", STROKE): "đ",
}
UNMARK = {v: k for k, v in MARKED.items()}

# composed char (with tone) -> (plain vowel, tone)
DETONE = {c: (base, t) for base, row in TONE_TABLE.items() for t, c in enumerate(row)}

VOWELS = set("aeiouy")

INITIALS = {
    "", "b", "c", "ch", "d", "đ", "g", "gh", "gi", "h", "k", "kh", "l", "m",
    "n", "ng", "ngh", "nh", "p", "ph", "qu", "r", "s", "t", "th", "tr", "v", "x",
}
FINALS = {"", "c", "ch", "m", "n", "ng", "nh", "p", "t"}

# vowel clusters that may stand without a final consonant
OPEN_CLUSTERS = {
    "a", "ă", "â", "e", "ê", "i", "o", "ô", "ơ", "u", "ư", "y",
    "ai", "ao", "au", "ay", "âu", "ây", "eo", "êu", "ia", "iê", "iu", "oa",
    "oă", "oe", "oi", "ôi", "ơi", "oo", "ua", "uâ", "uê", "ui", "uô", "uơ",
    "ưa", "ưi", "ươ", "ưu", "uy", "yê",
    "iêu", "oai", "oao", "oay", "oeo", "uây", "uôi", "ươi", "ươu", "uya",
    "uyê", "uyu", "yêu",
    # intermediate forms while the user has not typed the mark yet
    "ie", "ye", "uo", "ưo", "uoi", "uou", "ieu", "yeu", "uye", "ưoi", "ưou",
}
# clusters that may be followed by a final consonant
CLOSED_CLUSTERS = {
    "a", "ă", "â", "e", "ê", "i", "o", "ô", "ơ", "u", "ư", "y",
    "oa", "oă", "oe", "oo", "uâ", "uê", "uô", "ươ", "uy", "iê", "yê", "uyê",
    "ie", "ye", "uo", "ưo", "uơ", "uye",
}


class Ch:
    __slots__ = ("base", "upper", "mark")

    def __init__(self, base, upper=False, mark=None):
        self.base, self.upper, self.mark = base, upper, mark

    def plain(self):
        """Letter with its mark, without tone, lowercase."""
        return MARKED.get((self.base, self.mark), self.base)

    def is_vowel(self):
        return self.base in VOWELS


def _parse(chars):
    """Split into (initial_len, cluster_indices, final_start) or None if the
    word is not shaped consonants-vowels-consonants."""
    n = len(chars)
    i = 0
    while i < n and not chars[i].is_vowel():
        i += 1
    init = "".join(c.plain() for c in chars[:i])
    # "qu": u belongs to the initial; "gi" + vowel: i belongs to the initial
    if init == "q" and i < n and chars[i].base == "u" and chars[i].mark is None:
        i += 1
    elif (init == "g" and i + 1 < n and chars[i].base == "i"
          and chars[i + 1].is_vowel()):
        i += 1
    start = i
    while i < n and chars[i].is_vowel():
        i += 1
    cluster = list(range(start, i))
    for j in range(i, n):
        if chars[j].is_vowel():
            return None
    return start, cluster, i


def _tone_pos(chars, modern):
    p = _parse(chars)
    if p is None:
        # fall back: last vowel
        vs = [i for i, c in enumerate(chars) if c.is_vowel()]
        return vs[-1] if vs else None
    _, cl, fin = p
    if not cl:
        # "gi" / "qu" alone: the tone goes on i / u ("gì", "quỳ" is y anyway)
        for i in range(len(chars) - 1, -1, -1):
            if chars[i].is_vowel():
                return i
        return None
    marked = [i for i in cl if chars[i].mark]
    if marked:
        for i in marked:
            if chars[i].plain() == "ơ":
                return i
        return marked[-1]
    if len(cl) == 1:
        return cl[0]
    if fin < len(chars):
        return cl[-1]
    if len(cl) == 3:
        return cl[1]
    pair = "".join(chars[i].base for i in cl)
    if modern and pair in ("oa", "oe", "uy"):
        return cl[1]
    return cl[0]


def render(chars, tone, modern=False):
    out = [c.plain() for c in chars]
    if tone:
        pos = _tone_pos(chars, modern)
        if pos is not None:
            out[pos] = TONE_TABLE[out[pos]][tone]
    return "".join(o.upper() if c.upper else o for o, c in zip(out, chars))


def is_valid(chars, tone):
    p = _parse(chars)
    if p is None:
        return False
    start, cl, fin = p
    init = "".join(c.plain() for c in chars[:start])
    final = "".join(c.plain() for c in chars[fin:])
    clus = "".join(chars[i].plain() for i in cl)
    if init not in INITIALS or final not in FINALS:
        return False
    if not clus:
        # "gi", "qu" with no further vowel: valid only without a final ("gì")
        return init in ("gi", "qu") and final == "" if tone else True
    if final:
        if clus not in CLOSED_CLUSTERS:
            return False
        if final in ("c", "ch", "p", "t") and tone in (2, 3, 4):
            return False
    elif clus not in OPEN_CLUSTERS:
        return False
    return True


def _cluster(chars):
    p = _parse(chars)
    if p is None:
        return []
    _, cl, _ = p
    if not cl:  # "gi", "qu"
        return [i for i, c in enumerate(chars) if c.is_vowel()][-1:]
    return cl


def _normalize_uo(chars):
    """"ưo" -> "ươ"; "uơ" followed by more letters -> "ươ" (người);
    "hươ" at the end of the word -> "huơ" (thuở, huơ)."""
    n = len(chars)
    for a in range(n - 1):
        if chars[a].plain() == "ư" and chars[a + 1].plain() == "o":
            chars[a + 1].mark = HORN
    for a in range(n - 2):
        if (chars[a].base == "u" and chars[a + 1].plain() == "ơ"
                and not (a > 0 and chars[a - 1].base == "q")):
            chars[a].mark = HORN
    a = n - 2
    if (a > 0 and chars[a].plain() == "ư" and chars[a + 1].plain() == "ơ"
            and "".join(c.base for c in chars[:a]) in ("h", "th")):
        chars[a].mark = None


def compose(raw, modern=False):
    """Turn a list of typed characters (case preserved) into the output word."""
    chars = []
    tone = 0
    escaped = False
    transformed = False
    free_w = None  # index of an "ư" produced by a standalone w

    def add(k):
        chars.append(Ch(k.lower(), k != k.lower()))

    for n, k in enumerate(raw):
        kl = k.lower()
        prev = raw[n - 1].lower() if n else ""
        up = k != kl
        if escaped or not kl.isalpha() or not kl.isascii():
            add(k)
            continue
        _normalize_uo(chars)
        if chars and not is_valid(chars, tone):
            # already not Vietnamese (e.g. "cla"): no more transformations
            add(k)
            continue

        if kl in TONE_KEYS and any(c.is_vowel() for c in chars):
            t = TONE_KEYS[kl]
            if tone == t:
                tone = 0
                add(k)
                escaped = True
            else:
                tone = t
                transformed = True
            continue

        if kl == "z" and tone:
            tone = 0
            continue

        if kl in "aeo":
            cl = _cluster(chars)
            tgt = next((i for i in reversed(cl) if chars[i].base == kl), None)
            if tgt is not None:
                c = chars[tgt]
                if c.mark == HAT:
                    c.mark = None
                    add(k)
                    escaped = True
                else:
                    c.mark = HAT
                    transformed = True
                continue

        if kl == "w":
            if free_w is not None and free_w == len(chars) - 1:
                # "ww" -> "w"
                chars[free_w] = Ch("w", chars[free_w].upper)
                escaped = True
                continue
            cl = _cluster(chars)
            done = False
            for a, b in zip(cl, cl[1:]):
                if chars[a].base == "u" and chars[b].base == "o":
                    if chars[a].mark == HORN and prev == "o":
                        pass  # "uwo" already became "ươ"; this w is redundant
                    elif chars[b].mark == HORN:
                        chars[a].mark = chars[b].mark = None
                        add(k)
                        escaped = True
                    else:
                        chars[a].mark = chars[b].mark = HORN
                        transformed = True
                    done = True
                    break
            if done:
                continue
            if cl:
                p = _parse(chars)
                no_final = p is not None and p[2] == len(chars)
                bases = "".join(chars[i].base for i in cl)
                tgt = None
                if bases == "ua" and no_final:
                    tgt, mark = cl[0], HORN          # mua + w -> mưa
                else:
                    for want, mark in (("o", HORN), ("a", BREVE), ("u", HORN)):
                        tgt = next((i for i in reversed(cl)
                                    if chars[i].base == want), None)
                        if tgt is not None:
                            break
                if tgt is not None:
                    c = chars[tgt]
                    if c.mark == mark:
                        c.mark = None
                        add(k)
                        escaped = True
                    else:
                        c.mark = mark
                        transformed = True
                    continue
            elif not any(c.is_vowel() for c in chars):
                # standalone w -> ư  ("w" -> "ư", "nhw" -> "như")
                chars.append(Ch("u", up, HORN))
                free_w = len(chars) - 1
                transformed = True
                continue

        if kl == "d" and len(chars) == 1 and chars[0].base == "d":
            if chars[0].mark == STROKE:
                chars[0].mark = None
                add(k)
                escaped = True
            else:
                chars[0].mark = STROKE
                transformed = True
            continue

        add(k)

    if not escaped:
        _normalize_uo(chars)
    if transformed and not escaped and not is_valid(chars, tone):
        return "".join(raw)
    return render(chars, tone, modern)


def to_telex(word):
    """Inverse of compose: a raw key sequence that produces `word`
    (used to rebuild state after Backspace)."""
    keys = []
    tone = 0
    for ch in word:
        up = ch != ch.lower()
        c = ch.lower()
        if c in DETONE:
            c, t = DETONE[c]
            if t:
                tone = t
        base, mark = UNMARK.get(c, (c, None))
        keys.append(base.upper() if up else base)
        if mark == HAT:
            keys.append(base)
        elif mark in (BREVE, HORN):
            keys.append("w")
        elif mark == STROKE:
            keys.append("d")
    if tone:
        keys.append({v: k for k, v in TONE_KEYS.items()}[tone])
    return keys


class Engine:
    def __init__(self, modern=False):
        self.modern = modern
        self.raw = []
        self.out = ""

    def reset(self):
        self.raw = []
        self.out = ""

    def feed(self, ch):
        """Feed one typed letter. Returns (backspaces, text) to emit."""
        self.raw.append(ch)
        new = compose(self.raw, self.modern)
        return self._commit(new)

    def backspace(self):
        """The user pressed Backspace (it is forwarded as-is)."""
        new = self.out[:-1]
        raw = to_telex(new)
        if compose(raw, self.modern) == new:
            self.raw, self.out = raw, new
        else:
            self.reset()

    def _commit(self, new):
        old = self.out
        p = 0
        while p < len(old) and p < len(new) and old[p] == new[p]:
            p += 1
        self.out = new
        return len(old) - p, new[p:]
