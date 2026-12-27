// Limit only public, numbered VV Remote preview releases. Tags, commits,
// stable releases and unrelated prerelease channels have separate lifetimes.
const preview = /^v(\d+)\.(\d+)\.(\d+)-preview\.([1-9]\d*)$/;
const isPreview = r => r.prerelease === true && r.draft === false &&
  preview.test(r.tag_name) && Number.isFinite(Date.parse(r.published_at));
const newest = (a, b) => Date.parse(b.published_at) - Date.parse(a.published_at) || b.id - a.id;

function complete(r) {
  const uploaded = (r.assets || []).filter(a => a.state === 'uploaded' && a.size > 0 &&
    /^sha256:[a-f0-9]{64}$/.test(a.digest));
  if (!uploaded.some(a => a.name === 'SHA256SUMS.txt')) return false;
  const packages = (r.assets || []).filter(a =>
    a.name.startsWith('VVRemote-' + r.tag_name + '-') && /\.(exe|apk|deb|rpm|dmg|ipa)$/.test(a.name));
  return packages.length > 0 && packages.every(a => uploaded.includes(a) &&
    typeof a.label === 'string' && a.label.startsWith(a.name + ' ') &&
    /^\(build [1-9]\d*\)$/.test(a.label.slice(a.name.length + 1)));
}

module.exports = async ({ github, context, core }) => {
  const { owner, repo } = context.repo;
  if (owner !== 'VVRemote' || repo !== 'VVRemote') throw new Error('Unexpected repository');
  const api = github.rest.repos;
  const all = await github.paginate(api.listReleases, { owner, repo, per_page: 100 });
  const [latest, ...older] = all.filter(isPreview).sort(newest);
  if (!latest || !older.length) return;
  if (context.eventName === 'release' && context.payload.release.id !== latest.id) {
    core.info('A more recent preview already exists. Ignoring the older event.');
    return;
  }
  const read = async id => (await api.getRelease({ owner, repo, release_id: id })).data;
  for (const candidate of older) {
    const keep = await read(latest.id);
    if (!isPreview(keep) || keep.tag_name !== latest.tag_name || !complete(keep))
      throw new Error('Current preview is not ready. Retaining earlier downloads.');
    const old = await read(candidate.id);
    if (!isPreview(old) || old.immutable || old.tag_name !== candidate.tag_name ||
        old.id === keep.id || newest(keep, old) >= 0) continue;
    await api.updateRelease({ owner, repo, release_id: old.id, draft: true, prerelease: true });
    core.info('Returned ' + old.tag_name + ' to draft. Kept ' + keep.tag_name + '.');
  }
};
