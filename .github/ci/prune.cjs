// Keep the most recent three releases per artifact family. Scope the write
// permission to the publishing step's job, never a dependency build.
module.exports = async ({github, context, core}) => {
  const prefixes = process.env.ARTIFACT_PREFIXES.split(',').map(s => s.trim()).filter(Boolean);
  const keep = Number(process.env.KEEP_COUNT || 3);
  const { owner, repo } = context.repo;
  const all = await github.paginate(github.rest.actions.listArtifactsForRepo, { owner, repo, per_page: 100 });
  const matched = all
    // The approval window for a signed release can outlive three pushes to main.
    .filter(a => !/^v\d+\.\d+\.\d+(?:-preview\.\d+)?$/.test(a.workflow_run?.head_branch ?? ''))
    .filter(a => !a.expired && prefixes.some(p => p.endsWith('-') ? a.name.startsWith(p) : a.name === p))
    .sort((a, b) => Date.parse(b.created_at) - Date.parse(a.created_at) || b.id - a.id);
  for (const old of matched.slice(keep)) {
    await github.rest.actions.deleteArtifact({ owner, repo, artifact_id: old.id });
    core.info(`Deleted ${old.name} (#${old.id})`);
  }
};
