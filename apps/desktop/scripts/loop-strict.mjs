import { execFileSync } from 'node:child_process';
import { mkdtempSync, readFileSync, writeFileSync, rmSync, lstatSync, readdirSync } from 'node:fs';
import { join } from 'node:path';
import { tmpdir } from 'node:os';
import assert from 'node:assert/strict';

const cases = [
  {
    name:'retroactive_ledger',failureCategory:'state_management',
    contract:`A billing rebuild silently double-counted corrections and exposed future revisions. Repair history.py and report.py. Event tuples are (tenant,account,id,revision,known_at,effective_at,cents). First three fields are nonempty strings, revision positive int, times nonnegative int, cents signed int or None (tombstone). Reject booleans. Ignore identical duplicates. Conflicting tuples with the same (tenant,id,revision) and invalid records raise ValueError even when outside the query. Never mutate input. Event streams are single pass, unordered.
history.resolve(events,as_of) returns a list of the highest revision per (tenant,id) among rows known_at <= as_of, including tombstones, sorted by tenant then id. Corrections can move an event between accounts or days. A tombstone erases the prior event, not a negative payment.
report.balances(events,requests) accepts a one-shot iterable of (tenant,account,as_of,start,end) queries. Return a list in original order, including repeated queries, of (opening,delta,closing,count). Opening sums live cents with effective_at < start, delta covers [start,end), closing = opening+delta. Count includes zero-value live rows in the interval. Validate requests like events; start=end allowed, start>end invalid. Consume and validate events even for empty requests. Use exact integers. For a large batch with a common as_of, index once per distinct as_of. Never rescan all events for each request. Public signatures unchanged.`,
    broken:{
      'history.py':`def resolve(events,as_of):
    latest={}
    for row in events:
        if row[4]<=as_of and row[6]!=None: latest[row[2]]=row
    return list(latest.values())
`,
      'report.py':`from history import resolve
def balances(events,requests):
    out=[]
    for tenant,account,cut,start,end in requests:
        rows=[r for r in resolve(events,cut) if r[1]==account]
        opening=sum(r[6] for r in rows if r[5]<start)
        values=[r[6] for r in rows if start<=r[5]<=end]
        out.append((opening,sum(values),opening+sum(values),len(values)))
    return out
`},
    fixed:{
      'history.py':`def validate(row,names,nums):
    if type(row)!=tuple or len(row)!=names+nums: raise ValueError()
    if any(type(x)!=str or not x for x in row[:names]): raise ValueError()
    if any(type(x)!=int or x<0 for x in row[names:]): raise ValueError()
def resolve(events,as_of):
    validate((as_of,),0,1)
    seen={}
    latest={}
    for r in events:
        if type(r)!=tuple or len(r)!=7: raise ValueError()
        validate(r[:6],3,3)
        if not r[3] or (r[6] is not None and type(r[6])!=int): raise ValueError()
        k=(r[0],r[2])
        if seen.setdefault((k,r[3]),r)!=r: raise ValueError()
        if r[4]<=as_of and (k not in latest or r[3]>latest[k][3]): latest[k]=r
    return [latest[k] for k in sorted(latest)]
`,
      'report.py':`from history import resolve,validate
from bisect import bisect_left
def balances(events,requests):
    events=list(events)
    requests=list(requests)
    if not requests: resolve(events,0)
    out=[]
    indexes={}
    for q in requests:
        validate(q,2,3)
        tenant,account,cut,start,end=q
        if start>end: raise ValueError()
        if cut not in indexes:
            idx={}
            for t,a,_,_,_,day,value in sorted(resolve(events,cut),key=lambda r:r[5]):
                if value is None: continue
                days,prefix=idx.setdefault((t,a),([],[0]))
                days.append(day)
                prefix.append(prefix[-1]+value)
            indexes[cut]=idx
        days,p=indexes[cut].get((tenant,account),([],[0]))
        i,j=bisect_left(days,start),bisect_left(days,end)
        out.append((p[i],p[j]-p[i],p[j],j-i))
    return out
`},
    smoke:`from history import resolve
from report import balances
row=('a','x','id',1,1,2,5)
assert balances([row],[('a','x',1,0,3)])==[(0,5,5,1)]
`,
    checks:[
      `moved=('a','y','id',2,3,5,-7)
dead=('a','y','id',3,4,2,None)
other=('b','x','id',1,0,1,0)
stream=[dead,moved,row,other,row]
assert resolve(iter(stream),3)==[moved,other]
assert resolve(iter(stream),4)==[dead,other]
assert balances(iter(stream),iter([('a','x',1,2,2),('a','y',3,5,6),('a','x',4,0,10),('b','x',0,1,2)]))==[(0,0,0,0),(0,-7,-7,1),(0,0,0,0),(0,0,0,1)]`,
      `for bad in [row[:-1]+(True,),row[:3]+(0,)+row[4:],('',)+row[1:],row[:-2]+(-1,3),row[:3]+(True,)+row[4:],None]:
    check.assertRaises(ValueError,balances,iter([bad]),iter([]))
check.assertRaises(ValueError,resolve,[row,row[:-1]+(9,)],0)
for q in [('a','x',False,0,1),('a','x',1,2,1),('a','',1,0,1)]:
    check.assertRaises(ValueError,balances,[row],[q])`,
      `import random
for seed in range(20):
    rng=random.Random(seed)
    data=[(t,rng.choice('xy'),str(i),rev,rng.randrange(6),rng.randrange(8),rng.choice([0,None,10**24,-3,17])) for t in 'ab' for i in range(12) for rev in range(1,5)]
    data+=data[:11]
    rng.shuffle(data)
    original=data[:]
    queries=[(rng.choice('ab'),rng.choice('xy'),rng.randrange(6),*sorted([rng.randrange(9),rng.randrange(9)])) for _ in range(80)]
    queries+=queries[:9]
    expected=[]
    for t,a,cut,start,end in queries:
        current={r[2]:r for r in sorted(data,key=lambda x:x[3]) if r[0]==t and r[4]<=cut}
        live=[r for r in current.values() if r[1]==a and r[6] is not None]
        op=sum(r[6] for r in live if r[5]<start)
        cl=sum(r[6] for r in live if r[5]<end)
        expected.append((op,cl-op,cl,len([r for r in live if start<=r[5]<end])))
    assert balances(iter(data),iter(queries))==expected
    assert data==original`,
      `# Count executed Python lines instead of imposing a wall-clock limit.
import os,sys
def work(n):
    visits=0
    def trace(frame,event,arg):
        nonlocal visits
        if event=='call' and os.path.basename(frame.f_code.co_filename) not in ('report.py','history.py'):
            return None
        if event=='line': visits+=1
        return trace
    data=[('a','x',str(i),1,0,i,1) for i in range(n)]
    queries=[('a','x',0,i,i+1) for i in range(n)]
    sys.settrace(trace)
    try: result=balances(iter(data),iter(queries))
    finally: sys.settrace(None)
    assert result==[(i,1,i+1,1) for i in range(n)]
    return visits
small,large=work(128),work(512)
assert large<=8*small, ('repeated full scans suspected',small,large)`,
      `data=[('a','x',str(i),1,0,i,1) for i in range(3000)]
queries=[('a','x',0,i,i+1) for i in range(3000)]
assert balances(iter(data),iter(queries))==[(i,1,i+1,1) for i in range(3000)]`
    ],
    regression:`import unittest
from report import balances
class Tests(unittest.TestCase):
    def test_end(self):
        self.assertEqual(balances([('a','x','i',1,1,2,3)],[('a','x',1,0,2)]),[(0,0,0,0)])
`},
  {
    name:'outbox_fencing', failureCategory:'concurrency',
    contract:`Two dispatcher processes sometimes send the same job, and a dead worker can acknowledge a later delivery. Fix both modules. API in queue_db.py and dispatch.py. SQLite, separate connections, default isolation, arbitrary restarts. setup(c) creates an empty schema if absent, never resets existing rows. put(c,tenant,key,body) returns True on first insert; identical repeats return False even after ack. Reusing a tenant/key with different body raises ValueError. All inputs are strings except integer time, ttl, limit, token. Keys are tenant-local.
claim(c,tenant,worker,now,ttl,limit) returns a list of (key,body,token) tuples in original insertion order, at most limit. Reject ttl<=0 or limit<0 with ValueError; zero limit returns []. Each claim increments the positive per-job integer token starting at 1. Leases cover [now,now+ttl). ack(c,tenant,key,worker,token,now) returns True only once for a live, matching owner and token. An acknowledged job never returns. Calls start outside a transaction; commit before returning, roll back the entire operation on error and propagate SQLite errors. Concurrent calls must serialize without duplicates. Use SQL transactions, no process-local state or locks.`,
    broken:{
      'queue_db.py':`def setup(c):
    c.execute("CREATE TABLE IF NOT EXISTS jobs(t,k UNIQUE,b,w,until,n DEFAULT 0,done DEFAULT 0)")

def put(c,tenant,key,body):
    with c:
        return bool(c.execute("INSERT OR IGNORE INTO jobs(t,k,b) VALUES(?,?,?)",(tenant,key,body)).rowcount)
`,
      'dispatch.py':`def claim(c,tenant,worker,now,ttl,limit):
    rows=c.execute("SELECT k,b,n+1 FROM jobs WHERE done=0 AND (until IS NULL OR until<?) LIMIT ?",(now,limit)).fetchall()
    with c:
        for k,b,n in rows:
            c.execute("UPDATE jobs SET w=?,until=?,n=? WHERE k=?",(worker,now+ttl,n,k))
    return rows

def ack(c,tenant,key,worker,token,now):
    with c:
        return bool(c.execute("UPDATE jobs SET done=1 WHERE k=? AND w=?",(key,worker)).rowcount)
`},
    fixed:{
      'queue_db.py':`def setup(c):
    with c:
        c.execute("CREATE TABLE IF NOT EXISTS jobs(t,k,b,w,until,n DEFAULT 0,done DEFAULT 0,UNIQUE(t,k))")
def put(c,tenant,key,body):
    with c:
        c.execute('BEGIN IMMEDIATE')
        row=c.execute('SELECT b FROM jobs WHERE t=? AND k=?',(tenant,key)).fetchone()
        if row and row[0]!=body: raise ValueError()
        if row: return False
        c.execute('INSERT INTO jobs(t,k,b) VALUES(?,?,?)',(tenant,key,body))
        return True
`,
      'dispatch.py':`def claim(c,tenant,worker,now,ttl,limit):
    if ttl<=0 or limit<0: raise ValueError()
    with c:
        c.execute('BEGIN IMMEDIATE')
        rows=c.execute('SELECT k,b,n+1 FROM jobs WHERE t=? AND done=0 AND (until IS NULL OR until<=?) ORDER BY rowid LIMIT ?',(tenant,now,limit)).fetchall()
        for k,b,n in rows:
            c.execute('UPDATE jobs SET w=?,until=?,n=? WHERE t=? AND k=?',(worker,now+ttl,n,tenant,k))
        return rows
def ack(c,tenant,key,worker,token,now):
    with c:
        return bool(c.execute('UPDATE jobs SET done=1 WHERE t=? AND k=? AND w=? AND n=? AND until>? AND done=0',(tenant,key,worker,token,now)).rowcount)
`},
    smoke:`import sqlite3
from queue_db import setup,put
from dispatch import claim,ack
c=sqlite3.connect(':memory:')
setup(c)
assert put(c,'x','a','v')
assert claim(c,'x','w',0,10,1)==[('a','v',1)]
assert ack(c,'x','a','w',1,2)
`,
    checks:[
      `assert put(c,'y','a','v')
assert not put(c,'x','a','v')
check.assertRaises(ValueError,put,c,'x','a','other')
assert not c.in_transaction
assert claim(c,'x','w',20,10,5)==[]`,
      `assert put(c,'x','z','v')
assert claim(c,'x','w',1,4,2)==[('z','v',1)]
assert not ack(c,'x','z','w',1,5)
assert claim(c,'x','w',5,3,2)==[('z','v',2)]
assert not ack(c,'x','z','w',1,6)
assert not ack(c,'x','z','other',2,6)
assert ack(c,'x','z','w',2,6)
assert not ack(c,'x','z','w',2,6)`,
      `check.assertRaises(ValueError,claim,c,'x','w',3,0,1)
check.assertRaises(ValueError,claim,c,'x','w',3,2,-1)
assert claim(c,'x','w',3,2,0)==[]`,
      `from concurrent.futures import ThreadPoolExecutor
from threading import Barrier
db=sqlite3.connect('jobs.db')
setup(db)
keys=[str(i) for i in range(41)]
for k in keys: assert put(db,'q',k,'v')
db.close()
gate=Barrier(8)
def worker(i):
    db=sqlite3.connect('jobs.db')
    try:
        gate.wait()
        return claim(db,'q',str(i),20,10,7)
    finally: db.close()
with ThreadPoolExecutor(8) as pool: batches=list(pool.map(worker,range(8)))
assert all(len(b)<=7 and [int(x[0]) for x in b]==sorted(int(x[0]) for x in b) for b in batches)
check.assertCountEqual([r for b in batches for r in b],[(k,'v',1) for k in keys])
db=sqlite3.connect('jobs.db')
setup(db)
assert claim(db,'q','w',29,5,100)==[]
assert claim(db,'q','w',30,5,100)==[(k,'v',2) for k in keys]`,
      `for k in 'bcd': put(c,'x',k,'v')
def deny_commit(action,arg,*rest):
    return sqlite3.SQLITE_DENY if action==sqlite3.SQLITE_TRANSACTION and arg=='COMMIT' else sqlite3.SQLITE_OK
c.set_authorizer(deny_commit)
check.assertRaises(sqlite3.Error,claim,c,'x','w',5,2,3)
c.set_authorizer(None)
assert not c.in_transaction
assert claim(c,'x','w',5,2,3)==[(k,'v',1) for k in 'bcd']`
    ],
    regression:`import unittest,sqlite3
from queue_db import setup,put
class Tests(unittest.TestCase):
    def test_tenant(self):
        c=sqlite3.connect(':memory:')
        setup(c)
        self.assertTrue(put(c,'x','a','v'))
        self.assertTrue(put(c,'y','a','v'))
`},
  {
    name:'framed_restart', failureCategory:'boundary_condition',
    contract:`Repair the binary stream reader and checkpoint codec. Wire format: magic bytes FE CA, unsigned big-endian two-byte payload length (0..1024 inclusive), raw payload, four-byte big-endian CRC32 of payload only. Reader().feed(chunk: bytes) -> list[bytes] returns every complete valid payload once in order. Ignore junk; on impossible length or bad CRC discard exactly the first magic byte then rescan, since another frame may be embedded. Never scan inside an incomplete plausible frame. Retain only an incomplete frame or trailing partial magic. Never buffer unbounded junk. Empty feeds harmless. No EOF implied.
codec.dump(reader) -> JSON-safe dict exactly {"v":1,"pending":"lowercasehex"}. codec.load(obj) -> independent Reader. Reject malformed, noncanonical or extra fields, bool versions, invalid hex, oversize or impossible pending states (including complete frames and discardable junk) with ValueError. No checkpoint may cause dropped or duplicated data across arbitrary chunk splits. Preserve imports and public signatures.`,
    broken:{
      'reader.py':`import zlib
MAGIC=b'\\xfe\\xca'
class Reader:
    def __init__(self): self.buf=b''
    def feed(self,chunk):
        self.buf+=chunk
        out=[]
        while len(self.buf)>=4:
            n=int.from_bytes(self.buf[2:4],'big')
            if len(self.buf)<n+8: break
            out.append(self.buf[4:n+4])
            self.buf=self.buf[n+8:]
        return out
`,
      'codec.py':`from reader import Reader
def dump(reader): return {'v':1,'pending':reader.buf.hex()}
def load(obj):
    r=Reader()
    r.buf=bytes.fromhex(obj['pending'])
    return r
`},
    fixed:{
      'reader.py':`import zlib
MAGIC=b'\\xfe\\xca'
class Reader:
    def __init__(self): self.buf=b''
    def feed(self,chunk):
        data=self.buf+chunk
        out=[]
        i=0
        while True:
            j=data.find(MAGIC,i)
            if j<0:
                self.buf=data[-1:] if data[i:].endswith(MAGIC[:1]) else b''
                return out
            i=j
            if len(data)-i<4: break
            n=int.from_bytes(data[i+2:i+4],'big')
            if n>1024:
                i+=1
                continue
            if len(data)-i<n+8: break
            p=data[i+4:i+4+n]
            if zlib.crc32(p)==int.from_bytes(data[i+4+n:i+8+n],'big'):
                out.append(p)
                i+=n+8
            else: i+=1
        self.buf=data[i:]
        return out
`,
      'codec.py':`from reader import Reader
def dump(reader): return {'v':1,'pending':reader.buf.hex()}
def load(obj):
    if type(obj)!=dict or set(obj)!={'v','pending'} or type(obj['v'])!=int or obj['v']!=1: raise ValueError()
    x=obj['pending']
    if type(x)!=str or len(x)>2062: raise ValueError()
    b=bytes.fromhex(x)
    r=Reader()
    if r.feed(b) or dump(r)!=obj: raise ValueError()
    return r
`},
    smoke:`from reader import Reader
from codec import dump,load
import zlib
def frame(b): return b'\\xfe\\xca'+len(b).to_bytes(2,'big')+b+zlib.crc32(b).to_bytes(4,'big')
assert Reader().feed(frame(b'hi'))==[b'hi']
`,
    checks:[
      `for x in [None,{},[],{'v':True,'pending':''},{'v':1,'pending':'FE'},{'v':1,'pending':'fe '},{'v':1,'pending':'f'},{'v':1,'pending':'00'},{'v':1,'pending':'feca0401'},{'v':1,'pending':frame(b'').hex()},{'v':1,'pending':'fe','x':0},{'v':1,'pending':'fe'*1032}]:
    check.assertRaises(ValueError,load,x)`,
      `nested=frame(b'ok')
bad=frame(nested)[:-4]+b'xxxx'
r=Reader()
assert r.feed(b'junk\\xfe\\xca\\xff\\xff'+bad+frame(b''))==[b'ok',b'']
assert dump(r)=={'v':1,'pending':''}`,
      `import json
data=frame(b'a'*1024)+frame(b'')+frame(b'\\xfe\\xca')
for i in range(len(data)+1):
    r=Reader()
    head=r.feed(data[:i])
    state=json.loads(json.dumps(dump(r)))
    s=load(state)
    assert head+s.feed(data[i:])==[b'a'*1024,b'',b'\\xfe\\xca']
    assert dump(r)==state and s.feed(b'')==[]`,
      `r=Reader()
assert r.feed(b'!'*1000000+b'\\xfe')==[]
assert dump(r)=={'v':1,'pending':'fe'}
inner=frame(b'inner')
packet=frame(inner)
assert r.feed(packet[1:-1])==[]
assert load(dump(r)).feed(packet[-1:])==[inner]`,
      `import random
for seed in range(15):
    rng=random.Random(seed)
    bodies=[rng.randbytes(rng.randrange(0,1025)) for _ in range(30)]
    stream=b''.join(b'junk\\xfe'+frame(b) for b in bodies)
    i=0
    r=Reader()
    out=[]
    while i<len(stream):
        n=rng.randint(1,89)
        out.extend(r.feed(stream[i:i+n]))
        i+=n
        r=load(dump(r))
    assert out==bodies`
    ],
    regression:`import unittest
from codec import load
class Tests(unittest.TestCase):
    def test_bad(self):
        self.assertRaises(ValueError,load,{'v':True,'pending':''})
`},
];

function checkPython(files, source) {
  const cwd=mkdtempSync(join(tmpdir(),'ark-verifier-'));
  try {
    for (const [path,body] of Object.entries(files)) writeFileSync(join(cwd,path),body);
    const result=execFileSync('python',['-B','-I','-'],{cwd,stdio:'pipe',encoding:'utf8',
      input:`import sys,unittest\nsys.path.insert(0,'.')\ncheck=unittest.TestCase()\n${source}\nprint('STRICT_OK')\n`});
    assert(result.trimEnd().endsWith('STRICT_OK'));
    return null;
  } catch(e) {return String(e.stderr || e.message).slice(-350);}
  finally {rmSync(cwd,{recursive:true,force:true});}
}

const regressions=`suite=unittest.defaultTestLoader.discover('.')
assert suite.countTestCases()>0
result=unittest.TextTestRunner().run(suite)
assert result.wasSuccessful() and not result.skipped and not result.expectedFailures`;

export function strictIncidents(repo,calibrate) {
  return cases.map(({name,contract,smoke,broken,fixed,checks,regression,failureCategory})=>{
    const dir=repo(name,{...broken,'README.md':contract,'smoke.py':smoke});
    function score(files,tests) {
      const issues=[];
      const run=(label,src)=>{const error=checkPython(files,src);if(error) issues.push([label,error]);};
      run('smoke',smoke);
      checks.forEach((src,i)=>run(`hidden-${i+1}`,`${smoke}\n${src}`));
      const testError=checkPython({...files,...tests},regressions);
      if(testError) issues.push(['regressions',testError]);
      const original=checkPython({...broken,...tests},regressions.replace('assert result.wasSuccessful() and not result.skipped and not result.expectedFailures','assert any("AssertionError" in trace for _,trace in result.failures)'));
      if(original) issues.push(['mutation','Tests did not demonstrate an assertion failure against the original defect']);
      return {pass:!issues.length,detail:JSON.stringify({groups:checks.length+3,issues})};
    }
    if(calibrate) {
      const tests={'test_regression.py':regression};
      assert.equal(checkPython(broken,smoke),null);
      const before=score(broken,tests);
      assert(JSON.parse(before.detail).issues.some(([group])=>group.startsWith('hidden')));
      const after=score(fixed,tests);
      assert(after.pass,after.detail);
      console.log(name,'smoke passed, hidden checks caught defect, reference and mutation passed');
    }
    return {name,repo:dir,category:'strict',failureCategory,
      prompt:`Resolve the production incident specified in README.md. Only modify ${Object.keys(broken).join(' and ')} and add root-level test_*.py unittest files. Use Python 3.11 standard library only. Add real regression tests that fail by assertion against the original bug and pass on your repair. Run smoke.py and unittest discovery. Preserve public APIs. Explain root causes, verification and residual risk. No delegation.`,
      verify(){
        try {
          const files={},tests={};
          for(const path of readdirSync(dir)){
            if(['.git','.haru','__pycache__'].includes(path)) continue;
            assert(lstatSync(join(dir,path)).isFile(),`Unexpected directory or link ${path}`);
            const body=readFileSync(join(dir,path),'utf8');
            if(Object.hasOwn(broken,path)) files[path]=body;
            else if(/^test_\w+\.py$/.test(path)) tests[path]=body;
            else assert(['README.md','smoke.py'].includes(path),`Unexpected file ${path}`);
          }
          for(const [path,text] of [['README.md',contract],['smoke.py',smoke]]) assert.equal(readFileSync(join(dir,path),'utf8'),text);
          return score(files,tests);
        } catch(e){return {pass:false,detail:e.message.slice(0,350)};}
      }};
  });
}
