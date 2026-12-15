/**
 * Manual callback input -> `redirect_url` submitted to the backend.
 *
 * Absolute `http(s)` callback URLs pass through verbatim. Providers whose
 * authorization callback page only displays a bare code (or strips query
 * parameters from the address bar, such as xAI and OAuth plugins) are wrapped
 * with the active attempt `state` so the backend can match the pending session.
 * Devin enforces strict full-URL validation in `devinOAuth.ts` and is never
 * synthesized here.
 */

export const XAI_CALLBACK_URL = 'http://127.0.0.1:56121/callback';
export const MANUAL_CALLBACK_URL = 'http://127.0.0.1/callback';

// Only accept http(s): displayed text such as `code: xyz` parses as a URL with scheme `code:`.
const isAbsoluteHttpUrl = (value: string): boolean => {
  try {
    return ['http:', 'https:'].includes(new URL(value).protocol);
  } catch {
    return false;
  }
};

const readQueryLikeCallbackInput = (value: string) => {
  const trimmed = value.trim();
  if (!trimmed) return null;
  const queryStart = trimmed.indexOf('?');
  const hashStart = trimmed.indexOf('#');
  const rawParams =
    queryStart >= 0
      ? trimmed.slice(queryStart + 1)
      : hashStart >= 0
        ? trimmed.slice(hashStart + 1)
        : trimmed;

  if (!/(^|[&#?])(code|state|error)=/i.test(rawParams)) return null;
  return new URLSearchParams(rawParams.replace(/^[?#]/, ''));
};

const extractDisplayedCode = (value: string): string => {
  const trimmed = value.trim();
  const codeMatch = trimmed.match(/\bcode\s*[:=]\s*([^\s&]+)/i);
  return (codeMatch?.[1] ?? trimmed).trim();
};

const buildCallbackUrl = (baseUrl: string, input: string, state?: string): string | null => {
  const trimmed = input.trim();
  if (!trimmed) return null;
  if (isAbsoluteHttpUrl(trimmed)) return trimmed;

  const params = readQueryLikeCallbackInput(trimmed);
  if (params) {
    const code = params.get('code')?.trim();
    const error = params.get('error')?.trim();
    const errorDescription = params.get('error_description')?.trim();
    const callbackState = params.get('state')?.trim() || state?.trim();
    if (!callbackState) return null;

    const callbackUrl = new URL(baseUrl);
    callbackUrl.searchParams.set('state', callbackState);
    if (code) callbackUrl.searchParams.set('code', code);
    if (error) callbackUrl.searchParams.set('error', error);
    if (errorDescription) callbackUrl.searchParams.set('error_description', errorDescription);
    return callbackUrl.toString();
  }

  const code = extractDisplayedCode(trimmed);
  const callbackState = state?.trim();
  if (!code || !callbackState) return null;

  const callbackUrl = new URL(baseUrl);
  callbackUrl.searchParams.set('code', code);
  callbackUrl.searchParams.set('state', callbackState);
  return callbackUrl.toString();
};

export const resolveCallbackUrl = (
  provider: string,
  input: string,
  state?: string
): string | null => {
  if (provider === 'devin') return input.trim();
  const baseUrl = provider === 'xai' ? XAI_CALLBACK_URL : MANUAL_CALLBACK_URL;
  return buildCallbackUrl(baseUrl, input, state);
};
