import { apiCallApi, authFilesApi } from '@/services/api';
import type { AuthFileItem } from '@/types';
import { normalizeAuthIndex } from '@/utils/authIndex';
import {
  CODEX_USAGE_URL,
  isCodexFile,
  isDisabledAuthFile,
  parseCodexUsagePayload,
  resolveCodexChatgptAccountId,
} from '@/utils/quota';
import { buildCodexRequestHeader } from './data';

// Reset operates on the entire credential. Never mix quota expiry with other restrictions.
function candidate(file: AuthFileItem) {
  const authIndex = normalizeAuthIndex(file.authIndex);
  const records = file.cooldownSnapshot?.records;
  const account = resolveCodexChatgptAccountId(file);
  if (
    !isCodexFile(file) ||
    isDisabledAuthFile(file) ||
    file.status === 'disabled' ||
    !authIndex ||
    !account ||
    !records?.length ||
    records.some(
      (r) =>
        !['quota', 'credential_quota'].includes(r.reason) ||
        (r.httpStatus !== undefined && r.httpStatus !== 429)
    )
  )
    return null;

  // credential_quota entries are inherited timers. Test the models that actually returned 429.
  const models = [
    ...new Set(
      records.flatMap((r) =>
        r.scope === 'model' && r.reason === 'quota' && r.modelKey ? [r.modelKey] : []
      )
    ),
  ];
  if (!models.length) return null;
  const timers = records
    .map((r) => JSON.stringify([r.scope, r.modelKey, r.reason, r.retryAt]))
    .sort();
  return {
    authIndex,
    models,
    fingerprint: JSON.stringify([
      file.name,
      account,
      file.lastRefresh ?? file.last_refresh,
      timers,
    ]),
  };
}

function quotaAvailable(body: unknown) {
  const payload = parseCodexUsagePayload(body);
  const limit = payload?.rate_limit ?? payload?.rateLimit;
  if (!limit || limit.allowed !== true || (limit.limit_reached ?? limit.limitReached) !== false)
    return false;
  const primary = limit.primary_window ?? limit.primaryWindow;
  const secondary = limit.secondary_window ?? limit.secondaryWindow;
  const windows = [primary, secondary].filter(Boolean);
  return (
    windows.length > 0 &&
    windows.every((w) => {
      const used = w?.used_percent ?? w?.usedPercent;
      return typeof used === 'number' && used >= 0 && used < 100;
    })
  );
}

async function probe(authIndex: string, header: Record<string, string>, model: string) {
  const result = await apiCallApi.request(
    {
      authIndex,
      method: 'POST',
      url: 'https://chatgpt.com/backend-api/codex/responses',
      header: { ...header, Accept: 'text/event-stream', originator: 'codex_cli_rs' },
      data: JSON.stringify({
        model,
        stream: true,
        store: false,
        instructions: 'Reply with OK only.',
        input: [{ role: 'user', content: [{ type: 'input_text', text: 'OK' }] }],
      }),
    },
    { timeout: 35000 }
  );
  if (result.statusCode !== 200) return false;
  for (const line of result.bodyText.split(/\r?\n/)) {
    if (!line.startsWith('data:')) continue;
    const data = line.slice(5).trim();
    if (!data || data === '[DONE]') continue;
    const event = JSON.parse(data);
    if (event.type === 'response.completed') {
      return (
        event.response?.status === 'completed' &&
        event.response.model === model &&
        event.response.output?.some(
          (item: { type: string; content?: { type: string; text: string }[] }) =>
            item.type === 'message' &&
            item.content?.some((c) => c.type === 'output_text' && c.text.trim())
        ) === true
      );
    }
  }
  return false;
}

export async function recheckCooldowns(current: () => boolean) {
  const result = { updated: 0, kept: 0, failed: 0 };
  if (!current()) return result;
  const { files } = await authFilesApi.list();
  const seen = new Set<string>();
  for (const file of files) {
    if (!current()) break;
    if (!isCodexFile(file) || isDisabledAuthFile(file)) continue;
    if (file.cooldownSnapshot?.records?.length === 0) continue;
    const entry = candidate(file);
    if (!entry) {
      result.kept++;
      continue;
    }
    const { authIndex, models, fingerprint } = entry;
    if (seen.has(authIndex)) continue;
    seen.add(authIndex);
    const lookup = { name: file.name, authIndex };
    try {
      const header = buildCodexRequestHeader(file);
      const usage = await apiCallApi.request({
        authIndex,
        method: 'GET',
        url: CODEX_USAGE_URL,
        header,
      });
      if (usage.statusCode !== 200) {
        result.failed++;
        continue;
      }
      if (!quotaAvailable(usage.body ?? usage.bodyText)) {
        result.kept++;
        continue;
      }
      let verified = true;
      for (const model of models) {
        if (!current()) return result;
        if (!(await probe(authIndex, header, model))) {
          verified = false;
          break;
        }
      }
      if (!current()) return result;
      if (!verified) {
        result.kept++;
        continue;
      }
      const find = async () =>
        (await authFilesApi.list(lookup)).files.find(
          (f) => f.name === file.name && normalizeAuthIndex(f.authIndex) === authIndex
        );
      const latest = await find();
      if (!current()) return result;
      if (!latest || candidate(latest)?.fingerprint !== fingerprint) {
        result.kept++;
        continue;
      }
      const reset = await authFilesApi.resetCooldown(authIndex);
      if (!current()) return result;
      if (reset.status !== 'ok' || reset.auth_index !== authIndex) {
        result.failed++;
        continue;
      }
      const after = await find();
      if (
        after?.cooldownSnapshot?.records?.length === 0 &&
        !after.unavailable &&
        !isDisabledAuthFile(after)
      )
        result.updated++;
      else result.failed++;
    } catch {
      result.failed++;
    }
  }
  return result;
}
