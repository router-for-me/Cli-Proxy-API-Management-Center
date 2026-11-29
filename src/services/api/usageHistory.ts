import { apiClient } from './client';

const USAGE_HISTORY_TIMEOUT_MS = 30 * 1000;

export type UsageGroupBy = 'client' | 'provider' | 'model' | 'account';

export interface UsageTotals {
  tokens: number;
  uncachedInput: number;
  cacheRead: number;
  cacheWrite: number;
  output: number;
  reasoning: number;
  requests: number;
  failed: number;
  sessions: number;
  cost: number;
  cacheSavings: number;
  unpricedTokens: number;
}

export interface UsageModelSummary {
  model: string;
  tokens: number;
  requests: number;
  cost: number;
  unpriced: boolean;
}

export interface UsageGroupSummary {
  key: string;
  totals: UsageTotals;
  share: number;
  models: UsageModelSummary[];
}

export interface UsageTypeSeries {
  input: number[];
  cacheRead: number[];
  cacheWrite: number[];
  output: number[];
}

export interface UsageSeries {
  /** Bucket start times in unix milliseconds. */
  buckets: number[];
  /** Token totals per bucket, keyed by group. */
  groups: Record<string, number[]>;
  /** Estimated cost per bucket, keyed by group. */
  cost: Record<string, number[]>;
  types: UsageTypeSeries;
  requests: number[];
}

export interface UsageSummary {
  from: number;
  to: number;
  groupBy: UsageGroupBy;
  bucket: 'day' | 'hour';
  totals: UsageTotals;
  groups: UsageGroupSummary[];
  series: UsageSeries;
}

export interface UsageHistoryResult {
  enabled: boolean;
  summary: UsageSummary | null;
}

export interface UsageHistoryQuery {
  days: number;
  groupBy: UsageGroupBy;
  timeZone?: string;
}

const isRecord = (value: unknown): value is Record<string, unknown> =>
  typeof value === 'object' && value !== null && !Array.isArray(value);

const num = (value: unknown): number =>
  typeof value === 'number' && Number.isFinite(value) ? value : 0;

const numArray = (value: unknown, length: number): number[] => {
  const source = Array.isArray(value) ? value : [];
  return Array.from({ length }, (_, index) => num(source[index]));
};

const numMap = (value: unknown, length: number): Record<string, number[]> => {
  const out: Record<string, number[]> = {};
  if (!isRecord(value)) return out;
  for (const [key, series] of Object.entries(value)) {
    out[key] = numArray(series, length);
  }
  return out;
};

function normalizeTotals(value: unknown): UsageTotals {
  const raw = isRecord(value) ? value : {};
  return {
    tokens: num(raw.tokens),
    uncachedInput: num(raw.uncached_input),
    cacheRead: num(raw.cache_read),
    cacheWrite: num(raw.cache_write),
    output: num(raw.output),
    reasoning: num(raw.reasoning),
    requests: num(raw.requests),
    failed: num(raw.failed),
    sessions: num(raw.sessions),
    cost: num(raw.cost),
    cacheSavings: num(raw.cache_savings),
    unpricedTokens: num(raw.unpriced_tokens),
  };
}

function normalizeModel(value: unknown): UsageModelSummary | null {
  if (!isRecord(value)) return null;
  return {
    model: typeof value.model === 'string' ? value.model : '',
    tokens: num(value.tokens),
    requests: num(value.requests),
    cost: num(value.cost),
    unpriced: value.unpriced === true,
  };
}

function normalizeGroupBy(value: unknown): UsageGroupBy {
  return value === 'provider' || value === 'model' || value === 'account' ? value : 'client';
}

/** normalizeUsageSummary maps the backend usage history payload to the UI model. */
export function normalizeUsageSummary(value: unknown): UsageSummary | null {
  if (!isRecord(value)) return null;
  const series = isRecord(value.series) ? value.series : {};
  const buckets = Array.isArray(series.buckets) ? series.buckets.map(num) : [];
  const length = buckets.length;
  const types = isRecord(series.types) ? series.types : {};
  const groups = Array.isArray(value.groups) ? value.groups : [];
  return {
    from: num(value.from),
    to: num(value.to),
    groupBy: normalizeGroupBy(value.group_by),
    bucket: value.bucket === 'hour' ? 'hour' : 'day',
    totals: normalizeTotals(value.totals),
    groups: groups.filter(isRecord).map((group) => {
      // The backend embeds the totals struct, so its fields may sit at either level.
      const totals = normalizeTotals(isRecord(group.totals) ? group.totals : group);
      return {
        key: typeof group.key === 'string' ? group.key : '',
        totals,
        share: num(group.share),
        models: (Array.isArray(group.models) ? group.models : [])
          .map(normalizeModel)
          .filter((model): model is UsageModelSummary => model !== null),
      };
    }),
    series: {
      buckets,
      groups: numMap(series.groups, length),
      cost: numMap(series.cost, length),
      types: {
        input: numArray(types.input, length),
        cacheRead: numArray(types.cache_read, length),
        cacheWrite: numArray(types.cache_write, length),
        output: numArray(types.output, length),
      },
      requests: numArray(series.requests, length),
    },
  };
}

export const usageHistoryApi = {
  async getHistory(query: UsageHistoryQuery): Promise<UsageHistoryResult> {
    const params: Record<string, string | number> = { days: query.days, group_by: query.groupBy };
    if (query.timeZone) params.tz = query.timeZone;
    const data = await apiClient.get<unknown>('/observability/usage/history', {
      params,
      timeout: USAGE_HISTORY_TIMEOUT_MS,
    });
    const raw = isRecord(data) ? data : {};
    if (raw.enabled !== true) return { enabled: false, summary: null };
    return { enabled: true, summary: normalizeUsageSummary(raw.summary) };
  },
};
