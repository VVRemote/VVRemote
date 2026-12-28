const { test } = require('node:test');
const assert = require('node:assert/strict');
const prune = require('./prune.cjs');

const platforms = ['ubuntu-latest', 'windows-latest'];
const repo = {owner: 'VVRemote', repo: 'VVRemote'};
const web = 'vvremote-web-';
const linux = 'vv-remote-ubuntu-latest-';
const windows = 'vv-remote-windows-latest-';
const at = n => new Date(1700000000000 + n * 1000).toISOString();
function artifact(id, name = web + 'r' + id, run = id) {
  return {id, name, expired: false, created_at: at(run), workflow_run: {id: run, head_branch: 'main'}};
}

function fixture(rows, {runs = {}, errors = {}} = {}) {
  const calls = {lists: 0, reads: [], deletes: []};
  const actions = {
    listArtifactsForRepo() {},
    async getWorkflowRun({run_id}) {
      calls.reads.push(run_id);
      if (runs[run_id] === null) throw {status: 404};
      return {data: {id: run_id, status: 'completed', head_branch: 'main', ...runs[run_id]}};
    },
    async deleteArtifact(args) {
      assert.deepEqual(args, {...repo, artifact_id: args.artifact_id});
      calls.deletes.push(args.artifact_id);
      if (errors[args.artifact_id]) throw {status: errors[args.artifact_id]};
    },
  };
  const github = {
    rest: {actions},
    async paginate(method, args) {
      assert.equal(method, actions.listArtifactsForRepo);
      assert.deepEqual(args, {...repo, per_page: 100});
      calls.lists++;
      return rows;
    },
  };
  return {calls, github, core: {info() {}}, context: {repo, runId: 4}};
}

test.beforeEach(t => {
  const env = process.env;
  process.env = {...env, KEEP_COUNT: '3', ARTIFACT_PREFIXES: 'vv-remote-apk-'};
  t.after(() => { process.env = env; });
});

test('one listing, three independent families, one status read per other run', async () => {
  const rows = [3, 1, 4, 2].flatMap(n => [
    artifact(n), artifact(n + 10, linux + 'r' + n, n), artifact(n + 20, windows + 'r' + n, n),
  ]);
  const mock = fixture([...rows, ...rows]);
  await prune({...mock, platforms});
  assert.deepEqual(mock.calls, {lists: 1, reads: [3, 2, 1], deletes: [1, 11, 21]});
});

test('groups at or below the retention limit need no run status requests', async () => {
  const mock = fixture([1, 2, 3].flatMap(n => [artifact(n), artifact(n + 10, windows + 'r' + n, n)]));
  await prune({...mock, platforms});
  assert.deepEqual(mock.calls, {lists: 1, reads: [], deletes: []});
});

test('overlapping prefixes count once, legacy names match exactly, only selected platforms are pruned', async () => {
  const mock = fixture([
    artifact(4, 'vvremote-web-dist'), artifact(3), artifact(2, 'vvremote-l1-web-dist'),
    artifact(1, 'vvremote-ui-dist'), artifact(5, 'vvremote-ui-dist-copy'),
    ...[1, 2, 3, 4].map(n => artifact(n + 10, windows + 'r' + n, n)),
    artifact(21, 'vvremote-l2-daemon-ubuntu-latest', 1), artifact(22, 'vvremote-l3-stage-worker-ubuntu-latest', 2),
    artifact(23, 'vv-stage-worker-ubuntu-latest-r3', 3), artifact(24, 'vv-remote-ubuntu-latest', 4),
    artifact(25, 'vv-remote-ubuntu-latest-copycat', 5), artifact(26, 'vv-remote-ubuntu-latestcopy', 6),
  ]);
  await prune({...mock, platforms: ['ubuntu-latest']});
  assert.deepEqual(mock.calls.deletes, [1, 22, 21]);
});

test('active, queued and unknown runs neither lose their web files nor displace completed builds', async () => {
  const mock = fixture([1, 2, 3, 4, 5, 6, 7, 8, 9].map(n => artifact(n)).concat([
    {...artifact(10), created_at: at(0)},
  ]), {runs: {
    4: {status: 'in_progress'}, 5: {status: 'in_progress'}, 6: {status: 'queued'},
    7: {status: undefined}, 8: null, 9: {head_branch: 'v1.0.0'}, 10: {status: 'in_progress'},
  }});
  await prune({...mock, platforms});
  assert.deepEqual(mock.calls.deletes, [1]);
  assert.ok(!mock.calls.reads.includes(4));
});

test('ignore release tags, expired files, incomplete metadata and unrelated artifacts', async () => {
  const mock = fixture([
    ...[1, 2, 3, 4].map(n => artifact(n)),
    ...['v1.2.3', 'v1.2.3-preview.4', 'refs/tags/v2.0.1'].map((head_branch, i) =>
      ({...artifact(5 + i), workflow_run: {id: 5 + i, head_branch}})),
    {...artifact(8), expired: true}, {...artifact(9), workflow_run: null},
    {...artifact(10), workflow_run: {id: 10}}, {...artifact(11), workflow_run: {head_branch: 'main'}},
    {...artifact(12), created_at: null}, artifact(13, 'internal-native-13-Windows'),
  ]);
  await prune({...mock, platforms});
  assert.deepEqual(mock.calls.reads, [3, 2, 1]);
  assert.deepEqual(mock.calls.deletes, [1]);
});

test('Android retains its single environment-defined group and breaks timestamp ties by ID', async () => {
  process.env.KEEP_COUNT = '2';
  const mock = fixture([1, 4, 3, 2].map(n =>
    ({...artifact(n, 'vv-remote-apk-vc' + n), created_at: at(1)})).concat([
    artifact(5, 'vv-remote-signed-v1.2.3'), artifact(6),
  ]));
  await prune(mock);
  assert.deepEqual(mock.calls.deletes, [2, 1]);
});

test('another cleanup can delete the same old artifact, but permission errors are fatal', async () => {
  const rows = [1, 2, 3, 4, 5].map(n => artifact(n));
  const mock = fixture(rows, {errors: {2: 404}});
  await prune({...mock, platforms});
  assert.deepEqual(mock.calls.deletes, [2, 1]);
  await assert.rejects(prune({...fixture(rows, {errors: {2: 403}}), platforms}), {status: 403});
});

test('reject invalid retention counts and platform selections before accessing artifacts', async () => {
  const mock = fixture([]);
  await assert.rejects(prune({...mock, platforms: ['untrusted']}), /platforms/);
  process.env.KEEP_COUNT = '0';
  await assert.rejects(prune({...mock, platforms}), /KEEP_COUNT/);
  assert.equal(mock.calls.lists, 0);
});
