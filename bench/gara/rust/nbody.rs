const PI: f64 = 3.141592653589793;
const SOLAR_MASS: f64 = 4.0 * PI * PI;
const DAYS_PER_YEAR: f64 = 365.24;

#[derive(Clone, Copy)]
struct Body {
    x: f64,
    y: f64,
    z: f64,
    vx: f64,
    vy: f64,
    vz: f64,
    m: f64,
}

fn sqrt_nw(x: f64) -> f64 {
    if x <= 0.0 {
        return 0.0;
    }
    let mut g = if x > 1.0 { x } else { 1.0 };
    for _ in 0..25 {
        g = 0.5 * (g + x / g);
    }
    g
}

fn energy(b: &[Body]) -> f64 {
    let mut e = 0.0;
    for i in 0..b.len() {
        e = e + 0.5 * b[i].m * (b[i].vx * b[i].vx + b[i].vy * b[i].vy + b[i].vz * b[i].vz);
        for j in i + 1..b.len() {
            let dx = b[i].x - b[j].x;
            let dy = b[i].y - b[j].y;
            let dz = b[i].z - b[j].z;
            e = e - b[i].m * b[j].m / sqrt_nw(dx * dx + dy * dy + dz * dz);
        }
    }
    e
}

fn advance(b: &mut [Body], dt: f64) {
    for i in 0..b.len() {
        for j in i + 1..b.len() {
            let dx = b[i].x - b[j].x;
            let dy = b[i].y - b[j].y;
            let dz = b[i].z - b[j].z;
            let d2 = dx * dx + dy * dy + dz * dz;
            let mag = dt / (d2 * sqrt_nw(d2));
            let mj = b[j].m * mag;
            let mi = b[i].m * mag;
            b[i].vx = b[i].vx - dx * mj;
            b[i].vy = b[i].vy - dy * mj;
            b[i].vz = b[i].vz - dz * mj;
            b[j].vx = b[j].vx + dx * mi;
            b[j].vy = b[j].vy + dy * mi;
            b[j].vz = b[j].vz + dz * mi;
        }
    }
    for body in b.iter_mut() {
        body.x = body.x + dt * body.vx;
        body.y = body.y + dt * body.vy;
        body.z = body.z + dt * body.vz;
    }
}

fn main() {
    let mut input = String::new();
    std::io::Read::read_to_string(&mut std::io::stdin(), &mut input).unwrap();
    let mut it = input.lines();
    let steps: i32 = it.next().unwrap().trim().parse().unwrap();
    let sm = SOLAR_MASS;
    let dpy = DAYS_PER_YEAR;
    let mut bodies = [
        Body { x: 0.0, y: 0.0, z: 0.0, vx: 0.0, vy: 0.0, vz: 0.0, m: sm },
        Body { x: 4.84143144246472090, y: -1.16032004402742839, z: -0.103622044471123109, vx: 0.00166007664274403694 * dpy, vy: 0.00769901118419740425 * dpy, vz: -0.0000690460016972063023 * dpy, m: 0.000954791938424326609 * sm },
        Body { x: 8.34336671824457987, y: 4.12479856412430479, z: -0.403523417114321381, vx: -0.00276742510726862411 * dpy, vy: 0.00499852801234917238 * dpy, vz: 0.0000230417297573763929 * dpy, m: 0.000285885980666130812 * sm },
        Body { x: 12.8943695621391310, y: -15.1111514016986312, z: -0.223307578892655734, vx: 0.00296460137564761618 * dpy, vy: 0.00237847173959480950 * dpy, vz: -0.0000296589568540237556 * dpy, m: 0.0000436624404335156298 * sm },
        Body { x: 15.3796971148509165, y: -25.9193146099879641, z: 0.179258772950371181, vx: 0.00268067772490389322 * dpy, vy: 0.00162824170038242295 * dpy, vz: -0.0000951592254519715870 * dpy, m: 0.0000515138902046611451 * sm },
    ];
    let mut px = 0.0;
    let mut py = 0.0;
    let mut pz = 0.0;
    for b in bodies.iter() {
        px = px + b.vx * b.m;
        py = py + b.vy * b.m;
        pz = pz + b.vz * b.m;
    }
    bodies[0].vx = 0.0 - px / sm;
    bodies[0].vy = 0.0 - py / sm;
    bodies[0].vz = 0.0 - pz / sm;
    for _ in 0..steps {
        advance(&mut bodies, 0.01);
    }
    println!("{}", (energy(&bodies) * 1000000000.0) as i64);
}
