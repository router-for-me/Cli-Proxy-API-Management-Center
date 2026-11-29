import type { UsageSummary } from '@/services/api/usageHistory';

/** Categorical slots available to series; past this, groups fold into "Other". */
export const SERIES_SLOTS = 8;

/**
 * Known clients and providers keep a fixed slot so their color follows the entity
 * across filters and reloads. Slot colors live in themes.scss as --usage-series-N.
 */
const KNOWN_SLOTS: Record<string, number> = {
  claude: 0,
  'Claude Code': 0,
  anthropic: 0,
  antigravity: 1,
  Antigravity: 1,
  Hermes: 3,
  codex: 4,
  Codex: 4,
  openai: 4,
  'T3 Code': 5,
  gemini: 6,
  'Gemini CLI': 6,
  'gemini-cli': 6,
  xai: 7,
};

export interface DisplayGroup {
  key: string;
  /** Number of source groups folded in; > 0 only for the "Other" row. */
  foldedCount: number;
  members: string[];
  tokens: number;
  sessions: number;
  cost: number;
  share: number;
  tokenSeries: number[];
  costSeries: number[];
  color: string;
}

export const OTHER_GROUP_KEY = '__other__';

export function seriesColor(slot: number | null): string {
  return slot === null ? 'var(--usage-series-other)' : `var(--usage-series-${slot})`;
}

/** buildDisplayGroups keeps up to eight series, folding the remainder into one "Other" row. */
export function buildDisplayGroups(summary: UsageSummary): DisplayGroup[] {
  const length = summary.series.buckets.length;
  const zeros = () => new Array<number>(length).fill(0);
  const groups: DisplayGroup[] = summary.groups.map((group) => ({
    key: group.key,
    foldedCount: 0,
    members: [group.key],
    tokens: group.totals.tokens,
    sessions: group.totals.sessions,
    cost: group.totals.cost,
    share: group.share,
    tokenSeries: summary.series.groups[group.key] ?? zeros(),
    costSeries: summary.series.cost[group.key] ?? zeros(),
    color: '',
  }));

  let visible = groups;
  if (groups.length > SERIES_SLOTS) {
    visible = groups.slice(0, SERIES_SLOTS - 1);
    const rest = groups.slice(SERIES_SLOTS - 1);
    const other: DisplayGroup = {
      key: OTHER_GROUP_KEY,
      foldedCount: rest.length,
      members: [],
      tokens: 0,
      sessions: 0,
      cost: 0,
      share: 0,
      tokenSeries: zeros(),
      costSeries: zeros(),
      color: seriesColor(null),
    };
    for (const group of rest) {
      other.members.push(group.key);
      other.tokens += group.tokens;
      other.sessions += group.sessions;
      other.cost += group.cost;
      other.share += group.share;
      for (let i = 0; i < length; i += 1) {
        other.tokenSeries[i] += group.tokenSeries[i] ?? 0;
        other.costSeries[i] += group.costSeries[i] ?? 0;
      }
    }
    visible.push(other);
  }

  // Known entities claim their slot first; the rest take free slots in order.
  const used = new Set<number>();
  const slots = new Map<DisplayGroup, number>();
  for (const group of visible) {
    if (group.foldedCount > 0) continue;
    const slot = KNOWN_SLOTS[group.key];
    if (slot !== undefined && !used.has(slot)) {
      used.add(slot);
      slots.set(group, slot);
    }
  }
  let next = 0;
  for (const group of visible) {
    if (group.foldedCount > 0 || slots.has(group)) continue;
    while (used.has(next) && next < SERIES_SLOTS) next += 1;
    if (next < SERIES_SLOTS) {
      used.add(next);
      slots.set(group, next);
    }
  }
  for (const group of visible) {
    if (group.foldedCount === 0) group.color = seriesColor(slots.get(group) ?? null);
  }
  return visible;
}

/** bucketTotals sums tokens and cost across every group per bucket. */
export function bucketTotals(summary: UsageSummary): { tokens: number[]; cost: number[] } {
  const length = summary.series.buckets.length;
  const tokens = new Array<number>(length).fill(0);
  const cost = new Array<number>(length).fill(0);
  for (const series of Object.values(summary.series.groups)) {
    for (let i = 0; i < length; i += 1) tokens[i] += series[i] ?? 0;
  }
  for (const series of Object.values(summary.series.cost)) {
    for (let i = 0; i < length; i += 1) cost[i] += series[i] ?? 0;
  }
  return { tokens, cost };
}

/**
 * cacheHitRates returns the share of input served from cache per bucket, or null
 * for buckets without any input so idle periods do not read as a 0% hit rate.
 */
export function cacheHitRates(summary: UsageSummary): Array<number | null> {
  const { input, cacheRead, cacheWrite } = summary.series.types;
  return summary.series.buckets.map((_, i) => {
    const all = (input[i] ?? 0) + (cacheRead[i] ?? 0) + (cacheWrite[i] ?? 0);
    return all > 0 ? (cacheRead[i] ?? 0) / all : null;
  });
}

export interface ModelRow {
  model: string;
  tokens: number;
  requests: number;
  cost: number;
  unpriced: boolean;
  /** The group that used this model most; its color marks the row. */
  leadGroup: string;
}

/** mergeModels combines per-group model usage into one ranked list. */
export function mergeModels(summary: UsageSummary): ModelRow[] {
  const merged = new Map<string, ModelRow>();
  const leadTokens = new Map<string, number>();
  for (const group of summary.groups) {
    for (const model of group.models) {
      let row = merged.get(model.model);
      if (!row) {
        row = {
          model: model.model,
          tokens: 0,
          requests: 0,
          cost: 0,
          unpriced: false,
          leadGroup: group.key,
        };
        merged.set(model.model, row);
      }
      row.tokens += model.tokens;
      row.requests += model.requests;
      row.cost += model.cost;
      row.unpriced = row.unpriced || model.unpriced;
      if (model.tokens > (leadTokens.get(model.model) ?? -1)) {
        leadTokens.set(model.model, model.tokens);
        row.leadGroup = group.key;
      }
    }
  }
  return [...merged.values()].sort((a, b) => b.tokens - a.tokens);
}

/** niceMax rounds a maximum up to a 1/2/2.5/5/10 step so axis labels stay readable. */
export function niceMax(value: number): number {
  if (!(value > 0)) return 1;
  const power = 10 ** Math.floor(Math.log10(value));
  const fraction = value / power;
  const step =
    fraction <= 1 ? 1 : fraction <= 2 ? 2 : fraction <= 2.5 ? 2.5 : fraction <= 5 ? 5 : 10;
  return step * power;
}

/** formatTokens renders token counts compactly (1.2K, 34M, 5.1B). */
export function formatTokens(value: number): string {
  const n = value || 0;
  const abs = Math.abs(n);
  const fmt = (v: number, suffix: string) => {
    const text = v >= 100 ? v.toFixed(0) : v >= 10 ? v.toFixed(1) : v.toFixed(2);
    return text.replace(/\.0+$/, '').replace(/(\.\d*[1-9])0+$/, '$1') + suffix;
  };
  if (abs >= 1e9) return fmt(n / 1e9, 'B');
  if (abs >= 1e6) return fmt(n / 1e6, 'M');
  if (abs >= 1e3) return fmt(n / 1e3, 'K');
  return String(Math.round(n));
}

export function formatMoney(value: number): string {
  return `$${(value || 0).toLocaleString(undefined, {
    minimumFractionDigits: 2,
    maximumFractionDigits: 2,
  })}`;
}

export function formatMoneyShort(value: number): string {
  if (value >= 1000) return `$${formatTokens(value)}`;
  if (value >= 100) return `$${Math.round(value)}`;
  return formatMoney(value);
}

/** formatShare renders a 0–1 share as a percentage, keeping tiny shares visible. */
export function formatShare(value: number): string {
  if (!(value > 0)) return '0%';
  if (value < 0.001) return '<0.1%';
  return `${(value * 100).toFixed(1)}%`;
}
