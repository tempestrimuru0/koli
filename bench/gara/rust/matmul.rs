// Prodotto di matrici f64 512x512 in Vec piatto, ordine i-k-j.
// Valori iniziali: a[i][j] = (i*j) % 7, b[i][j] = (i + 2*j) % 5 (interi esatti in f64).
// Output: somma degli elementi di C troncata a i64.
fn main() {
    let mut input = String::new();
    std::io::Read::read_to_string(&mut std::io::stdin(), &mut input).unwrap();
    let mut it = input.lines();
    let n: usize = it.next().unwrap().trim().parse().unwrap();
    let mut a = vec![0.0f64; n * n];
    let mut b = vec![0.0f64; n * n];
    let mut c = vec![0.0f64; n * n];

    for i in 0..n {
        for j in 0..n {
            a[i * n + j] = ((i * j) % 7) as f64;
            b[i * n + j] = ((i + 2 * j) % 5) as f64;
        }
    }

    for i in 0..n {
        for k in 0..n {
            let aik = a[i * n + k];
            for j in 0..n {
                c[i * n + j] += aik * b[k * n + j];
            }
        }
    }

    let sum: f64 = c.iter().sum();
    println!("{}", sum as i64);
}
