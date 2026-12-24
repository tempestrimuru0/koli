import sys,re
def solve(t):
    L=t.replace('\r','').split('\n');n,q=map(int,L[0].split());F={}
    def name(s):
        m=re.fullmatch(r'\s*([A-Z])(\d+)\s*',s);return ((ord(m[1])-65)*5001+int(m[2]))
    for l in L[1:n+1]:
        a,b=l.split('=',1);F[name(a)]=b
    class Bad(Exception): pass
    T=re.compile(r'\s*(?:(\d+)|([A-Za-z]+\d*)|(.))',re.S);P={}
    def cell(s):
        m=re.fullmatch(r'([A-Z])([1-9]\d*)',s)
        if not m or int(m[2])>5000: raise Bad
        return (ord(m[1])-65)*5001+int(m[2])
    def parse(s):
        k=[]
        s=s.rstrip();i=0
        while i<len(s):
            m=T.match(s,i);i=m.end()
            k.append(('n',int(m[1])) if m[1] else ('w',m[2]) if m[2] else ('o',m[3]))
        k.append(('e',''));p=0;out=[];dep=set()
        # iterativo: notazione postfissa con pila (profondita' libera)
        ops=[];need=True
        def pop(): out.append(ops.pop())
        pr={'+':1,'-':1,'*':2,'/':2,'~':3}
        while True:
            c,v=k[p]
            if need:
                if c=='n': out.append(('n',v));need=False;p+=1
                elif (c,v)==('o','-'): ops.append('~');p+=1
                elif (c,v)==('o','('): ops.append('(');p+=1
                elif c=='w':
                    if v in('SUM','MIN','MAX'):
                        w=k[p+1:p+6]
                        if len(w)<5 or w[0]!=('o','(') or w[1][0]!='w' or w[2]!=('o',':') or w[3][0]!='w' or w[4]!=('o',')'): raise Bad
                        a,b=cell(w[1][1]),cell(w[3][1])
                        ca,ra,cb,rb=a//5001,a%5001,b//5001,b%5001
                        if ca>cb or ra>rb: raise Bad
                        cs=[x*5001+y for x in range(ca,cb+1) for y in range(ra,rb+1)];out.append((v,cs));dep.update(cs);p+=6
                    else: x=cell(v);out.append(('c',x));dep.add(x);p+=1
                    need=False
                else: raise Bad
            else:
                if c=='o' and v in '+-*/':
                    while ops and ops[-1]!='(' and pr[ops[-1]]>=pr[v]: pop()
                    ops.append(v);p+=1;need=True
                elif (c,v)==('o',')'):
                    while ops and ops[-1]!='(': pop()
                    if not ops: raise Bad
                    ops.pop();p+=1
                elif c=='e':
                    while ops:
                        if ops[-1]=='(': raise Bad
                        pop()
                    return out,dep
                else: raise Bad
    D={}
    err={}
    for x,s in F.items():
        try: P[x],D[x]=parse(s)
        except Bad: err[x]='#SYNTAX';D[x]=set()
    rev={}
    for x in D:
        D[x]={y for y in D[x] if y in F}
        for y in D[x]: rev.setdefault(y,[]).append(x)
    def spread(tag,st):
        st=list(st)
        while st:
            for z in rev.get(st.pop(),[]):
                if z not in err: err[z]=tag;st.append(z)
    # topologico su tutto
    deg={x:len(D[x]) for x in F};st=[x for x in F if deg[x]==0];order=[]
    while st:
        x=st.pop();order.append(x)
        for z in rev.get(x,[]):
            deg[z]-=1
            if deg[z]==0: st.append(z)
    spread('#SYNTAX',list(err))
    for x in F:
        if deg[x]>0 and x not in err: err[x]='#CYCLE'   # residuo di Kahn = su un ciclo o a valle
    V={}
    for x in order:
        if x in err: continue
        if any(err.get(y) for y in D[x]): err[x]='#DIV';continue
        s=[]
        try:
            for o in P[x]:
                if o=='~': s[-1]=-s[-1]
                elif isinstance(o,str):
                    b=s.pop();a=s.pop()
                    if o=='/':
                        if b==0: raise ZeroDivisionError
                        r=abs(a)//abs(b);r=r if (a<0)==(b<0) else -r
                    else: r=a+b if o=='+' else a-b if o=='-' else a*b
                    s.append(r)
                elif o[0]=='n': s.append(o[1])
                elif o[0]=='c': s.append(V.get(o[1],0))
                else: s.append({'SUM':sum,'MIN':min,'MAX':max}[o[0]]([V.get(y,0) for y in o[1]]))
                assert abs(s[-1])<2**63
            V[x]=s[0]
        except ZeroDivisionError: err[x]='#DIV'
    r=[]
    for l in L[n+1:n+1+q]: c=name(l);r.append(f'{l.strip()}: {err.get(c) or V.get(c,0)}')
    t=sum(V.values());assert abs(t)<2**63
    return '\n'.join(r+[f'TOTAL {t} {len(err)}'])+'\n'
if __name__=='__main__': sys.stdout.write(solve(sys.stdin.read()))
