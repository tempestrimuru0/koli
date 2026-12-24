struct Heap {
    d: Vec<i64>,
    n: Vec<usize>,
}

impl Heap {
    fn push(&mut self, d: i64, v: usize) {
        self.d.push(d);
        self.n.push(v);
        let mut i = self.d.len() - 1;
        while i > 0 {
            let p = (i - 1) / 2;
            if self.d[p] <= self.d[i] {
                break;
            }
            self.d.swap(p, i);
            self.n.swap(p, i);
            i = p;
        }
    }

    fn pop(&mut self) -> (i64, usize) {
        let top = (self.d[0], self.n[0]);
        let last = self.d.len() - 1;
        self.d.swap(0, last);
        self.n.swap(0, last);
        self.d.pop();
        self.n.pop();
        let len = self.d.len();
        let mut i = 0;
        loop {
            let l = 2 * i + 1;
            let r = l + 1;
            let mut m = i;
            if l < len && self.d[l] < self.d[m] {
                m = l;
            }
            if r < len && self.d[r] < self.d[m] {
                m = r;
            }
            if m == i {
                break;
            }
            self.d.swap(i, m);
            self.n.swap(i, m);
            i = m;
        }
        top
    }
}

fn main() {
    let mut input = String::new();
    std::io::Read::read_to_string(&mut std::io::stdin(), &mut input).unwrap();
    let mut it = input.lines();
    let w: usize = it.next().unwrap().trim().parse().unwrap();
    let total = w * w;
    let mut st: i64 = 4242;
    let wt: Vec<i64> = (0..total)
        .map(|_| {
            st = (st * 1103515245 + 12345) % 2147483648;
            1 + (st / 65536) % 9
        })
        .collect();
    let mut dist = vec![1_000_000_000_000i64; total];
    dist[0] = 0;
    let mut heap = Heap { d: Vec::new(), n: Vec::new() };
    heap.push(0, 0);
    while !heap.d.is_empty() {
        let (d, u) = heap.pop();
        if d != dist[u] {
            continue;
        }
        let (r, c) = (u / w, u % w);
        let mut nb = [0usize; 4];
        let mut cnt = 0;
        if r > 0 {
            nb[cnt] = u - w;
            cnt += 1;
        }
        if r < w - 1 {
            nb[cnt] = u + w;
            cnt += 1;
        }
        if c > 0 {
            nb[cnt] = u - 1;
            cnt += 1;
        }
        if c < w - 1 {
            nb[cnt] = u + 1;
            cnt += 1;
        }
        for &v in &nb[..cnt] {
            let nd = d + wt[v];
            if nd < dist[v] {
                dist[v] = nd;
                heap.push(nd, v);
            }
        }
    }
    let sum: i64 = dist.iter().sum();
    println!("{}", dist[total - 1]);
    println!("{}", sum);
}
