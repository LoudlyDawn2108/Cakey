//! Telex engine.
//!
//! The engine keeps the raw keystrokes of the current word and recomputes the
//! whole word on every key. The daemon diffs the old and new output and sends
//! backspaces + replacement text (Unikey style, no preedit).

/// tone index: 0 none, 1 sắc, 2 huyền, 3 hỏi, 4 ngã, 5 nặng
fn tone_of_key(k: char) -> Option<u8> {
    match k {
        's' => Some(1),
        'f' => Some(2),
        'r' => Some(3),
        'x' => Some(4),
        'j' => Some(5),
        _ => None,
    }
}

const TONE_KEYS: [char; 6] = [' ', 's', 'f', 'r', 'x', 'j'];

pub const TONE_TABLE: [&str; 12] = [
    "aáàảãạ", "ăắằẳẵặ", "âấầẩẫậ", "eéèẻẽẹ", "êếềểễệ", "iíìỉĩị",
    "oóòỏõọ", "ôốồổỗộ", "ơớờởỡợ", "uúùủũụ", "ưứừửữự", "yýỳỷỹỵ",
];

fn with_tone(c: char, tone: u8) -> char {
    for row in TONE_TABLE {
        let mut it = row.chars();
        if it.next() == Some(c) {
            return row.chars().nth(tone as usize).unwrap();
        }
    }
    c
}

/// composed char (with tone) -> (plain vowel, tone)
fn detone(c: char) -> Option<(char, u8)> {
    for row in TONE_TABLE {
        for (t, x) in row.chars().enumerate() {
            if x == c {
                return Some((row.chars().next().unwrap(), t as u8));
            }
        }
    }
    None
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Mark {
    None,
    Hat,
    Breve,
    Horn,
    Stroke,
}

fn marked(base: char, mark: Mark) -> char {
    match (base, mark) {
        ('a', Mark::Hat) => 'â',
        ('a', Mark::Breve) => 'ă',
        ('e', Mark::Hat) => 'ê',
        ('o', Mark::Hat) => 'ô',
        ('o', Mark::Horn) => 'ơ',
        ('u', Mark::Horn) => 'ư',
        ('d', Mark::Stroke) => 'đ',
        _ => base,
    }
}

fn unmark(c: char) -> (char, Mark) {
    match c {
        'â' => ('a', Mark::Hat),
        'ă' => ('a', Mark::Breve),
        'ê' => ('e', Mark::Hat),
        'ô' => ('o', Mark::Hat),
        'ơ' => ('o', Mark::Horn),
        'ư' => ('u', Mark::Horn),
        'đ' => ('d', Mark::Stroke),
        _ => (c, Mark::None),
    }
}

const INITIALS: &[&str] = &[
    "", "b", "c", "ch", "d", "đ", "g", "gh", "gi", "h", "k", "kh", "l", "m", "n", "ng", "ngh",
    "nh", "p", "ph", "qu", "r", "s", "t", "th", "tr", "v", "x",
];
const FINALS: &[&str] = &["", "c", "ch", "m", "n", "ng", "nh", "p", "t"];

/// vowel clusters that may stand without a final consonant
const OPEN_CLUSTERS: &[&str] = &[
    "a", "ă", "â", "e", "ê", "i", "o", "ô", "ơ", "u", "ư", "y", "ai", "ao", "au", "ay", "âu",
    "ây", "eo", "êu", "ia", "iê", "iu", "oa", "oă", "oe", "oi", "ôi", "ơi", "oo", "ua", "uâ",
    "uê", "ui", "uô", "uơ", "ưa", "ưi", "ươ", "ưu", "uy", "yê", "iêu", "oai", "oao", "oay", "oeo",
    "uây", "uôi", "ươi", "ươu", "uya", "uyê", "uyu", "yêu",
    // intermediate forms while the user has not typed the mark yet
    "ie", "ye", "uo", "ưo", "uoi", "uou", "ieu", "yeu", "uye", "ưoi", "ưou", "ue",
];

/// Final consonants that may follow a vowel cluster ("ach" but not "ăch", "oen" but
/// not "oeng"). Forms typed before the mark ("ie" for "iê") get the finals of the
/// word they can become.
fn finals_of(clus: &str, init: &str) -> &'static [&'static str] {
    const ALL: &[&str] = &["c", "ch", "m", "n", "ng", "nh", "p", "t"];
    const NO_CH_NH: &[&str] = &["c", "m", "n", "ng", "p", "t"];
    match clus {
        "a" | "e" | "oa" => ALL,
        "ê" if init == "gi" => ALL, // giếng
        "ê" | "i" => &["c", "ch", "m", "n", "nh", "p", "t"],
        "ă" | "â" | "o" | "ô" | "u" | "ie" | "iê" | "uo" | "ưo" | "uơ" | "uô" | "ươ" => NO_CH_NH,
        "ơ" => &["m", "n", "p", "t"],
        "ư" | "oă" => &["c", "m", "n", "ng", "t"],
        "y" if init == "qu" => &["n", "nh", "t"], // quýt, quỳnh
        "oe" | "uye" | "uyê" => &["n", "t"],
        "oo" => &["c", "ng"],
        "ua" | "uâ" => &["n", "ng", "t"],
        "ue" | "uê" => &["c", "ch", "n", "nh"],
        "uy" => &["c", "ch", "n", "nh", "p", "t"],
        "ye" | "yê" => &["m", "n", "ng", "p", "t"],
        _ => &[],
    }
}

/// k, gh, ngh only before e ê i y; c, g, ng never before them ("ke", "ghi", "ca", "gà")
fn initial_fits(init: &str, first: char) -> bool {
    let front = matches!(first, 'e' | 'ê' | 'i' | 'y');
    match init {
        "k" | "gh" | "ngh" => front,
        "c" | "ng" => !front,
        "g" => !front || first == 'i', // gìn
        _ => true,
    }
}

#[derive(Clone, Copy, Debug)]
struct Ch {
    base: char,
    upper: bool,
    mark: Mark,
}

impl Ch {
    fn new(k: char) -> Ch {
        let lower = k.to_lowercase().next().unwrap_or(k);
        Ch { base: lower, upper: lower != k, mark: Mark::None }
    }
    fn plain(&self) -> char {
        marked(self.base, self.mark)
    }
    fn is_vowel(&self) -> bool {
        matches!(self.base, 'a' | 'e' | 'i' | 'o' | 'u' | 'y')
    }
}

struct Parsed {
    start: usize,
    cluster: Vec<usize>,
    fin: usize,
}

fn plain_str(chars: &[Ch]) -> String {
    chars.iter().map(Ch::plain).collect()
}

fn base_str(chars: &[Ch]) -> String {
    chars.iter().map(|c| c.base).collect()
}

/// Split into initial / vowel cluster / final, or None if the word is not
/// shaped consonants-vowels-consonants.
fn parse(chars: &[Ch]) -> Option<Parsed> {
    let n = chars.len();
    let mut i = 0;
    while i < n && !chars[i].is_vowel() {
        i += 1;
    }
    let init = plain_str(&chars[..i]);
    // "qu": u belongs to the initial; "gi" + vowel: i belongs to the initial
    let qu = init == "q" && i < n && chars[i].base == 'u' && chars[i].mark == Mark::None;
    let gi = init == "g" && i + 1 < n && chars[i].base == 'i' && chars[i + 1].is_vowel();
    if qu || gi {
        i += 1;
    }
    let start = i;
    while i < n && chars[i].is_vowel() {
        i += 1;
    }
    if chars[i..].iter().any(Ch::is_vowel) {
        return None;
    }
    Some(Parsed { start, cluster: (start..i).collect(), fin: i })
}

fn last_vowel(chars: &[Ch]) -> Option<usize> {
    chars.iter().rposition(Ch::is_vowel)
}

fn tone_pos(chars: &[Ch], modern: bool) -> Option<usize> {
    let Some(p) = parse(chars) else {
        return last_vowel(chars);
    };
    let cl = &p.cluster;
    if cl.is_empty() {
        // "gi" / "qu" alone: tone goes on i / u ("gì")
        return last_vowel(chars);
    }
    let marked: Vec<usize> = cl.iter().copied().filter(|&i| chars[i].mark != Mark::None).collect();
    if !marked.is_empty() {
        if let Some(&i) = marked.iter().find(|&&i| chars[i].plain() == 'ơ') {
            return Some(i);
        }
        return marked.last().copied();
    }
    if cl.len() == 1 {
        return Some(cl[0]);
    }
    if p.fin < chars.len() {
        return cl.last().copied();
    }
    if cl.len() == 3 {
        return Some(cl[1]);
    }
    let pair: String = cl.iter().map(|&i| chars[i].base).collect();
    if modern && matches!(pair.as_str(), "oa" | "oe" | "uy") {
        return Some(cl[1]);
    }
    Some(cl[0])
}

fn render(chars: &[Ch], tone: u8, modern: bool) -> String {
    let mut out: Vec<char> = chars.iter().map(Ch::plain).collect();
    if let Some(pos) = tone_pos(chars, modern).filter(|_| tone > 0) {
        out[pos] = with_tone(out[pos], tone);
    }
    let mut s = String::new();
    for (o, c) in out.into_iter().zip(chars) {
        if c.upper {
            s.extend(o.to_uppercase());
        } else {
            s.push(o);
        }
    }
    s
}

fn is_valid(chars: &[Ch], tone: u8) -> bool {
    let Some(p) = parse(chars) else { return false };
    let init = plain_str(&chars[..p.start]);
    let fin = plain_str(&chars[p.fin..]);
    let clus: String = p.cluster.iter().map(|&i| chars[i].plain()).collect();
    if !INITIALS.contains(&init.as_str()) || !FINALS.contains(&fin.as_str()) {
        return false;
    }
    if clus.is_empty() {
        // "gi", "qu" with no further vowel: valid only without a final ("gì")
        return tone == 0 || ((init == "gi" || init == "qu") && fin.is_empty());
    }
    if !initial_fits(&init, clus.chars().next().unwrap()) {
        return false;
    }
    if !fin.is_empty() {
        if !finals_of(&clus, &init).contains(&fin.as_str()) {
            return false;
        }
        if matches!(fin.as_str(), "c" | "ch" | "p" | "t") && (2..=4).contains(&tone) {
            return false;
        }
    } else if !OPEN_CLUSTERS.contains(&clus.as_str()) {
        return false;
    }
    true
}

fn cluster(chars: &[Ch]) -> Vec<usize> {
    match parse(chars) {
        None => vec![],
        Some(p) if p.cluster.is_empty() => last_vowel(chars).into_iter().collect(), // gi, qu
        Some(p) => p.cluster,
    }
}

/// "ưo" -> "ươ"; "uơ" followed by more letters -> "ươ" (người);
/// "hươ"/"thươ" ending the finished word -> "huơ" (thuở, huơ).
fn normalize_uo(chars: &mut [Ch], finished: bool) {
    let n = chars.len();
    for a in 0..n.saturating_sub(1) {
        if chars[a].plain() == 'ư' && chars[a + 1].plain() == 'o' {
            chars[a + 1].mark = Mark::Horn;
        }
    }
    for a in 0..n.saturating_sub(2) {
        if chars[a].base == 'u'
            && chars[a + 1].plain() == 'ơ'
            && !(a > 0 && chars[a - 1].base == 'q')
        {
            chars[a].mark = Mark::Horn;
        }
    }
    if finished && n >= 3 {
        let a = n - 2;
        let init = base_str(&chars[..a]);
        if chars[a].plain() == 'ư' && chars[a + 1].plain() == 'ơ' && (init == "h" || init == "th") {
            chars[a].mark = Mark::None;
        }
    }
}

/// Turn the typed characters (case preserved) into the output word.
pub fn compose(raw: &[char], modern: bool) -> String {
    let mut chars: Vec<Ch> = Vec::with_capacity(raw.len());
    let mut tone = 0u8;
    let mut escaped = false;
    let mut transformed = false;
    let mut free_w: Option<usize> = None; // "ư" produced by a standalone w

    for (n, &k) in raw.iter().enumerate() {
        let kl = k.to_ascii_lowercase();
        let prev = if n > 0 { raw[n - 1].to_ascii_lowercase() } else { '\0' };
        let up = k != kl;
        if escaped || !kl.is_ascii_alphabetic() {
            chars.push(Ch::new(k));
            continue;
        }
        normalize_uo(&mut chars, false);
        if !chars.is_empty() && !is_valid(&chars, tone) {
            // already not Vietnamese (e.g. "cla"): no more transformations
            chars.push(Ch::new(k));
            continue;
        }

        if let Some(t) = tone_of_key(kl)
            && chars.iter().any(Ch::is_vowel) {
                if tone == t {
                    tone = 0;
                    chars.push(Ch::new(k));
                    escaped = true;
                } else {
                    tone = t;
                    transformed = true;
                }
                continue;
            }

        if kl == 'z' && tone != 0 {
            tone = 0;
            continue;
        }

        if matches!(kl, 'a' | 'e' | 'o') {
            let cl = cluster(&chars);
            if let Some(&t) = cl.iter().rev().find(|&&i| chars[i].base == kl) {
                if chars[t].mark == Mark::Hat {
                    chars[t].mark = Mark::None;
                    chars.push(Ch::new(k));
                    escaped = true;
                } else {
                    chars[t].mark = Mark::Hat;
                    transformed = true;
                }
                continue;
            }
        }

        if kl == 'w' {
            if let Some(i) = free_w.filter(|&i| i + 1 == chars.len()) {
                // "ww" -> "w"
                chars[i] = Ch { base: 'w', upper: chars[i].upper, mark: Mark::None };
                escaped = true;
                continue;
            }
            let cl = cluster(&chars);
            let pair = cl
                .windows(2)
                .find(|w| chars[w[0]].base == 'u' && chars[w[1]].base == 'o')
                .map(|w| (w[0], w[1]));
            if let Some((a, b)) = pair {
                if chars[a].mark == Mark::Horn && prev == 'o' {
                    // "uwo" already became "ươ"; this w is redundant
                } else if chars[b].mark == Mark::Horn {
                    chars[a].mark = Mark::None;
                    chars[b].mark = Mark::None;
                    chars.push(Ch::new(k));
                    escaped = true;
                } else {
                    chars[a].mark = Mark::Horn;
                    chars[b].mark = Mark::Horn;
                    transformed = true;
                }
                continue;
            }
            if !cl.is_empty() {
                let no_final = parse(&chars).is_some_and(|p| p.fin == chars.len());
                let bases: String = cl.iter().map(|&i| chars[i].base).collect();
                let target = if bases == "ua" && no_final {
                    Some((cl[0], Mark::Horn)) // mua + w -> mưa
                } else if bases == "oa" {
                    Some((cl[1], Mark::Breve)) // hoaw -> hoă (hoặc, xoăn)
                } else {
                    [('o', Mark::Horn), ('a', Mark::Breve), ('u', Mark::Horn)]
                        .iter()
                        .find_map(|&(want, m)| {
                            cl.iter().rev().find(|&&i| chars[i].base == want).map(|&i| (i, m))
                        })
                };
                if let Some((t, m)) = target {
                    if chars[t].mark == m {
                        chars[t].mark = Mark::None;
                        chars.push(Ch::new(k));
                        escaped = true;
                    } else {
                        chars[t].mark = m;
                        transformed = true;
                    }
                    continue;
                }
            } else if !chars.iter().any(Ch::is_vowel) {
                // standalone w -> ư ("w" -> "ư", "nhw" -> "như")
                chars.push(Ch { base: 'u', upper: up, mark: Mark::Horn });
                free_w = Some(chars.len() - 1);
                transformed = true;
                continue;
            }
        }

        if kl == 'd' && chars.len() == 1 && chars[0].base == 'd' {
            if chars[0].mark == Mark::Stroke {
                chars[0].mark = Mark::None;
                chars.push(Ch::new(k));
                escaped = true;
            } else {
                chars[0].mark = Mark::Stroke;
                transformed = true;
            }
            continue;
        }

        chars.push(Ch::new(k));
    }

    if !escaped {
        normalize_uo(&mut chars, true);
    }
    // a word without vowels keeps its đ: "đc", "đt" (chat abbreviations, like Unikey)
    let abbrev = tone == 0 && !chars.iter().any(Ch::is_vowel);
    // after an escape ("rểe" from "referentially") a tone left on a word that is
    // not Vietnamese would land on a random vowel: give the keys back instead
    let stray_tone = escaped && tone != 0;
    if (transformed && !escaped || stray_tone) && !abbrev && !is_valid(&chars, tone) {
        return raw.iter().collect();
    }
    render(&chars, tone, modern)
}

/// Inverse of compose: a key sequence that produces `word` (used to continue
/// editing a word that is already on screen).
pub fn to_telex(word: &str) -> Vec<char> {
    let mut keys = Vec::new();
    let mut tone = 0u8;
    for ch in word.chars() {
        let lower = ch.to_lowercase().next().unwrap_or(ch);
        let up = lower != ch;
        let mut c = lower;
        if let Some((plain, t)) = detone(c) {
            c = plain;
            if t != 0 {
                tone = t;
            }
        }
        let (base, mark) = unmark(c);
        keys.push(if up { base.to_ascii_uppercase() } else { base });
        match mark {
            Mark::Hat => keys.push(base),
            Mark::Breve | Mark::Horn => keys.push('w'),
            Mark::Stroke => keys.push('d'),
            Mark::None => {}
        }
    }
    if tone != 0 {
        keys.push(TONE_KEYS[tone as usize]);
    }
    keys
}

/// The word with its tone mark removed, and that tone (0: none, 255: several).
fn split_tone(word: &str) -> (String, u8) {
    let mut tone = 0;
    let mut out = String::new();
    for c in word.chars() {
        let l = c.to_lowercase().next().unwrap_or(c);
        match detone(l) {
            Some((plain, t)) => {
                if t != 0 {
                    tone = if tone == 0 { t } else { 255 };
                }
                if l == c {
                    out.push(plain);
                } else {
                    out.extend(plain.to_uppercase());
                }
            }
            None => out.push(c),
        }
    }
    (out, tone)
}

pub struct Engine {
    modern: bool,
    raw: Vec<char>,
    out: String,
    /// the word is not Telex (e.g. "as" typed as "ass"): letters are kept as-is
    dead: bool,
    /// When editing a word that was already on screen ("chư"), `raw` starts with
    /// keys made up for it ("chuw"). If the word stops being Vietnamese, those keys
    /// were never typed: the screen text is given back instead ("chưnga", not "chuwnga").
    head: String,
    head_keys: usize,
}

impl Engine {
    pub fn new(modern: bool) -> Engine {
        Engine { modern, raw: Vec::new(), out: String::new(), dead: false, head: String::new(), head_keys: 0 }
    }

    fn set_raw(&mut self, raw: Vec<char>, word: &str) {
        let plain = raw.iter().copied().eq(word.chars());
        self.head = if plain { String::new() } else { word.to_owned() };
        self.head_keys = if plain { 0 } else { raw.len() };
        self.raw = raw;
    }

    /// The keys from `raw[..n]` as they were typed, with the head as it was on screen.
    fn typed(&self, n: usize) -> String {
        if n >= self.head_keys {
            format!("{}{}", self.head, self.raw[self.head_keys..n].iter().collect::<String>())
        } else {
            self.raw[..n].iter().collect()
        }
    }

    /// compose(raw[..n]), giving back the typed text when it is not Vietnamese
    fn compose_n(&self, n: usize) -> String {
        let new = compose(&self.raw[..n], self.modern);
        if self.head_keys > 0 && new.chars().eq(self.raw[..n].iter().copied()) {
            self.typed(n)
        } else {
            new
        }
    }

    /// Continue editing `word`, which is already on screen before the cursor
    /// (empty for a new word).
    pub fn seed(&mut self, word: &str) {
        let raw = to_telex(word);
        let composed = compose(&raw, self.modern);
        // a tone sitting on another vowel ("hoá" in the old style) is still Telex:
        // the next key puts it in its place
        self.dead = composed != word && split_tone(&composed) != split_tone(word);
        let raw = if self.dead { word.chars().collect() } else { raw };
        self.set_raw(raw, word);
        self.out = word.to_owned();
    }

    /// Feed one typed letter. Returns (backspaces, text) to emit.
    pub fn feed(&mut self, ch: char) -> (usize, String) {
        self.raw.push(ch);
        let new = if self.dead { format!("{}{ch}", self.out) } else { self.compose_n(self.raw.len()) };
        self.commit(new)
    }

    /// BackSpace pressed right after the word. When the word on screen is the
    /// typed keys restored as-is (e.g. "dduowcjd" for a mistyped "được"), drop
    /// the last key and show the word as it was before it ("được"), like the
    /// Samsung keyboard. Returns None for an ordinary BackSpace, which deletes
    /// one character on screen.
    pub fn undo(&mut self) -> Option<(usize, String)> {
        let n = self.raw.len();
        // only keys typed since the word was picked up can be taken back
        if self.dead || n <= self.head_keys || self.out != self.typed(n) {
            return None;
        }
        let prev = self.compose_n(n - 1);
        let mut shorter = self.out.clone();
        shorter.pop();
        if prev == shorter {
            return None;
        }
        self.raw.pop();
        Some(self.commit(prev))
    }

/// BackSpace that leaves the tone on the wrong vowel: move it, like Unikey
    /// ("khoản" + BackSpace -> "khỏa", not "khoả"). None for an ordinary BackSpace.
    pub fn backspace(&mut self) -> Option<(usize, String)> {
        if self.dead {
            return None;
        }
        let mut shorter = self.out.clone();
        shorter.pop()?;
        let raw = to_telex(&shorter);
        let new = compose(&raw, self.modern);
        if new == shorter || split_tone(&new) != split_tone(&shorter) {
            return None;
        }
        self.set_raw(raw, &new);
        Some(self.commit(new))
    }

    fn commit(&mut self, new: String) -> (usize, String) {
        let old: Vec<char> = self.out.chars().collect();
        let newc: Vec<char> = new.chars().collect();
        let p = old.iter().zip(&newc).take_while(|(a, b)| a == b).count();
        let res = (old.len() - p, newc[p..].iter().collect());
        self.out = new;
        res
    }

}

#[cfg(test)]
mod tests {
    use super::*;

    fn c(s: &str) -> String {
        compose(&s.chars().collect::<Vec<_>>(), false)
    }

    #[test]
    fn compose_cases() {
        let cases = [
            ("hoawcj", "hoặc"), ("hoacwj", "hoặc"), ("hoacjw", "hoặc"), ("xoawn", "xoăn"),
            ("khoawn", "khoăn"), ("HOAWCJ", "HOẶC"), ("hoaww", "hoaw"), ("loaw", "loă"),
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
            ("khuwowus", "khướu"), ("chuwowng", "chương"), ("ruwowuj", "rượu"),
            ("huow", "huơ"), ("truwowcs", "trước"),
            ("nguyeenx", "nguyễn"), ("quyeest", "quyết"), ("giuwax", "giữa"), ("gioos", "giố"),
            ("ddaauf", "đầu"), ("nuocws", "nước"), ("nuwocs", "nước"), ("ruouwj", "rượu"),
            ("uwu", "ưu"), ("tieengss", "tiêngs"), ("khongo", "không"), ("coonsg", "cống"),
            ("NGUOWIF", "NGƯỜI"), ("quyts", "quýt"), ("oanhf", "oành"),
            // English words are restored when the result is not Vietnamese
            ("class", "class"), ("hocf", "hocf"), ("word", "word"), ("free", "free"),
            ("windows", "windows"), ("fix", "fix"),
            ("kana", "kana"), ("kars", "kars"), ("syms", "syms"), ("koror", "koror"),
            ("referentially", "referentially"),
            // found by comparing with x-unikey
            ("thuwowngf", "thường"), ("huwowngs", "hướng"), ("thuwowcs", "thước"),
            ("khueechs", "khuếch"), ("ddc", "đc"), ("ddt", "đt"), ("gieengs", "giếng"),
            ("quyts", "quýt"), ("quyeenf", "quyền"), ("kees", "kế"), ("nghieengx", "nghiễng"),
        ];
        for (raw, want) in cases {
            assert_eq!(c(raw), want, "input {raw}");
        }
    }

    #[test]
    fn modern_style() {
        assert_eq!(compose(&"hoaf".chars().collect::<Vec<_>>(), true), "hoà");
        assert_eq!(compose(&"thuyr".chars().collect::<Vec<_>>(), true), "thuỷ");
    }

    #[test]
    fn roundtrip() {
        for w in ["tiếng", "Việt", "người", "Đại", "hòa", "thuở", "ư"] {
            assert_eq!(compose(&to_telex(w), false), w, "{w}");
        }
    }

    #[test]
    fn engine_diff() {
        let mut e = Engine::new(false);
        assert_eq!(e.feed('v'), (0, "v".into()));
        assert_eq!(e.feed('i'), (0, "i".into()));
        assert_eq!(e.feed('e'), (0, "e".into()));
        assert_eq!(e.feed('e'), (1, "ê".into()));
        assert_eq!(e.feed('t'), (0, "t".into()));
        assert_eq!(e.feed('j'), (2, "ệt".into()));
        e.seed("việ");
        assert_eq!(e.feed('t'), (0, "t".into()));
        // editing a word typed earlier
        e.seed("có");
        assert_eq!(e.feed('f'), (1, "ò".into()));
        e.seed("Tiếng");
        assert_eq!(e.feed('x'), (3, "ễng".into()));
        // a word that is not Telex stays as typed
        e.seed("as");
        assert_eq!(e.feed('f'), (0, "f".into()));
        e.seed("");
        assert_eq!(e.feed('a'), (0, "a".into()));
        assert_eq!(e.feed('s'), (1, "á".into()));
    }

    #[test]
    fn backspace_moves_tone() {
        let mut e = Engine::new(false);
        e.seed("khoản");
        assert_eq!(e.backspace(), Some((3, "ỏa".into())));
        e.seed("khỏa");
        assert_eq!(e.backspace(), None); // "khỏ": the tone stays
        e.seed("hoàng");
        assert_eq!(e.backspace(), None); // "hoàn"
        e.seed("Toán");
        assert_eq!(e.backspace(), Some((3, "óa".into())));
        e.seed("tiếng");
        assert_eq!(e.backspace(), None);
        e.seed("as");
        assert_eq!(e.backspace(), None);
        let mut m = Engine::new(true);
        m.seed("hoàn");
        assert_eq!(m.backspace(), None); // "hoà" is right in the modern style
        // a word whose tone is on another vowel can still be edited
        e.seed("hoá");
        assert_eq!(e.feed('f'), (2, "òa".into()));
    }

    #[test]
    fn edit_word_on_screen() {
        // "chưa" + BackSpace, then "nga": the "uw" made up for "chư" never shows up
        let mut e = Engine::new(false);
        e.seed("chư");
        for k in "ng".chars() {
            e.feed(k);
        }
        assert_eq!(e.feed('a'), (0, "a".into()));
        assert_eq!(e.undo(), None); // "chưng" is just one letter less
        e.seed("chư");
        e.feed('a');
        assert_eq!(e.feed('s'), (2, "ứa".into()));
        assert_eq!(e.feed('d'), (2, "ưasd".into())); // "chưasd"
        assert_eq!(e.undo(), Some((4, "ứa".into()))); // back to "chứa"
        e.seed("tiế");
        assert_eq!(e.feed('q'), (0, "q".into()));
        e.seed("tiế");
        assert_eq!(e.feed('n'), (0, "n".into()));
        assert_eq!(e.feed('g'), (0, "g".into()));
        e.seed("chư");
        assert_eq!(e.undo(), None);
    }

    #[test]
    fn undo_mistyped_key() {
        let mut e = Engine::new(false);
        e.seed("");
        for k in "dduowcj".chars() {
            e.feed(k);
        }
        assert_eq!(e.feed('d'), (4, "dduowcjd".into()));
        assert_eq!(e.undo(), Some((8, "được".into())));
        assert_eq!(e.undo(), None); // ordinary BackSpace now

        e.seed("");
        for k in "khoogn".chars() {
            e.feed(k);
        }
        assert_eq!(e.undo(), None); // "khoog" is just one character less
        e.seed("khoog"); // the daemon re-reads the word after that BackSpace
        assert_eq!(e.undo(), Some((3, "ô".into())));

        e.seed("");
        for k in "tieengsd".chars() {
            e.feed(k);
        }
        assert_eq!(e.undo(), Some((6, "ếng".into())));
        e.seed("tiếng");
        assert_eq!(e.undo(), None);
        e.seed("fix");
        assert_eq!(e.undo(), None);
    }
}

