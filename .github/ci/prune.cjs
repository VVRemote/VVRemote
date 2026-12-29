// A trailing '-' denotes a prefix. Historical names without one match exactly.
function families(platforms) {
  if (platforms === undefined) {
    return [process.env.ARTIFACT_PREFIXES.split(',').map(s => s.trim()).filter(Boolean)];
  }
  if (!Array.isArray(platforms) || !platforms.length ||
      platforms.some(os => !['ubuntu-latest', 'windows-latest'].includes(os))) {
    throw new Error('Expected a list of desktop platforms');
  }
  return [
    ['vvremote-web-', 'vvremote-web-dist', 'vvremote-l1-web-dist', 'vvremote-ui-dist'],
    ...Array.from(new Set(platforms), os => [
      'vv-remote-' + os + '-', 'vv-remote-' + os, 'vv-stage-worker-' + os + '-',
      'vvremote-l2-daemon-' + os, 'vvremote-l3-stage-worker-' + os,
    ]),
  ];
}

// A signed release may wait for approval longer than three pushes to main.
const versionTag = /^(?:refs\/tags\/)?v\d+\.\d+\.\d+(?:-preview\.\d+)?$/;
function eligible(a) {
  const run = a.workflow_run;
  return a.expired === false && Number.isSafeInteger(a.id) && a.id > 0 &&
    typeof a.name === 'string' && Number.isFinite(Date.parse(a.created_at)) &&
    Number.isSafeInteger(run?.id) && run.id > 0 && typeof run.head_branch === 'string' &&
    run.head_branch.trim().length > 0 && !versionTag.test(run.head_branch);
}

module.exports = async ({github, context, core, platforms}) => {
  const groups = families(platforms);
  const keep = Number(process.env.KEEP_COUNT || 3);
  if (!Number.isSafeInteger(keep) || keep < 1) throw new Error('Invalid KEEP_COUNT');
  const { owner, repo } = context.repo;
  const api = github.rest.actions;
  const all = await github.paginate(api.listArtifactsForRepo, { owner, repo, per_page: 100 });
  // Concurrent uploads can shift page boundaries and repeat an artifact.
  const rows = [...new Map(all.map(a => [a.id, a])).values()].filter(eligible)
    .sort((a, b) => Date.parse(b.created_at) - Date.parse(a.created_at) || b.id - a.id);
  const finished = new Map();
  async function ready(run) {
    // Cleanup follows this run's successful packaging. Other runs can still
    // be downloading the frontend and must not displace completed builds.
    if (run.id === Number(context.runId)) return true;
    if (!finished.has(run.id)) {
      try {
        const { data } = await api.getWorkflowRun({ owner, repo, run_id: run.id });
        finished.set(run.id, data?.id === run.id && data.status === 'completed' &&
          data.head_branch === run.head_branch);
      } catch (error) {
        if (error.status !== 404) throw error;
        finished.set(run.id, false);
      }
    }
    return finished.get(run.id);
  }

  for (const prefixes of groups) {
    const matches = rows.filter(a => prefixes.some(p => p.endsWith('-') ? a.name.startsWith(p) : a.name === p));
    if (matches.length <= keep) continue;
    let retained = 0;
    for (const a of matches) {
      if (!(await ready(a.workflow_run))) continue;
      if (++retained <= keep) continue;
      try {
        await api.deleteArtifact({ owner, repo, artifact_id: a.id });
        core.info(`Deleted ${a.name} (#${a.id})`);
      } catch (error) {
        // Another cleanup may have removed this artifact since the listing.
        if (error.status !== 404) throw error;
      }
    }
  }
};
