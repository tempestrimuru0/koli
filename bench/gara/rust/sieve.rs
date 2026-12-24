// Crivello di Eratostene fino a 50_000_000. Output: numero di primi <= limite (atteso 3001134).
fn main() {
    let mut input = String::new();
    std::io::Read::read_to_string(&mut std::io::stdin(), &mut input).unwrap();
    let mut it = input.lines();
    let limit: usize = it.next().unwrap().trim().parse().unwrap();
    let mut is_prime = vec![true; limit + 1];
    is_prime[0] = false;
    is_prime[1] = false;

    let mut i = 2usize;
    while i * i <= limit {
        if is_prime[i] {
            let mut j = i * i;
            while j <= limit {
                is_prime[j] = false;
                j += i;
            }
        }
        i += 1;
    }

    let count = is_prime.iter().filter(|&&p| p).count();
    println!("{}", count);
}
