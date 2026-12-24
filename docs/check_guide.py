"""Compiles and runs every complete example of AI-GUIDE.md: python docs/check_guide.py PATH_TO_KOLI"""
import os, re, subprocess, sys, tempfile
text = open(os.path.join(os.path.dirname(os.path.abspath(__file__)), "AI-GUIDE.md"), encoding="utf-8").read()
examples = re.findall(r"```koli\n(.*?)```\n\n```output\n(.*?)```", text, re.S)
bad = 0
with tempfile.TemporaryDirectory() as folder:
    for i, (code, wanted) in enumerate(examples):
        path = os.path.join(folder, f"example{i}.koli")
        open(path, "w", encoding="utf-8", newline="\n").write(code)
        for mode in ([], ["--llvm"]):
            r = subprocess.run([os.path.abspath(sys.argv[1]), "run", *mode, path], capture_output=True, text=True, encoding="utf-8")
            if r.returncode or r.stdout != wanted:
                bad += 1
                print(f"example {i + 1} {mode}: wanted\n{wanted}\ngot\n{r.stdout}{r.stderr}")
print(f"{len(examples)} examples, {bad} problems")
sys.exit(bad != 0)
