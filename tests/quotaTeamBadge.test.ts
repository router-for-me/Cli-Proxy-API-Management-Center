import { describe, expect, test } from 'bun:test';
import { getQuotaTeamBadge } from '@/features/quota/teamBadge';

describe('quota team badge metadata', () => {
  test('normalizes a named team pool', () => {
    expect(getQuotaTeamBadge('  builder  ')).toEqual({ team: 'builder', shared: false });
  });

  test('recognizes the general pool as shared', () => {
    expect(getQuotaTeamBadge(' GENERAL ')).toEqual({ team: 'GENERAL', shared: true });
  });

  test('omits missing or non-string metadata', () => {
    expect(getQuotaTeamBadge(undefined)).toBeNull();
    expect(getQuotaTeamBadge('   ')).toBeNull();
    expect(getQuotaTeamBadge({ team: 'builder' })).toBeNull();
  });
});
