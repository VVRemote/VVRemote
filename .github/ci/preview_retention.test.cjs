const { test } = require('node:test');
const assert = require('node:assert/strict');
const retain = require('./preview_retention.cjs');

function release(id, overrides = {}) {
  const tag_name = 'v1.1.1-preview.' + id;
  const asset = name => ({name, label: name + ' (build 10045)', size: 50, state: 'uploaded',
    digest: 'sha256:' + 'a'.repeat(64)});
  return { id, tag_name, prerelease: true, draft: false,
    published_at: new Date(1700000000000 + id * 1000).toISOString(),
    assets: [asset('SHA256SUMS.txt'), asset('VVRemote-' + tag_name + '-windows-x64-setup.exe')],
    ...overrides };
}

function run(rows, options = {}) {
  const changes = [];
  const github = {
    paginate: async () => rows,
    rest: {repos: {
      getRelease: async ({release_id}) => ({data: options.latest?.[release_id] ||
        rows.find(x => x.id === release_id)}),
      updateRelease: async args => changes.push(args),
    }},
  };
  const context = {repo: {owner: 'VVRemote', repo: 'VVRemote'}, eventName: options.event || 'release',
    payload: {release: { id: options.id || 3 }}};
  return retain({ github, context, core: { info() {} } }).then(() => changes);
}

test('only the older, published preview pages are withdrawn', async () => {
  const rows = [release(1), release(10,{prerelease:false,tag_name:'v1.1.0'}), release(3),
    release(4,{draft:true}), release(2), release(5,{tag_name:'v2.0.0-beta.1'}),
    release(6,{tag_name:'v1.0.0-preview.5',prerelease:false})];
  for (const event of ['release','workflow_dispatch']) {
    const changes = await run(rows,{event});
    assert.deepEqual(changes,[2,1].map(release_id => ({owner:'VVRemote',repo:'VVRemote',
      release_id,draft:true,prerelease:true})));
  }
});

test('incomplete uploads, missing checksums or labels never displace a working download', async () => {
  for (const change of [
    r => r.assets.pop(), r => r.assets.shift(), r => r.assets[1].state='starter',
    r => r.assets[1].digest='', r => r.assets[1].label='',
  ]) {
    const latest = release(3);
    change(latest);
    await assert.rejects(run([release(2),latest]),/not ready/);
  }
});

test('ignore stale events and protect releases that changed after the listing', async () => {
  const rows = [release(2),release(3)];
  assert.deepEqual(await run(rows,{id:2}),[]);
  for (const flags of [{prerelease:false},{draft:true},{immutable:true},{tag_name:'v1.2.3'}])
    assert.deepEqual(await run(rows,{latest:{2:release(2,flags)}}),[]);
  await assert.rejects(run(rows,{latest:{3:release(3,{draft:true})}}),/not ready/);
});
