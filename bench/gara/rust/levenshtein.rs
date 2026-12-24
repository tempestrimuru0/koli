fn gen(n: usize, st: &mut i64) -> Vec<u8> {
    let letters = b"abcdefgh";
    (0..n)
        .map(|_| {
            *st = (*st * 1103515245 + 12345) % 2147483648;
            letters[((*st / 65536) % 8) as usize]
        })
        .collect()
}

fn lev(a: &[u8], b: &[u8]) -> usize {
    let m = b.len();
    let mut prev: Vec<usize> = (0..=m).collect();
    let mut cur = vec![0usize; m + 1];
    for i in 1..=a.len() {
        cur[0] = i;
        for j in 1..=m {
            let cost = if a[i - 1] == b[j - 1] { 0 } else { 1 };
            cur[j] = (prev[j] + 1).min(cur[j - 1] + 1).min(prev[j - 1] + cost);
        }
        std::mem::swap(&mut prev, &mut cur);
    }
    prev[m]
}

fn main() {
    let mut input = String::new();
    std::io::Read::read_to_string(&mut std::io::stdin(), &mut input).unwrap();
    let mut it = input.lines();
    let n: usize = it.next().unwrap().trim().parse().unwrap();
    let mut st: i64 = 31337;
    let a = gen(n, &mut st);
    let b = gen(n, &mut st);
    println!("{}", lev(&a, &b));
}
