use std::thread;

fn mandel(x: usize, y: usize, w: usize, h: usize, maxit: u32) -> u32 {
    let cx = -2.0 + 3.0 * x as f64 / w as f64;
    let cy = -1.2 + 2.4 * y as f64 / h as f64;
    let (mut zr, mut zi) = (0.0f64, 0.0f64);
    let mut it = 0;
    while it < maxit && zr * zr + zi * zi <= 4.0 {
        let t = zr * zr - zi * zi + cx;
        zi = 2.0 * zr * zi + cy;
        zr = t;
        it += 1;
    }
    it
}

fn main() {
    let mut input = String::new();
    std::io::Read::read_to_string(&mut std::io::stdin(), &mut input).unwrap();
    let mut it = input.lines();
    let w: usize = it.next().unwrap().trim().parse().unwrap();
    let h: usize = it.next().unwrap().trim().parse().unwrap();
    let maxit: u32 = it.next().unwrap().trim().parse().unwrap();
    let threads = thread::available_parallelism().map(|n| n.get()).unwrap_or(1);
    let rows_per = (h + threads - 1) / threads;
    let mut img = vec![0u32; w * h];
    thread::scope(|s| {
        for (ci, chunk) in img.chunks_mut(rows_per * w).enumerate() {
            s.spawn(move || {
                for (ri, row) in chunk.chunks_mut(w).enumerate() {
                    let y = ci * rows_per + ri;
                    for (x, px) in row.iter_mut().enumerate() {
                        *px = mandel(x, y, w, h, maxit);
                    }
                }
            });
        }
    });
    let total: u64 = img.iter().map(|&v| v as u64).sum();
    println!("{}", total);
}
