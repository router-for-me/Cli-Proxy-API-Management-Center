export type QuotaTeamBadge = {
  team: string;
  shared: boolean;
};

/** Normalize the optional team metadata returned by the v8 credentials API. */
export const getQuotaTeamBadge = (value: unknown): QuotaTeamBadge | null => {
  if (typeof value !== 'string') return null;
  const team = value.trim();
  if (!team) return null;
  return { team, shared: team.toLowerCase() === 'general' };
};
