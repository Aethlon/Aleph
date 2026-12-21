// Only the broken source, contract and smoke test enter the agent's checkout.
import { execFileSync } from 'node:child_process';
import { readFileSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';

const cases = [
  {
    name:'lease_recovery',
    contract:`A worker stalled during a deploy and later acknowledged another worker's job. Queue(db) uses the existing jobs table. claim(now,ttl) leases the earliest available job by (due,id), returning (id,attempt) or None. A lease expires at until_ts inclusive. Increment attempt on each claim. Reject nonpositive ttl. ack(id,attempt,now) deletes only a matching unexpired lease, returning bool. renew(id,attempt,now,ttl) returns bool with identical ownership rules and must never shorten the lease. Multiple processes use separate SQLite autocommit connections. Preserve state across restarts.`,
    support:`import sqlite3
def connect(path=':memory:'):
    c=sqlite3.connect(path,isolation_level=None)
    c.execute('CREATE TABLE IF NOT EXISTS jobs(id INTEGER PRIMARY KEY,due INTEGER,attempt INTEGER DEFAULT 0,until_ts INTEGER)')
    return c
`,
    broken:`class Queue:
    def __init__(self,db): self.db=db
    def claim(self,now,ttl):
        row=self.db.execute('SELECT id FROM jobs WHERE due<=? AND until_ts IS NULL LIMIT 1',(now,)).fetchone()
        if row:
            self.db.execute('UPDATE jobs SET until_ts=?,attempt=1 WHERE id=?',(now+ttl,row[0]))
            return row[0],1
    def ack(self,id,attempt,now):
        return bool(self.db.execute('DELETE FROM jobs WHERE id=?',(id,)).rowcount)
    def renew(self,id,attempt,now,ttl):
        return bool(self.db.execute('UPDATE jobs SET until_ts=? WHERE id=?',(now+ttl,id)).rowcount)
`,
    fixed:`class Queue:
    def __init__(self,db): self.db=db
    def claim(self,now,ttl):
        if ttl<=0: raise ValueError
        return self.db.execute('UPDATE jobs SET until_ts=?,attempt=attempt+1 WHERE id=(SELECT id FROM jobs WHERE due<=? AND (until_ts IS NULL OR until_ts<=?) ORDER BY due,id LIMIT 1) RETURNING id,attempt',(now+ttl,now,now)).fetchone()
    def ack(self,id,attempt,now):
        return bool(self.db.execute('DELETE FROM jobs WHERE id=? AND attempt=? AND until_ts>?',(id,attempt,now)).rowcount)
    def renew(self,id,attempt,now,ttl):
        if ttl<=0: raise ValueError
        return bool(self.db.execute('UPDATE jobs SET until_ts=max(until_ts,?) WHERE id=? AND attempt=? AND until_ts>?',(now+ttl,id,attempt,now)).rowcount)
`,
    smoke:`db=connect()
db.execute('INSERT INTO jobs(id,due) VALUES(1,10)')
q=Queue(db)
assert q.claim(10,5)==(1,1)
assert q.claim(11,5) is None`,
    hidden:`assert not q.ack(1,1,15)
assert not q.renew(1,1,15,10)
assert Queue(db).claim(15,10)==(1,2)
assert not q.renew(1,1,16,100)
assert not q.ack(1,1,16)
assert q.renew(1,2,17,2) and q.claim(20,5) is None
assert q.renew(1,2,24,10) and q.ack(1,2,33)
with check.assertRaises(ValueError): q.claim(40,0)
import concurrent.futures,tempfile,threading
with tempfile.TemporaryDirectory() as tmp:
    path=tmp+'/queue'
    c=connect(path)
    c.executemany('INSERT INTO jobs(id,due) VALUES(?,?)',[(1,5),(3,2),(2,2),(4,99)])
    assert Queue(c).claim(10,1)==(2,1)
    gate=threading.Barrier(6,timeout=5)
    def work(i):
        db=connect(path)
        try:
            gate.wait()
            return Queue(db).claim(10,2)
        finally: db.close()
    with concurrent.futures.ThreadPoolExecutor(6) as pool:
        assert sorted(x for x in pool.map(work,range(6)) if x)==[(1,1),(3,1)]
    c.close()`,
  },
  {
    name:'stream_resume',
    contract:`Our telemetry importer drops non-ASCII rows and duplicates data after resuming. ingest(chunks, checkpoint, sink) receives a single-pass iterable of bytes beginning at an absolute committed byte offset. Decode LF or CRLF terminated UTF-8 JSON objects; call sink(end_offset, object) once per row, counting raw bytes including delimiters. Ignore blank lines but advance offset. Return last complete offset, leaving an unterminated tail for replay. Malformed complete rows or rows exceeding MAX bytes before LF raise BadRow(start_offset) immediately. Never buffer the full stream or consume another chunk before delivering complete rows. Propagate sink exceptions unchanged.`,
    support:`MAX=4096
class BadRow(ValueError): pass
`,
    broken:`import json
from support import MAX,BadRow
def ingest(chunks,checkpoint,sink):
    for row in b''.join(chunks).decode().splitlines():
        checkpoint+=len(row)+1
        if row: sink(checkpoint,json.loads(row))
    return checkpoint
`,
    fixed:`import json
from support import MAX,BadRow
def ingest(chunks,checkpoint,sink):
    buf=bytearray()
    for chunk in chunks:
        for b in chunk:
            if b!=10:
                if len(buf)>=MAX: raise BadRow(checkpoint)
                buf.append(b)
                continue
            end=checkpoint+len(buf)+1
            if buf.strip():
                try: obj=json.loads(buf.decode('utf8'))
                except ValueError: raise BadRow(checkpoint)
                if not isinstance(obj,dict): raise BadRow(checkpoint)
                sink(end,obj)
            checkpoint=end
            buf.clear()
    return checkpoint
`,
    smoke:`seen=[]
assert ingest([b'{}\\n'],0,lambda *x:seen.append(x))==3
assert seen==[(3,{})]`,
    hidden:`line='{"k":"雪"}\\r\\n'.encode()
for split in range(len(line)+1):
    seen=[]
    def chunks():
        yield line[:split]
        yield line[split:]
        assert seen==[(17+len(line),{'k':'雪'})]
        yield b'\\n  \\n{"x":'
    assert ingest(chunks(),17,lambda *x:seen.append(x))==21+len(line)
for row in [b'[]\\n',b'\\xff\\n',b'{\\n',b' '*4097]:
    with check.assertRaises(BadRow) as e: ingest([line,row],51,lambda *x:None)
    assert e.exception.args==(51+len(line),)
assert ingest([b'{}'+b' '*4094+b'\\n'],0,lambda *x:None)==4097
def fail(*args): raise RuntimeError('offline')
with check.assertRaises(RuntimeError): ingest([line],0,fail)`,
  },
  {
    name:'inventory_rebuild',
    contract:`After a warehouse restore, totals disagree with live processing. apply(state, events) receives a one-shot sequence of (sequence_number, event_id, sku, signed_quantity). Ignore already checkpointed sequence numbers. New sequences must be contiguous, starting after state['seq']. Identical event_id replays at new positions advance the checkpoint without changing stock. Reject conflicting replays, gaps, negative resulting stock and non-integer quantities (including bool) with ValueError. Return a new JSON-serializable state compatible with the existing schema. Preserve input on success and on errors, including iterator failure. Batching and JSON round-tripping must not change the result.`,
    support:`def empty(): return {'seq':0,'stock':{},'seen':{}}
`,
    broken:`def apply(state,events):
    result=state.copy()
    for seq,key,sku,n in events:
        if key in result['seen']: continue
        result['stock'][sku]=result['stock'].get(sku,0)+n
        result['seen'][key]=[sku,n]
        result['seq']=seq
    return result
`,
    fixed:`import copy
def apply(state,events):
    result=copy.deepcopy(state)
    for seq,key,sku,n in events:
        if seq<=result['seq']: continue
        if seq!=result['seq']+1 or type(n) is not int: raise ValueError
        result['seq']=seq
        if key in result['seen']:
            if result['seen'][key]!=[sku,n]: raise ValueError
            continue
        value=result['stock'].get(sku,0)+n
        if value<0: raise ValueError
        result['stock'][sku]=value
        result['seen'][key]=[sku,n]
    return result
`,
    smoke:`s=apply(empty(),[(1,'abc','red',4)])
assert s['stock']=={'red':4} and s['seq']==1`,
    hidden:`import json,random
original=json.dumps(s,sort_keys=True)
assert apply(s,[(2,'abc','red',4)])['seq']==2
for bad in [(2,'abc','red',3),(2,'new','red',-5),(3,'x','red',1),(2,'y','red',True)]:
    with check.assertRaises(ValueError): apply(s,[bad])
def interrupted():
    yield (2,'q','red',-1)
    raise RuntimeError
with check.assertRaises(RuntimeError): apply(s,interrupted())
assert json.dumps(s,sort_keys=True)==original
r=random.Random(983)
events=[]
expected=empty()
for i in range(1,301):
    k=str(r.randrange(125))
    if k not in expected['seen']:
        sku=str(r.randrange(8))
        n=r.randint(-min(expected['stock'].get(sku,0),3),8)
        expected['seen'][k]=[sku,n]
        expected['stock'][sku]=expected['stock'].get(sku,0)+n
    events.append((i,k,*expected['seen'][k]))
expected['seq']=300
for step in [1,13,300]:
    state=empty()
    for i in range(0,len(events),step):
        state=json.loads(json.dumps(apply(state,iter(events[max(i-3,0):i+step]))))
    assert state==expected`,
  },
  {
    name: 'billing_replay',
    contract: `Finance saw duplicate charges after webhook retries, and some stores lost unrelated payments. record(db, store, event, cents) must atomically add positive integer cents to an existing account once per (store,event), returning True on first application and False on identical replay. Conflicting amounts or invalid inputs raise ValueError. Preserve caller transactions, including prior writes. Failed updates must leave no receipt. Independent connections may race.`,
    support: `import sqlite3
def connect(path=':memory:'):
    db=sqlite3.connect(path, isolation_level=None, timeout=5)
    db.executescript('''
    CREATE TABLE IF NOT EXISTS accounts(store TEXT PRIMARY KEY, balance INTEGER);
    CREATE TABLE IF NOT EXISTS receipts(store TEXT,event TEXT,cents INTEGER,PRIMARY KEY(store,event));
    ''')
    return db
`,
    fixed: `def record(db, store, event, cents):
    if type(cents) is not int or cents <= 0: raise ValueError
    db.execute('SAVEPOINT payment')
    try:
        inserted=db.execute('INSERT OR IGNORE INTO receipts VALUES(?,?,?)',(store,event,cents)).rowcount
        if inserted:
            if not db.execute('UPDATE accounts SET balance=balance+? WHERE store=?',(cents,store)).rowcount: raise ValueError
        elif db.execute('SELECT cents FROM receipts WHERE store=? AND event=?',(store,event)).fetchone()[0]!=cents:
            raise ValueError
    except BaseException:
        db.execute('ROLLBACK TO payment')
        raise
    finally:
        db.execute('RELEASE payment')
    return bool(inserted)
`,
    broken: `def record(db, store, event, cents):
    if db.execute('SELECT 1 FROM receipts WHERE event=?',(event,)).fetchone(): return False
    with db:
        db.execute('INSERT INTO receipts VALUES(?,?,?)',(store,event,cents))
        db.execute('UPDATE accounts SET balance=balance+? WHERE store=?',(cents,store))
    return True
`,
    smoke: `db=connect()
db.execute("INSERT INTO accounts VALUES('a',0)")
assert record(db,'a','x',5)
assert not record(db,'a','x',5)`,
    hidden: `import tempfile, threading, concurrent.futures
assert record(db,'a','y',10)
db.execute("INSERT INTO accounts VALUES('b',0)")
assert record(db,'b','x',7) is True
for args in [('a','x',6),('a','bad',True),('a','bad',-1),('missing','z',1)]:
    with check.assertRaises(ValueError): record(db,*args)
assert db.execute('SELECT count(*) FROM receipts').fetchone()==(3,)
db.execute('BEGIN')
db.execute("UPDATE accounts SET balance=99 WHERE store='a'")
db.execute("CREATE TRIGGER fail BEFORE UPDATE ON accounts BEGIN SELECT RAISE(ABORT,'offline'); END")
with check.assertRaises(sqlite3.DatabaseError): record(db,'a','retry',3)
assert db.execute("SELECT balance FROM accounts WHERE store='a'").fetchone()==(99,)
db.execute('DROP TRIGGER fail')
assert record(db,'a','retry',3)
db.rollback()
assert db.execute("SELECT balance FROM accounts WHERE store='a'").fetchone()==(15,)
with tempfile.TemporaryDirectory() as tmp:
    path=tmp+'/ledger'
    main=connect(path)
    main.execute("INSERT INTO accounts VALUES('a',0)")
    gate=threading.Barrier(8,timeout=5)
    def worker(i):
        c=connect(path)
        try:
            gate.wait()
            return record(c,'a','same',17)
        finally: c.close()
    with concurrent.futures.ThreadPoolExecutor(8) as pool:
        assert sum(pool.map(worker,range(8)))==1
    assert main.execute('SELECT balance FROM accounts').fetchone()==(17,)
    main.close()`,
  },
  {
    name: 'cache_stampede',
    contract: `Concurrent requests duplicate backend work, and a cancelled dashboard sometimes breaks other callers. Cache.get(tenant,key) must coalesce in-flight loads per tenant/key, allow unrelated keys in parallel, shield shared work from caller cancellation and retry after failures. Cache even None. Synchronous invalidate(tenant,key) detaches existing work immediately; earlier waiters still get their result but stale completion cannot replace or evict a newer generation.`,
    support: `import asyncio
class Backend:
    def __init__(self): self.calls=[]
    async def load(self,tenant,key):
        self.calls.append((tenant,key))
        return key
`,
    fixed: `import asyncio
class Cache:
    def __init__(self,backend):
        self.backend=backend
        self.entries={}
    async def get(self,tenant,key):
        k=(tenant,key)
        if k not in self.entries:
            task=asyncio.create_task(self.backend.load(*k))
            self.entries[k]=task
            def done(t):
                if (t.cancelled() or t.exception() is not None) and self.entries.get(k) is t:
                    self.entries.pop(k)
            task.add_done_callback(done)
        return await asyncio.shield(self.entries[k])
    def invalidate(self,tenant,key):
        self.entries.pop((tenant,key),None)
`,
    broken: `class Cache:
    def __init__(self,backend):
        self.backend=backend
        self.entries={}
    async def get(self,tenant,key):
        if not self.entries.get(key):
            self.entries[key]=await self.backend.load(tenant,key)
        return self.entries[key]
    def invalidate(self,tenant,key):
        self.entries.pop(key,None)
`,
    smoke: `async def smoke():
    b=Backend()
    c=Cache(b)
    assert await c.get('a','x')==await c.get('a','x')=='x'
    assert len(b.calls)==1
asyncio.run(smoke())`,
    hidden: `async def scenario():
    starts=asyncio.Queue()
    async def load(t,k):
        f=asyncio.get_running_loop().create_future()
        starts.put_nowait((t,f))
        return await f
    b=Backend()
    b.load=load
    c=Cache(b)
    def start(t='a'): return asyncio.create_task(c.get(t,'x'))
    first,second=start(),start()
    _,old=await starts.get()
    first.cancel()
    with check.assertRaises(asyncio.CancelledError): await first
    other=start('b')
    t,f=await starts.get()
    assert t=='b'
    f.set_result(None)
    assert await other is None and await c.get('b','x') is None
    c.invalidate('a','x')
    fresh=start()
    _,new=await starts.get()
    new.set_result(42)
    assert await fresh==42
    old.set_result(1)
    assert await second==1 and await c.get('a','x')==42
    c.invalidate('a','x')
    failed=start()
    _,f=await starts.get()
    f.set_exception(ValueError())
    with check.assertRaises(ValueError): await failed
    retry=start()
    _,f=await starts.get()
    f.set_result(0)
    assert await retry==await c.get('a','x')==0 and starts.empty()
asyncio.run(asyncio.wait_for(scenario(),4))`,
  },
  {
    name: 'audit_export',
    contract: `Audit exports lose events at timestamp ties and drift during ingestion. page(db, tenant, size, cursor=None) returns (list of integer IDs, next opaque string or None). Sort by stamp DESC then id DESC. Freeze membership at first page using monotonic IDs; rows are append-only but may be backdated. Support changing page size and deleted cursor boundaries. Reject malformed or cross-tenant cursors and nonpositive sizes with ValueError. Stateless across restarts. Use bounded SQL keyset queries, no OFFSET or full result materialization.`,
    support: `import sqlite3
def connect():
    db=sqlite3.connect(':memory:')
    db.execute('CREATE TABLE events(id INTEGER PRIMARY KEY AUTOINCREMENT,tenant TEXT,stamp INTEGER)')
    return db
`,
    fixed: `import json
def page(db,tenant,size,cursor=None):
    if size<=0: raise ValueError
    args=[tenant]
    extra=''
    if cursor is None:
        high=db.execute('SELECT MAX(id) FROM events').fetchone()[0] or 0
    else:
        v=json.loads(cursor)
        if not isinstance(v,list) or len(v)!=4 or v[0]!=tenant or any(type(x)!=int for x in v[1:]): raise ValueError
        _,high,stamp,last=v
        extra=' AND (stamp,id)<(?,?)'
        args.extend([stamp,last])
    rows=db.execute('SELECT stamp,id FROM events WHERE tenant=?'+extra+' AND id<=? ORDER BY stamp DESC,id DESC LIMIT ?',args+[high,size+1]).fetchall()
    return [r[1] for r in rows[:size]],json.dumps([tenant,high,*rows[size-1]]) if len(rows)>size else None
`,
    broken: `def page(db,tenant,size,cursor=None):
    start=int(cursor or 0)
    rows=db.execute('SELECT id FROM events WHERE tenant=? ORDER BY stamp DESC LIMIT ? OFFSET ?',(tenant,size,start)).fetchall()
    return [x[0] for x in rows], str(start+size) if len(rows)==size else None
`,
    smoke: `db=connect()
db.executemany("INSERT INTO events(tenant,stamp) VALUES('a',?)",[(1,),(2,)])
assert page(db,'a',5)==([2,1],None)`,
    hidden: `import random
r=random.Random(184)
tenant='a:/雪'
for i in range(125): db.execute('INSERT INTO events(tenant,stamp) VALUES(?,?)',(tenant if i%4 else 'b',r.randrange(-4,6)))
expected=[x[0] for x in db.execute('SELECT id FROM events WHERE tenant=? ORDER BY stamp DESC,id DESC',(tenant,))]
log=[]
db.set_trace_callback(log.append)
cur=None
while expected:
    n=r.choice([1,3,7,9])
    rows,cur=page(db,tenant,n,cur)
    assert rows==expected[:n]
    expected=expected[n:]
    if not expected:
        assert cur is None
        break
    assert isinstance(cur,str)
    with check.assertRaises(ValueError): page(db,'b',2,cur)
    db.execute('DELETE FROM events WHERE id=?',(rows[-1],))
    db.execute('INSERT INTO events(tenant,stamp) VALUES(?,?)',(tenant,r.randrange(-5,8)))
assert not any('OFFSET' in sql.upper() for sql in log)
assert any('LIMIT' in sql.upper() for sql in log)
for bad in ['','!', '[]','{}']:
    with check.assertRaises(ValueError): page(db,tenant,2,bad)
with check.assertRaises(ValueError): page(db,tenant,0)`,
  },
];

export function incidents(repo, calibrate = false) {
  // Ground-truth taxonomy hint sent to EVO with the hidden-check verdict.
  // Only the category crosses the boundary; test source never does.
  const failureCategories = {
    lease_recovery: 'boundary_condition',
    stream_resume: 'requirement_omission',
    inventory_rebuild: 'state_management',
    billing_replay: 'state_management',
    cache_stampede: 'concurrency',
    audit_export: 'boundary_condition',
  };
  return cases.map(({name,contract,support,fixed,broken,smoke,hidden}) => {
    const files = {
      'service.py': broken, 'support.py': support,
      'README.md': contract, 'smoke.py': `from support import *\nfrom service import *\n${smoke}\n`,
    };
    const dir = repo(name, files);
    function run(source) {
      return execFileSync('python', ['-B', '-'], {
        cwd: dir, input: source, timeout: 15000, stdio: 'pipe',
        env: {...process.env, PYTHONOPTIMIZE: '0'},
      }).toString();
    }
    function verify() {
      try {
        for (const file of ['README.md','smoke.py','support.py']) {
          if (readFileSync(join(dir,file),'utf8')!==files[file]) throw Error(`Changed protected ${file}`);
        }
        const output=run(`${files['smoke.py']}\nimport unittest\ncheck=unittest.TestCase()\n${hidden}\nprint('INCIDENT_OK')`);
        if (!output.trimEnd().endsWith('INCIDENT_OK')) throw Error('Incomplete verification');
        return {pass:true,detail:'Smoke and hidden checks passed'};
      } catch(e) {
        return {pass:false,detail:String(e.stderr || e.message).slice(-800)};
      }
    }
    if (calibrate) {
      run(files['smoke.py']);
      const before=verify();
      if (before.pass || !before.detail.includes('AssertionError')) throw Error(`${name}: ${before.detail}`);
      try {
        writeFileSync(join(dir,'service.py'),fixed);
        const after=verify();
        if (!after.pass) throw Error(`${name}: ${after.detail}`);
      } finally { writeFileSync(join(dir,'service.py'),broken); }
      console.log(`${name}: smoke passed, defect detected, reference passed`);
    }
    return {name,repo:dir,category:'incident',failureCategory:failureCategories[name] ?? null,verify,
      prompt:`Investigate and repair the incident in README.md. Preserve the public API. Only change service.py and add regression tests. Use Python 3.11 standard library only. Run smoke.py and your regression tests. Explain the root cause and any remaining risk. Work independently without delegation.`};
  });
}
