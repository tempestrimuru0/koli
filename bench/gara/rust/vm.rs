fn run(code: &[i64], regs: &mut [i64]) -> u64 {
    let mut pc = 0usize;
    let mut steps = 0u64;
    loop {
        let base = pc * 4;
        let op = code[base];
        let a = code[base + 1] as usize;
        let b = code[base + 2];
        let c = code[base + 3] as usize;
        steps += 1;
        pc += 1;
        match op {
            0 => return steps,
            1 => regs[a] = b,
            2 => regs[a] = regs[b as usize] + regs[c],
            3 => regs[a] = regs[b as usize] * regs[c] % 1000000007,
            4 => regs[a] -= 1,
            5 => {
                if regs[a] != 0 {
                    pc = b as usize;
                }
            }
            _ => pc = a,
        }
    }
}

fn main() {
    let mut input = String::new();
    std::io::Read::read_to_string(&mut std::io::stdin(), &mut input).unwrap();
    let mut it = input.lines();
    let giri: i64 = it.next().unwrap().trim().parse().unwrap();
    let code: Vec<i64> = vec![
        1, 0, giri, 0,
        1, 1, 0, 0,
        1, 2, 7, 0,
        2, 1, 1, 0,
        3, 1, 1, 2,
        4, 0, 0, 0,
        5, 0, 3, 0,
        0, 0, 0, 0,
    ];
    let mut regs = vec![0i64; 4];
    let steps = run(&code, &mut regs);
    println!("{}", regs[1]);
    println!("{}", steps);
}
