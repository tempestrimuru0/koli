const SIZE: usize = 1 << 21;

struct Gen {
    s: i64,
}

impl Gen {
    fn new(seed: i64) -> Self {
        Gen { s: seed }
    }
    fn next_key(&mut self) -> i64 {
        self.s = (self.s * 1103515245 + 12345) % 2147483648;
        let hi = self.s / 65536;
        self.s = (self.s * 1103515245 + 12345) % 2147483648;
        let lo = self.s / 65536;
        hi * 32768 + lo + 1
    }
}

fn slot(key: i64) -> usize {
    ((key * 2654435761) % SIZE as i64) as usize
}

fn insert(keys: &mut [i64], counts: &mut [i64], key: i64) {
    let mut h = slot(key);
    while keys[h] != 0 && keys[h] != key {
        h = (h + 1) % SIZE;
    }
    if keys[h] == 0 {
        keys[h] = key;
    }
    counts[h] += 1;
}

fn lookup(keys: &[i64], counts: &[i64], key: i64) -> i64 {
    let mut h = slot(key);
    while keys[h] != 0 {
        if keys[h] == key {
            return counts[h];
        }
        h = (h + 1) % SIZE;
    }
    0
}

fn main() {
    let mut input = String::new();
    std::io::Read::read_to_string(&mut std::io::stdin(), &mut input).unwrap();
    let mut it = input.lines();
    let n_ins: i32 = it.next().unwrap().trim().parse().unwrap();
    let n_look: i32 = it.next().unwrap().trim().parse().unwrap();
    let mut keys = vec![0i64; SIZE];
    let mut counts = vec![0i64; SIZE];
    let mut g_ins = Gen::new(2024);
    for _ in 0..n_ins {
        let k = g_ins.next_key();
        insert(&mut keys, &mut counts, k);
    }
    let mut g_hit = Gen::new(2024);
    let mut g_miss = Gen::new(99);
    let mut found = 0i64;
    let mut total = 0i64;
    for i in 0..n_look {
        let q = if i % 2 == 0 { g_hit.next_key() } else { g_miss.next_key() };
        let c = lookup(&keys, &counts, q);
        if c > 0 {
            found += 1;
            total += c;
        }
    }
    println!("{}\n{}", found, total);
}
