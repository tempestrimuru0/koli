"""Speed race, koli against Rust, on Windows: python bench/race.py PATH_TO_KOLI [ROUNDS] [PROGRAMS...]

Both sides are standalone .exe files that read their sizes from standard input, so no compiler can compute the
answer in advance. Rust is built with `rustc -C opt-level=3`. Random order, processor cycles of the whole process,
best of all rounds, and the two outputs must match. A number above 1 means that koli is faster.
Programs with one thread stay on the first four logical processors: on many PCs the others are slower cores, and
mixing them ruins the comparison. Close other programs before a race."""
import ctypes as C, math, os, random, subprocess, sys
HERE = os.path.join(os.path.dirname(os.path.abspath(__file__)), "gara")
OUT = os.path.join(HERE, "target")
os.makedirs(OUT, exist_ok=True)
koli = os.path.abspath(sys.argv[1])
rounds = int(sys.argv[2]) if len(sys.argv) > 2 else 9
names = sys.argv[3:] or sorted(f[:-5] for f in os.listdir(HERE + "/koli"))
kernel = C.windll.kernel32
kernel.SetProcessAffinityMask.argtypes = [C.c_void_p, C.c_size_t]
kernel.QueryProcessCycleTime.argtypes = [C.c_void_p, C.POINTER(C.c_ulonglong)]


def build(name):
    subprocess.run(["rustc", "-C", "opt-level=3", "--edition", "2021", "-A", "warnings",
                    f"{HERE}/rust/{name}.rs", "-o", f"{OUT}/{name}-rust.exe"], check=True)
    r = subprocess.run([koli, "build", f"{HERE}/koli/{name}.koli", "-o", f"{OUT}/{name}-koli.exe"],
                       check=True, capture_output=True, text=True, encoding="utf-8")
    if "LLVM" not in r.stderr or "Cranelift" in r.stderr:
        sys.exit("LLVM 23 is needed for the race: " + r.stderr)


def run(name, side):
    path = f"{HERE}/input/{name}.txt"
    with open(path if os.path.exists(path) else os.devnull, "rb") as f:
        p = subprocess.Popen([f"{OUT}/{name}-{side}.exe"], stdin=f, stdout=subprocess.PIPE)
        if not name.endswith("_par"):
            kernel.SetProcessAffinityMask(int(p._handle), 15)
        out = p.stdout.read().split()
        p.wait()
        cycles = C.c_ulonglong()
        kernel.QueryProcessCycleTime(int(p._handle), C.byref(cycles))
    return cycles.value, (p.returncode, out)


for name in names:
    build(name)
best = {}
for _ in range(rounds):
    for name in random.sample(names, len(names)):
        answers = []
        for side in random.sample(["koli", "rust"], 2):
            cycles, answer = run(name, side)
            answers.append(answer)
            best[name, side] = min(cycles, best.get((name, side), cycles))
        if answers[0] != answers[1]:
            sys.exit(f"{name}: different results")
ratio = {n: best[n, "rust"] / best[n, "koli"] for n in names}
for n in names:
    print(f"{n:14}{ratio[n]:6.2f}")
print(f"{'geometric mean':14}{math.exp(sum(map(math.log, ratio.values())) / len(ratio)):6.2f}")
