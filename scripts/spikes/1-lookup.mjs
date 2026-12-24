import {
  dropJob,
  lastError,
  lookup,
  newJob,
  perPlatform,
  save,
  videos,
} from '../lib/spike-kit.mjs';

const wanted = process.argv[3];
const list = videos('1', wanted);

const percentile = (values, ratio) => {
  if (values.length === 0) return null;
  const sorted = [...values].sort((a, b) => a - b);
  const index = Math.min(sorted.length - 1, Math.max(0, Math.ceil(sorted.length * ratio) - 1));
  return sorted[index];
};

const rows = await perPlatform(list, async (video) => {
  const job = newJob(`1-${video.id}`);
  const result = await lookup(job, video.url);
  dropJob(job);
  const row = {
    id: video.id,
    platform: video.platform,
    code: result.code,
    ms: result.ms,
    bytes: result.stdout.length,
    error: lastError(result),
  };
  if (result.code !== 0) return row;
  const info = JSON.parse(result.stdout);
  const heatmap = Array.isArray(info.heatmap) ? info.heatmap : null;
  return {
    ...row,
    extractor: info.extractor_key ?? null,
    durationSec: typeof info.duration === 'number' ? Math.round(info.duration) : null,
    chapters: Array.isArray(info.chapters) ? info.chapters.length : 0,
    hasStoryboard: Array.isArray(info.formats)
      ? info.formats.some((fmt) => fmt.format_note === 'storyboard')
      : false,
    hasHeatmap: Boolean(heatmap && heatmap.length > 0),
    heatmapPoints: heatmap?.length ?? 0,
  };
});

const summary = Object.entries(Object.groupBy(rows, (row) => row.platform)).map(
  ([platform, group]) => {
    const ok = group.filter((row) => row.code === 0);
    const times = ok.map((row) => row.ms);
    const p50Ms = percentile(times, 0.5);
    const p95Ms = percentile(times, 0.95);
    const verdict =
      p50Ms === null ? 'stop' : p50Ms <= 5000 ? 'proceed' : p50Ms <= 20000 ? 'adjust' : 'stop';
    return {
      platform,
      total: group.length,
      ok: ok.length,
      p50Ms,
      p95Ms,
      minMs: times.length ? Math.min(...times) : null,
      maxMs: times.length ? Math.max(...times) : null,
      heatmapOk: ok.filter((row) => row.hasHeatmap).length,
      verdict,
    };
  },
);

save(`1-lookup${wanted ? `-${wanted}` : ''}`, { rows, summary });
console.table(rows);
console.table(summary);
