fn hash(s: &[u8]) -> usize {
    let mut h: u64 = 0;
    for &c in s {
        h = (h * 31 + c as u64) % 1000000007;
    }
    h as usize
}

fn main() {
    let mut input = String::new();
    std::io::Read::read_to_string(&mut std::io::stdin(), &mut input).unwrap();
    let mut it = input.lines();
    let n: usize = it.next().unwrap().trim().parse().unwrap();
    let bases = b"ACGT";
    let mut st: i64 = 12345;
    let mut dna = String::with_capacity(n);
    for _ in 0..n {
        st = (st * 1103515245 + 12345) % 2147483648;
        let k = ((st / 65536) % 4) as usize;
        dna.push(bases[k] as char);
    }
    let slots = 1usize << 21;
    let mut keys: Vec<&str> = vec![""; slots];
    let mut counts = vec![0i64; slots];
    let mut distinct = 0i64;
    let mut maxc = 0i64;
    for i in 0..n - 11 {
        let w = &dna[i..i + 12];
        let mut h = hash(w.as_bytes()) % slots;
        loop {
            if counts[h] == 0 {
                keys[h] = w;
                counts[h] = 1;
                distinct += 1;
                break;
            } else if keys[h] == w {
                counts[h] += 1;
                break;
            }
            h = (h + 1) % slots;
        }
        maxc = maxc.max(counts[h]);
    }
    println!("{}", distinct);
    println!("{}", maxc);
}
