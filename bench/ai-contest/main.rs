use std::io::{self, Read, Write};

const NC: usize = 26 * 5000;
const UNV: u32 = u32::MAX;
const E_SYN: u8 = 1;
const E_CYC: u8 = 2;
const E_DIV: u8 = 4;

#[derive(Clone, Copy)]
struct Rect {
    c1: u32,
    r1: u32,
    c2: u32,
    r2: u32,
}

#[derive(Clone, Copy)]
enum Op {
    Num(i64),
    Cell(u32),
    Agg(u8, u32),
    Neg,
    Add,
    Sub,
    Mul,
    Div,
}

#[derive(Clone, Copy)]
struct Frame {
    v: u32,
    ri: u32,
    col: u32,
    row: u32,
}

fn is_ws(c: u8) -> bool {
    c == b' ' || c == b'\t' || c == b'\r'
}

struct St<'a> {
    s: &'a [u8],
    pos: usize,
    ops: Vec<Op>,
    rects: Vec<Rect>,
}

impl<'a> St<'a> {
    fn ws(&mut self) {
        while self.pos < self.s.len() && is_ws(self.s[self.pos]) {
            self.pos += 1;
        }
    }

    fn peek(&mut self) -> u8 {
        self.ws();
        if self.pos < self.s.len() {
            self.s[self.pos]
        } else {
            0
        }
    }

    // Cella: una maiuscola + riga 1..5000 senza zeri iniziali. Ritorna (colonna, riga 0-based).
    fn parse_cell(&mut self) -> Option<(u32, u32)> {
        self.ws();
        let s = self.s;
        let p = self.pos;
        if p >= s.len() || !s[p].is_ascii_uppercase() {
            return None;
        }
        let col = (s[p] - b'A') as u32;
        let mut q = p + 1;
        if q >= s.len() || !s[q].is_ascii_digit() || s[q] == b'0' {
            return None;
        }
        let mut row: u32 = 0;
        while q < s.len() && s[q].is_ascii_digit() {
            if q - p > 5 {
                return None;
            }
            row = row * 10 + (s[q] - b'0') as u32;
            q += 1;
        }
        if row > 5000 {
            return None;
        }
        self.pos = q;
        Some((col, row - 1))
    }

    fn primary(&mut self) -> bool {
        let c = self.peek();
        if c == b'(' {
            self.pos += 1;
            if !self.expr() {
                return false;
            }
            if self.peek() != b')' {
                return false;
            }
            self.pos += 1;
            true
        } else if c.is_ascii_digit() {
            let mut v: i64 = 0;
            let mut n = 0;
            while self.pos < self.s.len() && self.s[self.pos].is_ascii_digit() {
                n += 1;
                if n > 15 {
                    return false;
                }
                v = v * 10 + (self.s[self.pos] - b'0') as i64;
                self.pos += 1;
            }
            self.ops.push(Op::Num(v));
            true
        } else if c.is_ascii_uppercase() {
            let s = self.s;
            let p = self.pos;
            if p + 1 < s.len() && s[p + 1].is_ascii_digit() {
                let (col, row) = match self.parse_cell() {
                    Some(x) => x,
                    None => return false,
                };
                let ri = self.rects.len() as u32;
                self.rects.push(Rect { c1: col, r1: row, c2: col, r2: row });
                self.ops.push(Op::Cell(ri));
                true
            } else {
                let mut q = p;
                while q < s.len() && s[q].is_ascii_uppercase() {
                    q += 1;
                }
                let name = &s[p..q];
                let kind: u8 = if name == &b"SUM"[..] {
                    0
                } else if name == &b"MIN"[..] {
                    1
                } else if name == &b"MAX"[..] {
                    2
                } else {
                    return false;
                };
                self.pos = q;
                if self.peek() != b'(' {
                    return false;
                }
                self.pos += 1;
                let a = match self.parse_cell() {
                    Some(x) => x,
                    None => return false,
                };
                if self.peek() != b':' {
                    return false;
                }
                self.pos += 1;
                let b = match self.parse_cell() {
                    Some(x) => x,
                    None => return false,
                };
                if self.peek() != b')' {
                    return false;
                }
                self.pos += 1;
                if a.0 > b.0 || a.1 > b.1 {
                    return false;
                }
                let ri = self.rects.len() as u32;
                self.rects.push(Rect { c1: a.0, r1: a.1, c2: b.0, r2: b.1 });
                self.ops.push(Op::Agg(kind, ri));
                true
            }
        } else {
            false
        }
    }

    fn unary(&mut self) -> bool {
        let mut neg = false;
        while self.peek() == b'-' {
            self.pos += 1;
            neg = !neg;
        }
        if !self.primary() {
            return false;
        }
        if neg {
            self.ops.push(Op::Neg);
        }
        true
    }

    fn term(&mut self) -> bool {
        if !self.unary() {
            return false;
        }
        loop {
            match self.peek() {
                b'*' => {
                    self.pos += 1;
                    if !self.unary() {
                        return false;
                    }
                    self.ops.push(Op::Mul);
                }
                b'/' => {
                    self.pos += 1;
                    if !self.unary() {
                        return false;
                    }
                    self.ops.push(Op::Div);
                }
                _ => return true,
            }
        }
    }

    fn expr(&mut self) -> bool {
        if !self.term() {
            return false;
        }
        loop {
            match self.peek() {
                b'+' => {
                    self.pos += 1;
                    if !self.term() {
                        return false;
                    }
                    self.ops.push(Op::Add);
                }
                b'-' => {
                    self.pos += 1;
                    if !self.term() {
                        return false;
                    }
                    self.ops.push(Op::Sub);
                }
                _ => return true,
            }
        }
    }
}

fn parse_formula(st: &mut St) -> bool {
    if !st.expr() {
        return false;
    }
    st.ws();
    st.pos == st.s.len()
}

fn eval(
    ops: &[Op],
    rects: &[Rect],
    defined: &[bool],
    val: &[i64],
    stk: &mut Vec<i64>,
) -> (i64, bool) {
    stk.clear();
    let mut div = false;
    for op in ops {
        match *op {
            Op::Num(x) => stk.push(x),
            Op::Cell(ri) => {
                let r = rects[ri as usize];
                let w = (r.c1 * 5000 + r.r1) as usize;
                stk.push(if defined[w] { val[w] } else { 0 });
            }
            Op::Agg(k, ri) => {
                let r = rects[ri as usize];
                let mut acc: i64 = match k {
                    0 => 0,
                    1 => i64::MAX,
                    _ => i64::MIN,
                };
                for c in r.c1..=r.c2 {
                    for rr in r.r1..=r.r2 {
                        let w = (c * 5000 + rr) as usize;
                        let x = if defined[w] { val[w] } else { 0 };
                        acc = match k {
                            0 => acc.wrapping_add(x),
                            1 => acc.min(x),
                            _ => acc.max(x),
                        };
                    }
                }
                stk.push(acc);
            }
            Op::Neg => {
                if let Some(t) = stk.last_mut() {
                    *t = t.wrapping_neg();
                }
            }
            Op::Add | Op::Sub | Op::Mul | Op::Div => {
                let b = stk.pop().unwrap_or(0);
                let a = stk.pop().unwrap_or(0);
                let r = match *op {
                    Op::Add => a.wrapping_add(b),
                    Op::Sub => a.wrapping_sub(b),
                    Op::Mul => a.wrapping_mul(b),
                    _ => {
                        if b == 0 {
                            div = true;
                            0
                        } else {
                            a.wrapping_div(b)
                        }
                    }
                };
                stk.push(r);
            }
        }
    }
    (stk.pop().unwrap_or(0), div)
}

fn visit(
    v: usize,
    idx: &mut [u32],
    low: &mut [u32],
    onstk: &mut [bool],
    counter: &mut u32,
    tstack: &mut Vec<u32>,
    call: &mut Vec<Frame>,
    rs: &[u32],
    re: &[u32],
    rects: &[Rect],
) {
    idx[v] = *counter;
    low[v] = *counter;
    *counter += 1;
    tstack.push(v as u32);
    onstk[v] = true;
    let ri = rs[v];
    let (col, row) = if ri < re[v] {
        (rects[ri as usize].c1, rects[ri as usize].r1)
    } else {
        (0, 0)
    };
    call.push(Frame { v: v as u32, ri, col, row });
}

fn run() {
    let mut buf = Vec::new();
    io::stdin().read_to_end(&mut buf).unwrap();
    let bs: &[u8] = &buf;
    let n = bs.len();

    // Righe non vuote, senza spazi/\r ai bordi.
    let mut lines: Vec<(usize, usize)> = Vec::new();
    let mut i = 0;
    while i < n {
        let start = i;
        while i < n && bs[i] != b'\n' {
            i += 1;
        }
        let (mut a, mut b) = (start, i);
        while a < b && is_ws(bs[a]) {
            a += 1;
        }
        while b > a && is_ws(bs[b - 1]) {
            b -= 1;
        }
        if a < b {
            lines.push((a, b));
        }
        i += 1;
    }
    if lines.is_empty() {
        return;
    }

    let (ha, hb) = lines[0];
    let nums: Vec<usize> = bs[ha..hb]
        .split(|&c| c == b' ' || c == b'\t')
        .filter(|t| !t.is_empty())
        .map(|t| t.iter().fold(0usize, |acc, &c| acc.wrapping_mul(10).wrapping_add(c.wrapping_sub(b'0') as usize)))
        .collect();
    let nn = nums.get(0).copied().unwrap_or(0);
    let qq = nums.get(1).copied().unwrap_or(0);

    let mut st = St {
        s: &bs[0..0],
        pos: 0,
        ops: Vec::new(),
        rects: Vec::new(),
    };

    // Ultima definizione vince: salvo solo la sorgente della formula per cella.
    let mut fsrc: Vec<(usize, usize)> = vec![(usize::MAX, 0); NC];
    let def_end = (1 + nn).min(lines.len());
    for &(a, b) in &lines[1..def_end] {
        st.s = &bs[a..b];
        st.pos = 0;
        if let Some((c, r)) = st.parse_cell() {
            st.ws();
            if st.pos < st.s.len() && st.s[st.pos] == b'=' {
                fsrc[c as usize * 5000 + r as usize] = (a + st.pos + 1, b);
            }
        }
    }

    let mut defined = vec![false; NC];
    let mut syn = vec![false; NC];
    let mut os = vec![0u32; NC];
    let mut oe = vec![0u32; NC];
    let mut rs = vec![0u32; NC];
    let mut re = vec![0u32; NC];
    for c in 0..NC {
        let (x, y) = fsrc[c];
        if x == usize::MAX {
            continue;
        }
        defined[c] = true;
        st.s = &bs[x..y];
        st.pos = 0;
        let os0 = st.ops.len();
        let rs0 = st.rects.len();
        let ok = parse_formula(&mut st);
        if !ok {
            st.ops.truncate(os0);
            st.rects.truncate(rs0);
            syn[c] = true;
        }
        os[c] = os0 as u32;
        oe[c] = st.ops.len() as u32;
        rs[c] = rs0 as u32;
        re[c] = st.rects.len() as u32;
    }
    let ops = std::mem::take(&mut st.ops);
    let rects = std::mem::take(&mut st.rects);

    // Tarjan iterativo con archi lazy sui rettangoli.
    let mut idx = vec![UNV; NC];
    let mut low = vec![0u32; NC];
    let mut onstk = vec![false; NC];
    let mut agg = vec![0u8; NC];
    let mut selfl = vec![false; NC];
    let mut mask = vec![0u8; NC];
    let mut val = vec![0i64; NC];
    let mut counter: u32 = 0;
    let mut tstack: Vec<u32> = Vec::new();
    let mut call: Vec<Frame> = Vec::new();
    let mut members: Vec<usize> = Vec::new();
    let mut stk: Vec<i64> = Vec::with_capacity(64);

    for s in 0..NC {
        if !defined[s] || idx[s] != UNV {
            continue;
        }
        visit(s, &mut idx, &mut low, &mut onstk, &mut counter, &mut tstack, &mut call, &rs, &re, &rects);
        while !call.is_empty() {
            let top = call.len() - 1;
            let mut fr = call[top];
            let v = fr.v as usize;
            let rend = re[v];
            let mut next = UNV;
            while fr.ri < rend {
                let r = rects[fr.ri as usize];
                if fr.col > r.c2 {
                    fr.ri += 1;
                    if fr.ri < rend {
                        let r2 = rects[fr.ri as usize];
                        fr.col = r2.c1;
                        fr.row = r2.r1;
                    }
                    continue;
                }
                let w = fr.col * 5000 + fr.row;
                fr.row += 1;
                if fr.row > r.r2 {
                    fr.row = r.r1;
                    fr.col += 1;
                }
                if defined[w as usize] {
                    next = w;
                    break;
                }
            }
            call[top] = fr;

            if next != UNV {
                let w = next as usize;
                if idx[w] == UNV {
                    visit(w, &mut idx, &mut low, &mut onstk, &mut counter, &mut tstack, &mut call, &rs, &re, &rects);
                } else if onstk[w] {
                    if idx[w] < low[v] {
                        low[v] = idx[w];
                    }
                    if w == v {
                        selfl[v] = true;
                    }
                } else {
                    agg[v] |= mask[w];
                }
            } else {
                call.pop();
                if low[v] == idx[v] {
                    members.clear();
                    loop {
                        let x = tstack.pop().unwrap() as usize;
                        onstk[x] = false;
                        members.push(x);
                        if x == v {
                            break;
                        }
                    }
                    if members.len() == 1 && !selfl[v] {
                        if syn[v] {
                            mask[v] = E_SYN;
                            val[v] = 0;
                        } else {
                            let (x, d) = eval(
                                &ops[os[v] as usize..oe[v] as usize],
                                &rects,
                                &defined,
                                &val,
                                &mut stk,
                            );
                            let mut m = agg[v];
                            if d {
                                m |= E_DIV;
                            }
                            mask[v] = m;
                            val[v] = if m == 0 { x } else { 0 };
                        }
                    } else {
                        for &x in members.iter() {
                            mask[x] = E_CYC | agg[x];
                            val[x] = 0;
                        }
                    }
                }
                if let Some(p) = call.last() {
                    let p = p.v as usize;
                    if low[v] < low[p] {
                        low[p] = low[v];
                    }
                    if !onstk[v] {
                        agg[p] |= mask[v];
                    }
                }
            }
        }
    }

    let mut total: i64 = 0;
    let mut ecount: i64 = 0;
    for c in 0..NC {
        if defined[c] {
            if mask[c] != 0 {
                ecount += 1;
            } else {
                total = total.wrapping_add(val[c]);
            }
        }
    }

    let mut out = String::with_capacity(qq * 16 + 32);
    let q_start = def_end;
    let q_end = (q_start + qq).min(lines.len());
    for &(a, b) in &lines[q_start..q_end] {
        st.s = &bs[a..b];
        st.pos = 0;
        let parsed = st.parse_cell();
        let valid = match parsed {
            Some(_) => {
                st.ws();
                st.pos == st.s.len()
            }
            None => false,
        };
        if !valid {
            out.push_str(&String::from_utf8_lossy(&bs[a..b]));
            out.push_str(": #SYNTAX\n");
            continue;
        }
        let (col, row) = parsed.unwrap();
        let w = col as usize * 5000 + row as usize;
        out.push(char::from(b'A' + col as u8));
        out.push_str(&(row + 1).to_string());
        out.push_str(": ");
        if !defined[w] {
            out.push('0');
        } else if mask[w] & E_SYN != 0 {
            out.push_str("#SYNTAX");
        } else if mask[w] & E_CYC != 0 {
            out.push_str("#CYCLE");
        } else if mask[w] & E_DIV != 0 {
            out.push_str("#DIV");
        } else {
            out.push_str(&val[w].to_string());
        }
        out.push('\n');
    }
    out.push_str(&format!("TOTAL {} {}\n", total, ecount));

    let stdout = io::stdout();
    let mut lock = stdout.lock();
    lock.write_all(out.as_bytes()).unwrap();
    lock.flush().unwrap();
}

fn main() {
    let h = std::thread::Builder::new()
        .stack_size(512 * 1024 * 1024)
        .spawn(run)
        .unwrap();
    h.join().unwrap();
}
