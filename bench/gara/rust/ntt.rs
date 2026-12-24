const P: i64 = 998244353;

fn pow_mod(mut b: i64, mut e: i64) -> i64 {
    let mut r = 1;
    b %= P;
    while e > 0 {
        if e & 1 == 1 {
            r = r * b % P;
        }
        b = b * b % P;
        e >>= 1;
    }
    r
}

fn ntt(a: &mut [i64], invert: bool) {
    let n = a.len();
    let mut j = 0usize;
    for i in 1..n {
        let mut bit = n >> 1;
        while j & bit != 0 {
            j ^= bit;
            bit >>= 1;
        }
        j ^= bit;
        if i < j {
            a.swap(i, j);
        }
    }
    let mut length = 2usize;
    while length <= n {
        let mut w = pow_mod(3, (P - 1) / length as i64);
        if invert {
            w = pow_mod(w, P - 2);
        }
        let half = length / 2;
        for start in (0..n).step_by(length) {
            let mut wn = 1i64;
            for k in 0..half {
                let u = a[start + k];
                let v = a[start + k + half] * wn % P;
                a[start + k] = (u + v) % P;
                a[start + k + half] = (u - v + P) % P;
                wn = wn * w % P;
            }
        }
        length <<= 1;
    }
    if invert {
        let ninv = pow_mod(n as i64, P - 2);
        for x in a.iter_mut() {
            *x = *x * ninv % P;
        }
    }
}

fn main() {
    let mut input = String::new();
    std::io::Read::read_to_string(&mut std::io::stdin(), &mut input).unwrap();
    let mut it = input.lines();
    let n: usize = it.next().unwrap().trim().parse().unwrap();
    let mut seed: i64 = 77;
    let mut a = vec![0i64; n];
    for x in a.iter_mut() {
        seed = (seed * 1103515245 + 12345) % 2147483648;
        let hi = seed / 65536;
        seed = (seed * 1103515245 + 12345) % 2147483648;
        let lo = seed / 65536;
        *x = (hi * 32768 + lo) % P;
    }
    let orig = a.clone();
    ntt(&mut a, false);
    let checksum = a.iter().fold(0i64, |c, &x| (c + x) % 1000000007);
    ntt(&mut a, true);
    let bad = a.iter().zip(&orig).filter(|(x, y)| x != y).count();
    println!("{}\n{}", bad, checksum);
}
