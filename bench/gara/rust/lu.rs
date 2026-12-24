fn main() {
    let mut input = String::new();
    std::io::Read::read_to_string(&mut std::io::stdin(), &mut input).unwrap();
    let mut it = input.lines();
    let n: usize = it.next().unwrap().trim().parse().unwrap();
    let mut seed: i64 = 2024;
    let mut a = vec![0.0f64; n * n];
    let mut b = vec![0.0f64; n];
    for i in 0..n {
        let mut rs = 0.0;
        for j in 0..n {
            seed = (seed * 1103515245 + 12345) % 2147483648;
            let v = ((seed / 65536 % 1000) as f64) / 1000.0;
            a[i * n + j] = v;
            rs = rs + v;
        }
        a[i * n + i] = a[i * n + i] + n as f64;
        b[i] = rs + n as f64;
    }
    for k in 0..n {
        let mut p = k;
        let mut best = 0.0;
        for i in k..n {
            let v = a[i * n + k].abs();
            if v > best {
                best = v;
                p = i;
            }
        }
        if p != k {
            for j in 0..n {
                a.swap(k * n + j, p * n + j);
            }
            b.swap(k, p);
        }
        let bk = b[k];
        let (top, bottom) = a.split_at_mut((k + 1) * n);
        let pivot_row = &top[k * n..];
        for (ri, row) in bottom.chunks_mut(n).enumerate() {
            let i = k + 1 + ri;
            let f = row[k] / pivot_row[k];
            for j in k..n {
                row[j] = row[j] - f * pivot_row[j];
            }
            b[i] = b[i] - f * bk;
        }
    }
    let mut x = vec![0.0f64; n];
    for i in (0..n).rev() {
        let mut s = b[i];
        for j in i + 1..n {
            s = s - a[i * n + j] * x[j];
        }
        x[i] = s / a[i * n + i];
    }
    let sum: f64 = x.iter().sum();
    println!("{}", (sum * 1000.0) as i64);
}
