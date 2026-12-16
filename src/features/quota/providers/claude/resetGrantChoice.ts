import {
  anthropicResetGrantBlocker,
  type AnthropicResetGrant,
  type AnthropicResetGrantStatus,
} from '@/services/api/claudeResetGrants';

export function resetGrantKind(grant?: AnthropicResetGrant) {
  if (grant?.givesBackWeekly) return 'fable';
  return grant?.resetType ?? 'unknown';
}

/**
 * Name a grant by the limit it restores, judged from the windows it clears: a grant that
 * clears the weekly window is a weekly reset even when its declared type says "full".
 * The declared type is only a fallback.
 */
export function resetGrantScope(grant?: AnthropicResetGrant) {
  if (grant?.givesBackWeekly) return 'fable';
  const clears = grant?.clears ?? [];
  if (clears.includes('seven_day')) return 'weekly';
  if (clears.includes('seven_day_overage_included')) return 'fable';
  if (clears.includes('five_hour')) return 'session';
  return resetGrantKind(grant);
}

/** Never substitute the recommendation or another grant for an explicit choice. */
export function canChooseResetGrant(
  status: AnthropicResetGrantStatus | null,
  pendingGrantId: string | undefined,
  grantId: unknown,
  now: number
): grantId is string {
  if (typeof grantId !== 'string' || !grantId) return false;
  // An uncertain claim must retry its original identity even if discovery no longer lists it.
  if (pendingGrantId) return pendingGrantId === grantId;
  if (!status || anthropicResetGrantBlocker(status, grantId)) return false;
  const grant = status.grants.find((candidate) => candidate.id === grantId)!;
  return (
    (!grant.startsAt || Date.parse(grant.startsAt) <= now) &&
    (!grant.endsAt || Date.parse(grant.endsAt) > now) &&
    (!status.cooldownUntil || Date.parse(status.cooldownUntil) <= now)
  );
}
