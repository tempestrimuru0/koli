fn next_val(s: &mut i64) -> i64 {
    *s = (*s * 1103515245 + 12345) % 2147483648;
    let hi = *s / 65536;
    *s = (*s * 1103515245 + 12345) % 2147483648;
    let lo = *s / 65536;
    hi * 32768 + lo
}

fn partition(a: &mut [i64], lo: usize, hi: usize) -> usize {
    let p = a[hi];
    let mut i = lo;
    for j in lo..hi {
        if a[j] < p {
            a.swap(i, j);
            i += 1;
        }
    }
    a.swap(i, hi);
    i
}

fn qsort(a: &mut [i64], lo: usize, hi: usize) {
    if lo < hi {
        let p = partition(a, lo, hi);
        if lo < p {
            qsort(a, lo, p - 1);
        }
        qsort(a, p + 1, hi);
    }
}

fn main() {
    let mut input = String::new();
    std::io::Read::read_to_string(&mut std::io::stdin(), &mut input).unwrap();
    let mut it = input.lines();
    let n: usize = it.next().unwrap().trim().parse().unwrap();
    let mut st: i64 = 2024;
    let mut a: Vec<i64> = (0..n).map(|_| next_val(&mut st)).collect();
    qsort(&mut a, 0, n - 1);
    let ok = a.windows(2).all(|w| w[0] <= w[1]);
    let sum: i64 = a.iter().sum();
    println!("{}", ok as i64);
    println!("{}", sum);
    println!("{}", a[0]);
    println!("{}", a[n / 2]);
    println!("{}", a[n - 1]);
}
