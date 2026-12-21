// Reconstruct a pinned commit and export a review-only ARK patch.
// No model, repository scripts, tests, hooks, merge or checkout in the user's tree.
import { execFileSync } from 'node:child_process';
import { mkdtempSync, readFileSync, writeFileSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';

const git = (cwd,...args) => execFileSync('git',['-c','core.hooksPath=NUL','-c','core.autocrlf=false',...args],
  {cwd,encoding:'utf8',timeout:60000,maxBuffer:4*1024*1024});

function review(repo,revision,patch) {
  assert(/^[a-f0-9]{40}$/.test(revision),'Use a full recorded commit SHA');
  assert.equal(git(repo,'rev-parse','--verify',`${revision}^{commit}`).trim(),revision);
  assert(patch.length > 0 && patch.length <= 256*1024,'Invalid patch size');
  assert(!/^(?:new |deleted |old mode|rename |copy |GIT binary|Binary files)/m.test(patch),'Only existing text files');
  const root = mkdtempSync(join(tmpdir(),'ark-review-'));
  const checkout = join(root,'snapshot');
  const input = join(root,'input.patch');
  writeFileSync(input,patch);
  let registered = false;
  try {
    git(repo,'worktree','add','--detach','--quiet',checkout,revision);
    registered = true;
    const files = git(checkout,'apply','--numstat','-z',input).split('\0').filter(Boolean)
      .map(line=>line.split('\t').slice(2).join('\t'));
    const allowed = /^apps\/desktop\/src-tauri\/src\/agent\/(?:run_loop|compaction|evo\/(?:recovery|diagnostics|population|supervisor))\.rs$/;
    assert(files.length && files.every(f=>allowed.test(f)),'Patch outside review allowlist');
    git(checkout,'apply','--index','--whitespace=error',input);
    const changed = git(checkout,'diff','--cached','--name-only','-z').split('\0').filter(Boolean);
    assert.deepEqual(changed.sort(),files.sort());
    git(checkout,'diff','--cached','--check');
    const diff = git(checkout,'diff','--cached','--no-ext-diff','--no-textconv');
    return {revision,files,sha256:createHash('sha256').update(diff).digest('hex'),diff,
      verification:'apply and whitespace only',requiresHumanReview:true};
  } finally {
    if (registered) git(repo,'worktree','remove','--force',checkout);
    rmSync(root,{recursive:true,force:true});
  }
}

if (process.argv[2] === '--self-test') {
  const repo = mkdtempSync(join(tmpdir(),'ark-fixture-'));
  try {
    const file = 'apps/desktop/src-tauri/src/agent/compaction.rs';
    git(repo,'init','--quiet');
    const {mkdirSync} = await import('node:fs');
    mkdirSync(join(repo,'apps/desktop/src-tauri/src/agent'),{recursive:true});
    writeFileSync(join(repo,file),'old\n');
    git(repo,'add','.');
    git(repo,'-c','user.email=test@example.invalid','-c','user.name=test','commit','-qm','fixture');
    const sha = git(repo,'rev-parse','HEAD').trim();
    writeFileSync(join(repo,file),'unsaved\n');
    const patch = `--- a/${file}\n+++ b/${file}\n@@ -1 +1 @@\n-old\n+new\n`;
    assert(review(repo,sha,patch).diff.includes('+new'));
    assert.throws(()=>review(repo,sha,patch.replaceAll(file,'permissions.rs')),/allowlist/);
    assert.equal(readFileSync(join(repo,file),'utf8'),'unsaved\n');
    assert.equal(git(repo,'worktree','list','--porcelain').match(/^worktree /gm).length,1);
    console.log('isolated review self-test passed');
  } finally {rmSync(repo,{recursive:true,force:true});}
} else {
  console.log(JSON.stringify(review(process.cwd(),process.argv[2],readFileSync(process.argv[3],'utf8')),null,2));
}
