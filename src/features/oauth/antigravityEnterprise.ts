/**
 * Antigravity enterprise login: local validation of the Google Cloud project ID.
 *
 * Mirrors the backend (`NormalizeQuotaProjectID` + `ValidLoginProjectID` in
 * internal/auth/antigravity) so an obviously wrong value never starts a login. The backend
 * stays authoritative and additionally verifies the enterprise licence for the project.
 */

import { isRecord } from '@/utils/helpers';

const PROJECT_ID = /^[a-z][a-z0-9-]{4,28}[a-z0-9]$/;
const PROJECT_PREFIX = 'projects/';
/** Placeholder projects the backend refuses for a login. */
const RESERVED_PROJECT_IDS = new Set([
  'default-cli-project',
  'outside-of-project',
  'agy-sobi-project',
]);

export type EnterpriseProjectCheck =
  { kind: 'empty' } | { kind: 'valid'; projectId: string } | { kind: 'invalid' };

/** Accepts a bare project ID or a `projects/<id>` resource name; returns the bare ID. */
export function checkEnterpriseProjectId(raw: string): EnterpriseProjectCheck {
  let value = raw.trim();
  if (!value) return { kind: 'empty' };
  if (value.slice(0, PROJECT_PREFIX.length).toLowerCase() === PROJECT_PREFIX) {
    value = value.slice(PROJECT_PREFIX.length);
  }
  if (!PROJECT_ID.test(value) || RESERVED_PROJECT_IDS.has(value)) return { kind: 'invalid' };
  return { kind: 'valid', projectId: value };
}

/** The backend's 400 for a project it refuses: `invalid project_id` or a missing one. */
export function isInvalidEnterpriseProjectError(error: unknown): boolean {
  if (!isRecord(error) || error.status !== 400) return false;
  return [error.apiCode, error.message].some(
    (text) => typeof text === 'string' && text.includes('project_id')
  );
}
