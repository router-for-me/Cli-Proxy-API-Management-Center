import { summarizeCooldowns } from '@/features/authFiles/cooldowns';
import type { AuthFileCooldownSnapshot, AuthFileItem } from '@/types/authFile';
import { getQuotaDisplayName } from '@/utils/quota/identity';
import { createSharedClock } from '@/utils/time/sharedClock';

// Sorting and visible cards share a single timer, idle until the first subscription.
export const cooldownClock = createSharedClock({ intervalMs: 1000 });

export function hasCooldownRecords(file: AuthFileItem): boolean {
  return Array.isArray(file.cooldownSnapshot?.records) && file.cooldownSnapshot.records.length > 0;
}

export function isResettablyCooling(file: AuthFileItem): boolean {
  return Boolean(String(file.authIndex ?? '').trim()) && hasCooldownRecords(file);
}

export function countCoolingCredentials(files: readonly AuthFileItem[]): number {
  return files.filter(hasCooldownRecords).length;
}

export function normalizeCooldownProvider(file: AuthFileItem): string {
  return (file.provider ?? file.type ?? 'unknown').trim().toLowerCase() || 'unknown';
}

export type CooldownEntry = {
  file: AuthFileItem;
  authIndex: string;
  provider: string;
  displayName: string;
  snapshot: AuthFileCooldownSnapshot;
  summary: ReturnType<typeof summarizeCooldowns>;
};

export function collectCooldownEntries(
  files: readonly AuthFileItem[],
  nowMs: number
): CooldownEntry[] {
  const entries: CooldownEntry[] = [];
  for (const file of files) {
    const snapshot = file.cooldownSnapshot;
    if (!snapshot || !hasCooldownRecords(file)) continue;
    entries.push({
      file,
      snapshot,
      authIndex: String(file.authIndex ?? '').trim(),
      provider: normalizeCooldownProvider(file),
      displayName: getQuotaDisplayName(file),
      summary: summarizeCooldowns(snapshot, nowMs),
    });
  }
  return entries.sort(
    (a, b) =>
      Number(a.summary.earliestSeconds === 0) - Number(b.summary.earliestSeconds === 0) ||
      a.summary.earliestSeconds - b.summary.earliestSeconds ||
      Number(b.summary.credentialWide) - Number(a.summary.credentialWide) ||
      a.displayName.localeCompare(b.displayName)
  );
}

export function buildCooldownProviderCounts(
  entries: readonly CooldownEntry[]
): Record<string, number> {
  const counts = new Map<string, number>();
  for (const { provider } of entries) counts.set(provider, (counts.get(provider) ?? 0) + 1);
  return { ...Object.fromEntries(counts), all: entries.length };
}

export function getCooldownProviderTabs(entries: readonly CooldownEntry[]): string[] {
  const providers = new Set(entries.map((entry) => entry.provider));
  providers.delete('all');
  return ['all', ...Array.from(providers).sort()];
}

export function filterCooldownEntries(
  entries: readonly CooldownEntry[],
  providerTab: string,
  search: string
): CooldownEntry[] {
  const query = search.trim().toLowerCase();
  return entries.filter(({ provider, displayName, file, summary }) => {
    if (providerTab !== 'all' && providerTab !== provider) return false;
    // AuthFileItem.account can contain an API key; never expose it through search.
    return (
      !query ||
      [displayName, file.name, file.email, provider].some((value) =>
        value?.toLowerCase().includes(query)
      ) ||
      summary.rows.some(({ record }) => record.modelKey?.toLowerCase().includes(query))
    );
  });
}
