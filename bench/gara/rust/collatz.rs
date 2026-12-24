// Numero sotto 3_000_000 con la catena di Collatz più lunga (conteggio passi fino a 1).
// Output: il numero di partenza con la catena più lunga.
fn steps(mut n: i64) -> u32 {
    let mut s = 0u32;
    while n != 1 {
        n = if n % 2 == 0 { n / 2 } else { 3 * n + 1 };
        s += 1;
    }
    s
}

fn main() {
    let mut input = String::new();
    std::io::Read::read_to_string(&mut std::io::stdin(), &mut input).unwrap();
    let mut it = input.lines();
    let limit: i64 = it.next().unwrap().trim().parse().unwrap();
    let mut best_start = 1i64;
    let mut best_len = 0u32;
    for start in 1..limit {
        let len = steps(start);
        if len > best_len {
            best_len = len;
            best_start = start;
        }
    }
    println!("{}", best_start);
}
