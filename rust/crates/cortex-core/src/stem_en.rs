//! Stemmer Snowball inglés, port fiel de `EnglishStemmer` (snowballstemmer 3.0.1, generado desde english.sbl)
//! tal como está en `template-vault/_brain/scripts/snowball.py`. Sin dependencias.
//!
//! El port conserva el estado del original (`cursor`, `limit`, `limit_backward`, `bra`, `ket`, `p1`, `p2`) y el
//! orden de las etapas: excepciones, preludio, regiones R1/R2 y pasos 1a, 1b, 1c, 2, 3, 4, 5 y postludio.

/// Entrada de una tabla `among`: cadena y resultado (el índice de sub-cadena del original no hace falta,
/// porque se busca siempre la coincidencia más larga y ninguna entrada tiene método asociado).
type Among = (&'static str, i32);

const A_0: &[Among] = &[
    ("arsen", -1),
    ("commun", -1),
    ("emerg", -1),
    ("gener", -1),
    ("later", -1),
    ("organ", -1),
    ("past", -1),
    ("univers", -1),
];
const A_1: &[Among] = &[("'", 1), ("'s'", 1), ("'s", 1)];
const A_2: &[Among] = &[
    ("ied", 2),
    ("s", 3),
    ("ies", 2),
    ("sses", 1),
    ("ss", -1),
    ("us", -1),
];
const A_3: &[Among] = &[("succ", 1), ("proc", 1), ("exc", 1)];
const A_4: &[Among] = &[
    ("even", 2),
    ("cann", 2),
    ("inn", 2),
    ("earr", 2),
    ("herr", 2),
    ("out", 2),
    ("y", 1),
];
const A_5: &[Among] = &[
    ("", -1),
    ("ed", 2),
    ("eed", 1),
    ("ing", 3),
    ("edly", 2),
    ("eedly", 1),
    ("ingly", 2),
];
const A_6: &[Among] = &[
    ("", 3),
    ("bb", 2),
    ("dd", 2),
    ("ff", 2),
    ("gg", 2),
    ("bl", 1),
    ("mm", 2),
    ("nn", 2),
    ("pp", 2),
    ("rr", 2),
    ("at", 1),
    ("tt", 2),
    ("iz", 1),
];
const A_7: &[Among] = &[
    ("anci", 3),
    ("enci", 2),
    ("ogi", 14),
    ("li", 16),
    ("bli", 12),
    ("abli", 4),
    ("alli", 8),
    ("fulli", 9),
    ("lessli", 15),
    ("ousli", 10),
    ("entli", 5),
    ("aliti", 8),
    ("biliti", 12),
    ("iviti", 11),
    ("tional", 1),
    ("ational", 7),
    ("alism", 8),
    ("ation", 7),
    ("ization", 6),
    ("izer", 6),
    ("ator", 7),
    ("iveness", 11),
    ("fulness", 9),
    ("ousness", 10),
    ("ogist", 13),
];
const A_8: &[Among] = &[
    ("icate", 4),
    ("ative", 6),
    ("alize", 3),
    ("iciti", 4),
    ("ical", 4),
    ("tional", 1),
    ("ational", 2),
    ("ful", 5),
    ("ness", 5),
];
const A_9: &[Among] = &[
    ("ic", 1),
    ("ance", 1),
    ("ence", 1),
    ("able", 1),
    ("ible", 1),
    ("ate", 1),
    ("ive", 1),
    ("ize", 1),
    ("iti", 1),
    ("al", 1),
    ("ism", 1),
    ("ion", 2),
    ("er", 1),
    ("ous", 1),
    ("ant", 1),
    ("ent", 1),
    ("ment", 1),
    ("ement", 1),
];
const A_10: &[Among] = &[("e", 1), ("l", 2)];
const A_11: &[Among] = &[
    ("andes", -1),
    ("atlas", -1),
    ("bias", -1),
    ("cosmos", -1),
    ("early", 5),
    ("gently", 3),
    ("howe", -1),
    ("idly", 2),
    ("news", -1),
    ("only", 6),
    ("singly", 7),
    ("skies", 1),
    ("sky", -1),
    ("ugly", 4),
];

fn g_v(c: char) -> bool {
    matches!(c, 'a' | 'e' | 'i' | 'o' | 'u' | 'y')
}
fn g_v_wxy(c: char) -> bool {
    matches!(c, 'a' | 'e' | 'i' | 'o' | 'u' | 'y' | 'w' | 'x' | 'Y')
}
fn g_aeo(c: char) -> bool {
    matches!(c, 'a' | 'e' | 'o')
}
fn g_valid_li(c: char) -> bool {
    matches!(c, 'c' | 'd' | 'e' | 'g' | 'h' | 'k' | 'm' | 'n' | 'r' | 't')
}

/// Estado del stemmer (`BaseStemmer` de Python): la palabra como code points y los cursores.
struct Stemmer {
    cur: Vec<char>,
    cursor: usize,
    limit: usize,
    limit_backward: usize,
    bra: usize,
    ket: usize,
    p1: usize,
    p2: usize,
    y_found: bool,
}

impl Stemmer {
    fn new(word: &str) -> Self {
        let cur: Vec<char> = word.chars().collect();
        let limit = cur.len();
        Stemmer {
            cur,
            cursor: 0,
            limit,
            limit_backward: 0,
            bra: 0,
            ket: limit,
            p1: 0,
            p2: 0,
            y_found: false,
        }
    }

    fn in_grouping(&mut self, g: fn(char) -> bool) -> bool {
        if self.cursor >= self.limit || !g(self.cur[self.cursor]) {
            return false;
        }
        self.cursor += 1;
        true
    }

    fn go_in_grouping(&mut self, g: fn(char) -> bool) -> bool {
        while self.cursor < self.limit {
            if !g(self.cur[self.cursor]) {
                return true;
            }
            self.cursor += 1;
        }
        false
    }

    fn in_grouping_b(&mut self, g: fn(char) -> bool) -> bool {
        if self.cursor <= self.limit_backward || !g(self.cur[self.cursor - 1]) {
            return false;
        }
        self.cursor -= 1;
        true
    }

    fn out_grouping_b(&mut self, g: fn(char) -> bool) -> bool {
        if self.cursor <= self.limit_backward || g(self.cur[self.cursor - 1]) {
            return false;
        }
        self.cursor -= 1;
        true
    }

    fn go_out_grouping(&mut self, g: fn(char) -> bool) -> bool {
        while self.cursor < self.limit {
            if g(self.cur[self.cursor]) {
                return true;
            }
            self.cursor += 1;
        }
        false
    }

    fn go_out_grouping_b(&mut self, g: fn(char) -> bool) -> bool {
        while self.cursor > self.limit_backward {
            if g(self.cur[self.cursor - 1]) {
                return true;
            }
            self.cursor -= 1;
        }
        false
    }

    fn eq_s(&mut self, s: &str) -> bool {
        let n = s.len();
        if self.limit - self.cursor < n || !self.matches_at(self.cursor, s) {
            return false;
        }
        self.cursor += n;
        true
    }

    fn eq_s_b(&mut self, s: &str) -> bool {
        let n = s.len();
        if self.cursor - self.limit_backward < n || !self.matches_at(self.cursor - n, s) {
            return false;
        }
        self.cursor -= n;
        true
    }

    /// `s` (ASCII) coincide con `cur[start..]`.
    fn matches_at(&self, start: usize, s: &str) -> bool {
        s.bytes()
            .enumerate()
            .all(|(i, b)| self.cur[start + i] == b as char)
    }

    /// `find_among`: la clave más larga que es prefijo de lo que queda; mueve el cursor tras ella. 0 si ninguna.
    fn find_among(&mut self, v: &[Among]) -> i32 {
        let mut best: Option<&Among> = None;
        for a in v {
            let n = a.0.len();
            if self.cursor + n <= self.limit
                && self.matches_at(self.cursor, a.0)
                && best.is_none_or(|b| n > b.0.len())
            {
                best = Some(a);
            }
        }
        match best {
            Some(a) => {
                self.cursor += a.0.len();
                a.1
            }
            None => 0,
        }
    }

    /// `find_among_b`: la clave más larga que es sufijo de `cur[limit_backward..cursor]`; mueve el cursor antes de ella.
    fn find_among_b(&mut self, v: &[Among]) -> i32 {
        let mut best: Option<&Among> = None;
        for a in v {
            let n = a.0.len();
            if self.cursor - self.limit_backward >= n
                && self.matches_at(self.cursor - n, a.0)
                && best.is_none_or(|b| n > b.0.len())
            {
                best = Some(a);
            }
        }
        match best {
            Some(a) => {
                self.cursor -= a.0.len();
                a.1
            }
            None => 0,
        }
    }

    /// `replace_s` + `slice_from` sobre `[bra, ket)`.
    fn slice_from(&mut self, s: &str) {
        let (c_bra, c_ket) = (self.bra, self.ket);
        let new: Vec<char> = s.chars().collect();
        let old_len = c_ket - c_bra;
        let new_len = new.len();
        self.cur.splice(c_bra..c_ket, new);
        self.limit = self.limit + new_len - old_len;
        if self.cursor >= c_ket {
            self.cursor = self.cursor + new_len - old_len;
        } else if self.cursor > c_bra {
            self.cursor = c_bra;
        }
    }

    fn slice_del(&mut self) {
        self.slice_from("");
    }

    fn r1(&self) -> bool {
        self.p1 <= self.cursor
    }

    fn r2(&self) -> bool {
        self.p2 <= self.cursor
    }

    fn prelude(&mut self) {
        self.y_found = false;
        let v1 = self.cursor;
        self.bra = self.cursor;
        if self.eq_s("'") {
            self.ket = self.cursor;
            self.slice_del();
        }
        self.cursor = v1;
        let v2 = self.cursor;
        self.bra = self.cursor;
        if self.eq_s("y") {
            self.ket = self.cursor;
            self.slice_from("Y");
            self.y_found = true;
        }
        self.cursor = v2;
        let v3 = self.cursor;
        loop {
            let v4 = self.cursor;
            let mut found = false;
            loop {
                let v5 = self.cursor;
                if self.in_grouping(g_v) {
                    self.bra = self.cursor;
                    if self.eq_s("y") {
                        self.ket = self.cursor;
                        self.cursor = v5;
                        found = true;
                        break;
                    }
                }
                self.cursor = v5;
                if self.cursor >= self.limit {
                    break;
                }
                self.cursor += 1;
            }
            if !found {
                self.cursor = v4;
                break;
            }
            self.slice_from("Y");
            self.y_found = true;
        }
        self.cursor = v3;
    }

    fn mark_regions(&mut self) {
        self.p1 = self.limit;
        self.p2 = self.limit;
        let v1 = self.cursor;
        'done: {
            if self.find_among(A_0) == 0 {
                self.cursor = v1;
                if !self.go_out_grouping(g_v) {
                    break 'done;
                }
                self.cursor += 1;
                if !self.go_in_grouping(g_v) {
                    break 'done;
                }
                self.cursor += 1;
            }
            self.p1 = self.cursor;
            if !self.go_out_grouping(g_v) {
                break 'done;
            }
            self.cursor += 1;
            if !self.go_in_grouping(g_v) {
                break 'done;
            }
            self.cursor += 1;
            self.p2 = self.cursor;
        }
        self.cursor = v1;
    }

    fn shortv(&mut self) -> bool {
        let v1 = self.limit - self.cursor;
        if self.out_grouping_b(g_v_wxy) && self.in_grouping_b(g_v) && self.out_grouping_b(g_v) {
            return true;
        }
        self.cursor = self.limit - v1;
        if self.out_grouping_b(g_v) && self.in_grouping_b(g_v) && self.cursor <= self.limit_backward
        {
            return true;
        }
        self.cursor = self.limit - v1;
        self.eq_s_b("past")
    }

    fn step_1a(&mut self) {
        let v1 = self.limit - self.cursor;
        self.ket = self.cursor;
        if self.find_among_b(A_1) == 0 {
            self.cursor = self.limit - v1;
        } else {
            self.bra = self.cursor;
            self.slice_del();
        }
        self.ket = self.cursor;
        let among = self.find_among_b(A_2);
        if among == 0 {
            return;
        }
        self.bra = self.cursor;
        match among {
            1 => self.slice_from("ss"),
            2 => {
                let v2 = self.limit - self.cursor;
                if self.cursor >= self.limit_backward + 2 {
                    self.cursor -= 2;
                    self.slice_from("i");
                } else {
                    self.cursor = self.limit - v2;
                    self.slice_from("ie");
                }
            }
            3 => {
                if self.cursor <= self.limit_backward {
                    return;
                }
                self.cursor -= 1;
                if !self.go_out_grouping_b(g_v) {
                    return;
                }
                self.cursor -= 1;
                self.slice_del();
            }
            _ => {}
        }
    }

    fn step_1b(&mut self) {
        self.ket = self.cursor;
        let mut among = self.find_among_b(A_5);
        self.bra = self.cursor;
        let v1 = self.limit - self.cursor;
        // Rama 1: lab0 (terminar) o lab1 (continuar con la eliminación).
        'lab1: {
            match among {
                1 => {
                    let v2 = self.limit - self.cursor;
                    let v3 = self.limit - self.cursor;
                    let exceptional =
                        self.find_among_b(A_3) != 0 && self.cursor <= self.limit_backward;
                    if !exceptional {
                        self.cursor = self.limit - v3;
                        if self.r1() {
                            self.slice_from("ee");
                        }
                    }
                    // Python puede dejar el cursor negativo aquí; no se lee antes de que `stem` lo reinicie.
                    self.cursor = self.limit.saturating_sub(v2);
                }
                2 => break 'lab1,
                3 => {
                    among = self.find_among_b(A_4);
                    if among == 0 {
                        break 'lab1;
                    }
                    if among == 1 {
                        let v4 = self.limit - self.cursor;
                        if !self.out_grouping_b(g_v) || self.cursor > self.limit_backward {
                            break 'lab1;
                        }
                        self.cursor = self.limit - v4;
                        self.bra = self.cursor;
                        self.slice_from("ie");
                    } else if self.cursor > self.limit_backward {
                        break 'lab1;
                    }
                }
                _ => {}
            }
            return;
        }
        self.cursor = self.limit - v1;
        let v5 = self.limit - self.cursor;
        if !self.go_out_grouping_b(g_v) {
            return;
        }
        self.cursor -= 1;
        self.cursor = self.limit - v5;
        self.slice_del();
        self.ket = self.cursor;
        self.bra = self.cursor;
        let v6 = self.limit - self.cursor;
        match self.find_among_b(A_6) {
            1 => {
                self.slice_from("e");
                return;
            }
            2 => {
                let v7 = self.limit - self.cursor;
                if self.in_grouping_b(g_aeo) && self.cursor <= self.limit_backward {
                    return;
                }
                self.cursor = self.limit - v7;
            }
            _ => {
                if self.cursor != self.p1 {
                    return;
                }
                let v8 = self.limit - self.cursor;
                if !self.shortv() {
                    return;
                }
                self.cursor = self.limit - v8;
                self.slice_from("e");
                return;
            }
        }
        self.cursor = self.limit - v6;
        self.ket = self.cursor;
        if self.cursor <= self.limit_backward {
            return;
        }
        self.cursor -= 1;
        self.bra = self.cursor;
        self.slice_del();
    }

    fn step_1c(&mut self) {
        self.ket = self.cursor;
        let v1 = self.limit - self.cursor;
        if !self.eq_s_b("y") {
            self.cursor = self.limit - v1;
            if !self.eq_s_b("Y") {
                return;
            }
        }
        self.bra = self.cursor;
        if !self.out_grouping_b(g_v) {
            return;
        }
        if self.cursor <= self.limit_backward {
            return;
        }
        self.slice_from("i");
    }

    fn step_2(&mut self) {
        self.ket = self.cursor;
        let among = self.find_among_b(A_7);
        if among == 0 {
            return;
        }
        self.bra = self.cursor;
        if !self.r1() {
            return;
        }
        match among {
            1 => self.slice_from("tion"),
            2 => self.slice_from("ence"),
            3 => self.slice_from("ance"),
            4 => self.slice_from("able"),
            5 => self.slice_from("ent"),
            6 => self.slice_from("ize"),
            7 => self.slice_from("ate"),
            8 => self.slice_from("al"),
            9 => self.slice_from("ful"),
            10 => self.slice_from("ous"),
            11 => self.slice_from("ive"),
            12 => self.slice_from("ble"),
            13 => self.slice_from("og"),
            14 => {
                if self.eq_s_b("l") {
                    self.slice_from("og");
                }
            }
            15 => self.slice_from("less"),
            _ => {
                if self.in_grouping_b(g_valid_li) {
                    self.slice_del();
                }
            }
        }
    }

    fn step_3(&mut self) {
        self.ket = self.cursor;
        let among = self.find_among_b(A_8);
        if among == 0 {
            return;
        }
        self.bra = self.cursor;
        if !self.r1() {
            return;
        }
        match among {
            1 => self.slice_from("tion"),
            2 => self.slice_from("ate"),
            3 => self.slice_from("al"),
            4 => self.slice_from("ic"),
            5 => self.slice_del(),
            _ => {
                if self.r2() {
                    self.slice_del();
                }
            }
        }
    }

    fn step_4(&mut self) {
        self.ket = self.cursor;
        let among = self.find_among_b(A_9);
        if among == 0 {
            return;
        }
        self.bra = self.cursor;
        if !self.r2() {
            return;
        }
        if among == 1 {
            self.slice_del();
        } else {
            let v1 = self.limit - self.cursor;
            if !self.eq_s_b("s") {
                self.cursor = self.limit - v1;
                if !self.eq_s_b("t") {
                    return;
                }
            }
            self.slice_del();
        }
    }

    fn step_5(&mut self) {
        self.ket = self.cursor;
        let among = self.find_among_b(A_10);
        if among == 0 {
            return;
        }
        self.bra = self.cursor;
        if among == 1 {
            if !self.r2() {
                if !self.r1() {
                    return;
                }
                let v2 = self.limit - self.cursor;
                if self.shortv() {
                    return;
                }
                self.cursor = self.limit - v2;
            }
            self.slice_del();
        } else if self.r2() && self.eq_s_b("l") {
            self.slice_del();
        }
    }

    /// Palabras excepcionales (`exception1`): sólo si la palabra entera coincide. `true` si la trató.
    fn exception1(&mut self) -> bool {
        self.bra = self.cursor;
        let among = self.find_among(A_11);
        if among == 0 {
            return false;
        }
        self.ket = self.cursor;
        if self.cursor < self.limit {
            return false;
        }
        match among {
            1 => self.slice_from("sky"),
            2 => self.slice_from("idl"),
            3 => self.slice_from("gentl"),
            4 => self.slice_from("ugli"),
            5 => self.slice_from("earli"),
            6 => self.slice_from("onli"),
            7 => self.slice_from("singl"),
            _ => {}
        }
        true
    }

    fn postlude(&mut self) {
        if !self.y_found {
            return;
        }
        for c in self.cur.iter_mut() {
            if *c == 'Y' {
                *c = 'y';
            }
        }
    }

    fn stem(&mut self) {
        let v1 = self.cursor;
        if self.exception1() {
            return;
        }
        self.cursor = v1;
        if self.cursor + 3 > self.limit {
            return;
        }
        self.prelude();
        self.mark_regions();
        self.limit_backward = self.cursor;
        self.cursor = self.limit;
        self.step_1a();
        self.cursor = self.limit;
        self.step_1b();
        self.cursor = self.limit;
        self.step_1c();
        self.cursor = self.limit;
        self.step_2();
        self.cursor = self.limit;
        self.step_3();
        self.cursor = self.limit;
        self.step_4();
        self.cursor = self.limit;
        self.step_5();
        self.cursor = self.limit_backward;
        self.postlude();
    }
}

/// Stem Snowball inglés de `word` (Python `snowball.stem_en`).
pub fn stem_en(word: &str) -> String {
    let mut s = Stemmer::new(word);
    s.stem();
    s.cur.into_iter().collect()
}

#[cfg(test)]
mod tests {
    use super::stem_en;

    #[test]
    fn exceptions_and_edges() {
        for (w, s) in [
            ("skis", "skis"),
            ("skies", "sky"),
            ("dying", "die"),
            ("lying", "lie"),
            ("tying", "tie"),
            ("news", "news"),
            ("inning", "inning"),
            ("proceed", "proceed"),
            ("added", "add"),
            ("evening", "evening"),
            ("ab", "ab"),
        ] {
            assert_eq!(stem_en(w), s, "{w}");
        }
    }

    /// Cada par `palabra: stem` de `stems_big.json` (generado con el Python de referencia).
    #[test]
    fn stems_big_match_python() {
        let p = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../fixtures/golden/stems_big.json"
        );
        let d: std::collections::BTreeMap<String, String> =
            serde_json::from_str(&std::fs::read_to_string(p).unwrap()).unwrap();
        assert!(d.len() >= 30000, "only {} words", d.len());
        let bad: Vec<String> = d
            .iter()
            .filter(|(w, s)| stem_en(w) != **s)
            .map(|(w, s)| format!("{w}: rust={} python={s}", stem_en(w)))
            .collect();
        assert!(
            bad.is_empty(),
            "{} differences: {:?}",
            bad.len(),
            &bad[..bad.len().min(40)]
        );
    }
}
