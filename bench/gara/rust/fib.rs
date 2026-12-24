// Fibonacci ricorsivo ingenuo. Output: fib(40) = 102334155.
fn fib(n: i64) -> i64 {
    if n < 2 {
        n
    } else {
        fib(n - 1) + fib(n - 2)
    }
}

fn main() {
    let mut input = String::new();
    std::io::Read::read_to_string(&mut std::io::stdin(), &mut input).unwrap();
    let mut it = input.lines();
    let n: i64 = it.next().unwrap().trim().parse().unwrap();
    println!("{}", fib(n));
}
