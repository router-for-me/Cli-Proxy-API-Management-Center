import type { AuthFileModelQuotaObservation } from '@/types/authFile';
import { parseTimestampMs } from '@/utils/timestamp';

/** The server bounds each snapshot to 64 headers; keep the same bound on read. */
const MAX_SIGNALS = 64;

function normalizeObservation(value: unknown): AuthFileModelQuotaObservation | null {
  if (!value || typeof value !== 'object' || Array.isArray(value)) return null;
  const entry = value as Record<string, unknown>;
  const rawSignals = entry.signals;
  if (!rawSignals || typeof rawSignals !== 'object' || Array.isArray(rawSignals)) return null;

  const signals: Record<string, string> = {};
  let count = 0;
  for (const [key, raw] of Object.entries(rawSignals as Record<string, unknown>)) {
    if (count >= MAX_SIGNALS) break;
    const name = key.trim().toLowerCase();
    if (!name || typeof raw !== 'string') continue;
    signals[name] = raw.trim();
    count += 1;
  }
  if (count === 0) return null;

  const observedAtMs = parseTimestampMs(entry.observed_at);
  return { observedAtMs: Number.isFinite(observedAtMs) ? observedAtMs : null, signals };
}

/**
 * Normalize the credential list's `model_quotas` map (model ID to the passive
 * quota headers of that model's latest reply). Entries without signals are
 * dropped; an empty or malformed map is reported as absent.
 */
export function normalizeAuthFileModelQuotas(
  value: unknown
): Record<string, AuthFileModelQuotaObservation> | undefined {
  if (!value || typeof value !== 'object' || Array.isArray(value)) return undefined;
  const result: Record<string, AuthFileModelQuotaObservation> = {};
  for (const [model, raw] of Object.entries(value as Record<string, unknown>)) {
    const id = model.trim();
    if (!id) continue;
    const observation = normalizeObservation(raw);
    if (observation) result[id] = observation;
  }
  return Object.keys(result).length > 0 ? result : undefined;
}
