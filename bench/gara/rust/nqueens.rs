fn solve(row: usize, n: usize, cols: &mut [bool], d1: &mut [bool], d2: &mut [bool]) -> u64 {
    if row == n {
        return 1;
    }
    let mut count = 0;
    for c in 0..n {
        let a = row + c;
        let b = row + n - c - 1;
        if !cols[c] && !d1[a] && !d2[b] {
            cols[c] = true;
            d1[a] = true;
            d2[b] = true;
            count += solve(row + 1, n, cols, d1, d2);
            cols[c] = false;
            d1[a] = false;
            d2[b] = false;
        }
    }
    count
}

fn main() {
    let mut input = String::new();
    std::io::Read::read_to_string(&mut std::io::stdin(), &mut input).unwrap();
    let mut it = input.lines();
    let n: usize = it.next().unwrap().trim().parse().unwrap();
    let reps: i32 = it.next().unwrap().trim().parse().unwrap();
    let mut res = 0;
    for _ in 0..reps {
        let mut cols = vec![false; n];
        let mut d1 = vec![false; 2 * n];
        let mut d2 = vec![false; 2 * n];
        res = solve(0, n, &mut cols, &mut d1, &mut d2);
    }
    println!("{}", res);
}
