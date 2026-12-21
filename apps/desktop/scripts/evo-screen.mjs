// Compare two to four independently configured debug desktops. Only the six
// disposable incident repositories are eligible. Never change desktop settings.
import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { mkdtempSync, readFileSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join, dirname } from 'node:path';
import { fileURLToPath } from 'node:url';
import { createServer } from 'node:net';
import { pairedSign } from './evo-bench.mjs';

const here = dirname(fileURLToPath(import.meta.url));
const tasks = ['lease_recovery','stream_resume','inventory_rebuild','billing_replay','cache_stampede','audit_export'];
const dry = process.argv.includes('--dry-run');
const ports = process.argv.slice(2).filter(s=>s!=='--dry-run').map(Number);
assert(ports.length >= 2 && ports.length <= 4 && new Set(ports).size === ports.length);
assert(ports.every(p=>Number.isInteger(p) && p>0 && p<=65535));
const repeats = Number(process.env.EVAL_REPEATS ?? 1);
assert(Number.isInteger(repeats) && repeats>=1 && repeats<=5);
const schedule = [];
for (let repetition=0; repetition<repeats; repetition++) {
  for (const [index,task] of tasks.entries()) {
    for (let i=0; i<ports.length; i++) {
      schedule.push({task,repetition,port:ports[(index+repetition+i)%ports.length]});
    }
  }
}
if (dry) {
  console.log(JSON.stringify({attempts:schedule.length,firstPair:schedule.slice(0,2)}));
  process.exit(0);
}
const model = process.env.HARU_EVAL_MODEL;
assert(model==='iceman-contributor-free','Only the free Iceman screen is enabled');
assert(['opencode','opencode-go'].includes(process.env.HARU_EVAL_PROVIDER));
// An OS-owned lock releases even on process death.
const lock = createServer(socket=>socket.destroy());
await new Promise((resolve,reject)=>lock.once('error',reject).listen(49283,'127.0.0.1',resolve));
try {
  for (const p of ports) {
    const res = await fetch(`http://127.0.0.1:${p}/json/list`,{redirect:'error',signal:AbortSignal.timeout(3000)});
    assert(res.ok && (await res.json()).some(t=>t.url?.includes('agent.html')),`Missing agent on ${p}`);
  }
  const output = mkdtempSync(join(tmpdir(),'evo-screen-'));
  console.log(output);
  const reports = new Map();
  for (const {task,repetition,port} of schedule) {
    const run = spawnSync(process.execPath,[join(here,'loop-eval-hard.mjs'),'--incidents'],{
      cwd:join(here,'..'),encoding:'utf8',timeout:300000,
      env:{...process.env,EVAL_ONLY:task,HARU_EVAL_CDP_PORT:String(port),EVAL_MAX_TURNS:'32',EVAL_TASK_TIMEOUT_MS:'180000'}
    });
    assert.equal(run.status,0,`Runner or evidence delivery failed: ${task} on ${port}`);
    const path = run.stdout.match(/^REPORT (.+)$/m)?.[1];
    const {results,suite,provider,model,maxTurns,taskTimeoutMs} = JSON.parse(readFileSync(path,'utf8'));
    assert.equal(results.length,1);
    const row = results[0];
    assert(row.task===task && row.fixtureHash && row.actualModel===model && row.actualProvider===provider && row.sessionId);
    const report = reports.get(port) ?? {suite,provider,model,maxTurns,taskTimeoutMs,results:[]};
    const {pass,tokens,elapsedMs,status,fixtureHash,sessionId} = row;
    report.results.push({task,repetition,pass,tokens,elapsedMs,status,fixtureHash,sessionId});
    reports.set(port,report);
    writeFileSync(join(output,`${port}.json`),JSON.stringify(report));
  }
  for (const port of ports.slice(1)) console.log(port,pairedSign(reports.get(port),reports.get(ports[0])));
} finally {lock.close();}
