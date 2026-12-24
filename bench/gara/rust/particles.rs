// 1000 particelle legate a una molla, 20_000 passi. Output: somma di |x| * 1e6 troncata a i64.
#[derive(Clone, Copy)]
struct Particle {
    x: f64,
    y: f64,
    vx: f64,
    vy: f64,
    hits: i64,
}

fn main() {
    let mut input = String::new();
    std::io::Read::read_to_string(&mut std::io::stdin(), &mut input).unwrap();
    let mut it = input.lines();
    let n: i64 = it.next().unwrap().trim().parse().unwrap();
    let steps: i64 = it.next().unwrap().trim().parse().unwrap();
    let zero = Particle { x: 0.0, y: 0.0, vx: 0.0, vy: 0.0, hits: 0 };
    let mut ps = vec![zero; n as usize];
    for i in 0..n {
        let f = i as f64;
        ps[i as usize] = Particle { x: f / 1000.0, y: 1.0 - f / 1000.0, vx: 0.5, vy: f / 500.0, hits: 0 };
    }
    for _ in 0..steps {
        for i in 0..n as usize {
            let p = ps[i];
            let vx = p.vx - p.x * 0.01;
            let vy = p.vy - p.y * 0.01;
            let x = p.x + vx * 0.01;
            let y = p.y + vy * 0.01;
            if x > 1.0 {
                ps[i] = Particle { x: 1.0, y, vx: 0.0 - vx, vy, hits: p.hits + 1 };
            } else {
                ps[i] = Particle { x, y, vx, vy, hits: p.hits };
            }
        }
    }
    let mut sum = 0.0;
    let mut hits = 0;
    for p in &ps {
        sum += if p.x < 0.0 { 0.0 - p.x } else { p.x };
        hits += p.hits;
    }
    println!("{}", (sum * 1000000.0) as i64 + hits);
}
