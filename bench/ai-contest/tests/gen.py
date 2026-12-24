import random,sys,os,time;sys.path.insert(0,'..');import rif
R=random.Random(20261224);T={}
def cell(i): return 'ABCDEFGHIJKLMNOPQRSTUVWXYZ'[i//5000]+str(i%5000+1)
def mk(defs,qs,nl='\n'): return nl.join([f'{len(defs)} {len(qs)}']+[f'{a} = {b}' for a,b in defs]+qs)+nl
T['01-precedenza']=mk([('A1','2 + 3 * 4 - 6 / 4'),('A2','-7 / 2'),('A3','7 / -2'),('A4','---5 * 2'),('A5','(1 + 2) * -(3 - 5)'),('A6','100 / 7 / 3'),('A7','10 - 4 - 3'),('A8','2 * 3 / 4 * 5'),('A9','- (A2 + A3) * 2'),('A10','1--1'),('A11','((((9))))')],[f'A{i}' for i in range(1,13)])
bad=['1 +','* 2','(1','1)','','   ','SUM(A1)','SUM(A2:A1)','SUM(B1:A9)','AVG(A1:A2)','A0','A01','A5001','a1','AA1','1 2','A1 A2','SUM(A1:A2','SUM()','MIN(1:2)','1 + + 2','()','SUM(A1:A2))','3 $ 4','A','SUM','+1','1 / ','--','SUM(A1,A2)']
T['02-sintassi']=mk([(f'B{i+1}',b) for i,b in enumerate(bad)]+[('C1','B1 + 1'),('C2','C1 / 0'),('C3','A5000 + Z5000')],[f'B{i+1}' for i in range(len(bad))]+['C1','C2','C3'])
T['03-cicli']=mk([('A1','A1'),('A2','A3'),('A3','A4 + 1'),('A4','A2'),('A5','A4 * 0'),('B1','SUM(B1:B3)'),('B2','1'),('B3','B2'),('C1','C2 / 0'),('C2','C1'),('C3','C2 + D1'),('D1','2 +'),('E1','E2 + D1'),('E2','E1'),('F1','MAX(A5:B2)'),('G1','7')],['A1','A2','A3','A4','A5','B1','B2','B3','C1','C2','C3','D1','E1','E2','F1','G1','H1'])
T['04-divisione']=mk([('A1','1 / 0'),('A2','A1 + 1'),('A3','0 * (5 / A9)'),('A4','SUM(A1:A3)'),('A5','0 / 5'),('A6','-9 / 4 * 4'),('A7','A8 / (A8 - A8)'),('A8','3'),('A10','MIN(A5:A6) / MAX(A5:A5)'),('B1','A1 / A1 + C1'),('C1','C1')],['A1','A2','A3','A4','A5','A6','A7','A8','A9','A10','B1'])
T['05-ridefinite']=mk([('A1','1'),('A2','A1*  10'),('A1','B1  +2'),('B1','3 +'),('B1','4'),('A2','A2'),('A2','(  A1  )  - -  1'),('C5','SUM( A1 : B2 )'),('C6','SUM (A1:B2)/2')],['A1','A2','B1','C5','C6','A1'],'\r\n')
T['06-intervalli']=mk([('A1','5'),('B2','-7'),('C3','MIN(A1:B2)'),('C4','MAX(A1:B2)'),('C5','MIN(A1:A1)'),('C6','MAX(D1:F9)'),('C7','SUM(A1:B5000)'),('C8','MAX(B2:B2)'),('C9','MIN(A1:C2) * SUM(C3:C4) - MAX(Z1:Z5000)'),('Y5000','SUM(A1:X5000)')],['C3','C4','C5','C6','C7','C8','C9','Y5000'])
def rnd(n,span,pe,q):
    ids=R.sample(range(span),n);defs=[]
    for k,i in enumerate(ids):
        def ref(): return cell(ids[R.randrange(max(0,k-400),k)] if k and R.random()<.93 else R.choice(ids) if R.random()<pe else R.randrange(span))
        def a(d):
            r=R.random()
            if d==0 or r<.25: return str(R.randrange(0,50)) if r<.12 else ref()
            if r<.33: return '-'+a(d-1)
            if r<.45: return f'({a(d-1)}) / {R.choice([2,3,5,7,9])}'
            if r<.5: return f'({a(d-1)})/7 * {R.randrange(2,5)}'
            if r<.6:
                c=R.randrange(span//5000 or 1);x=R.randrange(1,4990);return f'{R.choice(["SUM","MIN","MAX"])}({chr(65+c)}{x}:{chr(65+c)}{x+R.randrange(0,6)}) / 3'
            return f'({a(d-1)} {R.choice("+-")} {a(d-1)}) / 2'
        s=a(3)
        if R.random()<pe/8: s=R.choice([s+' +','('+s,s+' / 0',s+')'])
        defs.append((cell(i),s))
    return mk(defs,[cell(R.choice(ids)) for _ in range(q)])
def prova(f):
    while True:
        t=f()
        try: rif.solve(t);return t
        except AssertionError: print('fuori da 64 bit, rifaccio')
T['07-casuale-piccolo']=prova(lambda:rnd(300,600,.02,300))
T['08-casuale-medio']=prova(lambda:rnd(8000,20000,.001,4000))
M=130000
T['09-catena-lunga']=mk([(cell(i),f'{cell(i+1)} + 1' if i<M-1 else '7') for i in range(M)],['A1','M2500','Z5000'])
T['10-ciclo-lungo']=mk([(cell(i),f'{cell((i+1)%M)} - 1') for i in range(M)],['A1','Z5000'])
T['11-parentesi-profonde']=mk([('A1','('*3000+'1'+')'*3000),('A2','-'*4001+'A1'),('A3','+'.join(['A1']*20000))],['A1','A2','A3'])
T['12-intervalli-grandi']=mk([(cell(i),str(i%977-300)) for i in range(20000)]+[(f'Z{k+1}',f'{["SUM","MIN","MAX"][k%3]}(A{k+1}:D{4400+k})') for k in range(500)],[f'Z{k+1}' for k in range(500)])
T['13-foglio-intero']=prova(lambda:rnd(129000,130000,.00002,10000))
for n,t in T.items():
    s=time.time();o=rif.solve(t);open(n+'.in','w',newline='').write(t);open(n+'.out','w',newline='\n').write(o);print(n,len(t),o.splitlines()[-1],'errori nelle risposte',o.count('#'),round(time.time()-s,1),'s')
