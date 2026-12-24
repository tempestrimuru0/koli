
const PUZZLES: [&str; 3] = [
    "800000000003600000070090200050007000000045700000100030001000068008500010090000400",
    "008000400000000078000008000000094060104000000002080000800000000900607001000050040",
    "200500000010000000000000000000090000190062000000080004801900020000007000000051943",
];

fn can_place(b: &[u8; 81], pos: usize, v: u8) -> bool {
    let (r, c) = (pos / 9, pos % 9);
    for i in 0..9 {
        if b[r * 9 + i] == v || b[i * 9 + c] == v {
            return false;
        }
    }
    let (br, bc) = (r / 3 * 3, c / 3 * 3);
    for i in 0..3 {
        for j in 0..3 {
            if b[(br + i) * 9 + bc + j] == v {
                return false;
            }
        }
    }
    true
}

fn solve(b: &mut [u8; 81], pos: usize, tries: &mut u64) -> bool {
    if pos == 81 {
        return true;
    }
    if b[pos] != 0 {
        return solve(b, pos + 1, tries);
    }
    for v in 1..=9u8 {
        *tries += 1;
        if can_place(b, pos, v) {
            b[pos] = v;
            if solve(b, pos + 1, tries) {
                return true;
            }
            b[pos] = 0;
        }
    }
    false
}

fn main() {
    for p in PUZZLES.iter() {
        let mut b = [0u8; 81];
        for (i, ch) in p.bytes().enumerate() {
            b[i] = ch - b'0';
        }
        let mut tries = 0u64;
        let ok = solve(&mut b, 0, &mut tries);
        let digest: u64 = b.iter().enumerate().map(|(i, &v)| v as u64 * ((i * i) as u64 % 13 + 1)).sum();
        println!("{}", ok as i64);
        println!("{}", tries);
        println!("{}", digest);
    }
}
