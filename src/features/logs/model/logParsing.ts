import { HTTP_METHODS, type HttpMethod, type LogLevel, type ParsedLogLine } from './logTypes';

const HTTP_METHOD_REGEX = new RegExp(`\\b(${HTTP_METHODS.join('|')})\\b`);
const HTTP_REQUEST_PREFIX_REGEX = new RegExp(
  `^(?:${HTTP_METHODS.join('|')})\\s+(?:"[^"]*"|/\\S+)`
);

const LOG_TIMESTAMP_REGEX = /^\[?(\d{4}-\d{2}-\d{2}[ T]\d{2}:\d{2}:\d{2}(?:\.\d{1,3})?)\]?/;
const LOG_REQUEST_ID_PREFIX_REGEX = /^\[([a-f0-9]{8}|--------)\]\s*/i;
const LOG_LEVEL_REGEX =
  /^\[?(trace|debug|info|warn|warning|error|fatal|panic)\s*\]?(?=\s|\[|$)\s*/i;
const LOG_SOURCE_REGEX = /^\[([^\]\s]+\.go:\d+)\]/;
const LOG_LATENCY_REGEX =
  /\b(?:\d+(?:\.\d+)?\s*(?:ns|µs|us|ms|s|m|h))(?:\s*\d+(?:\.\d+)?\s*(?:ns|µs|us|ms|s|m|h))*\b/i;
const LOG_IPV4_REGEX = /\b(?:\d{1,3}\.){3}\d{1,3}\b/;
const LOG_IPV6_REGEX = /(?<![\w:])(?:[a-f0-9]{0,4}:){2,7}[a-f0-9]{0,4}(?![\w:])/i;
const LOG_REQUEST_ID_REGEX = /^([a-f0-9]{8}|--------)$/i;
const LOG_NAMED_REQUEST_ID_REGEX = /\brequest[_-]?id=([A-Za-z0-9][A-Za-z0-9._:-]{0,127})\b/i;
const LOG_NAMED_REQUEST_ID_ONLY_REGEX = /^request[_-]?id=\S+$/i;
const LOG_DASH_ONLY_REGEX = /^-+$/;
const LOG_STATUS_SEGMENT_REGEX = /^(\d{3})$/;
const LOG_TIMESTAMP_SECONDS_REGEX = /^(\d{4}-\d{2}-\d{2})[ T](\d{2}:\d{2}:\d{2})/;
const LOG_PATH_AFTER_METHOD_REGEX = /^"([^"]*)"|^(\/\S*)/;
const LOG_TIME_OF_DAY_REGEX = /^\d{1,2}:\d{2}:\d{2}(?:\.\d{1,3})?$/;
const GIN_TIMESTAMP_SEGMENT_REGEX =
  /^\[GIN\]\s+(\d{4})\/(\d{2})\/(\d{2})\s*-\s*(\d{2}:\d{2}:\d{2}(?:\.\d{1,3})?)\s*$/;

const HTTP_STATUS_PATTERNS: RegExp[] = [
  /\|\s*([1-5]\d{2})\s*\|/,
  /\b([1-5]\d{2})\s*-/,
  new RegExp(`\\b(?:${HTTP_METHODS.join('|')})\\s+\\S+\\s+([1-5]\\d{2})\\b`),
  /\b(?:status|code|http)[:\s]+([1-5]\d{2})\b/i,
  /\b([1-5]\d{2})\s+(?:OK|Created|Accepted|No Content|Moved|Found|Bad Request|Unauthorized|Forbidden|Not Found|Method Not Allowed|Internal Server Error|Bad Gateway|Service Unavailable|Gateway Timeout)\b/i,
];

const detectHttpStatusCode = (text: string): number | undefined => {
  for (const pattern of HTTP_STATUS_PATTERNS) {
    const match = text.match(pattern);
    if (!match) continue;
    const code = Number.parseInt(match[1], 10);
    if (!Number.isFinite(code)) continue;
    if (code >= 100 && code <= 599) return code;
  }
  return undefined;
};

const extractIp = (text: string): string | undefined => {
  const ipv4Match = text.match(LOG_IPV4_REGEX);
  if (ipv4Match) return ipv4Match[0];

  const ipv6Match = text.match(LOG_IPV6_REGEX);
  if (!ipv6Match) return undefined;

  const candidate = ipv6Match[0];

  // Avoid treating time strings like "12:34:56" as IPv6 addresses.
  if (LOG_TIME_OF_DAY_REGEX.test(candidate)) return undefined;

  // If no compression marker is present, a valid IPv6 address must contain 8 hextets.
  if (!candidate.includes('::') && candidate.split(':').length !== 8) return undefined;

  return candidate;
};

const normalizeTimestampToSeconds = (value: string): string => {
  const trimmed = value.trim();
  const match = trimmed.match(LOG_TIMESTAMP_SECONDS_REGEX);
  if (!match) return trimmed;
  return `${match[1]} ${match[2]}`;
};

const extractLatency = (text: string): string | undefined => {
  const match = text.match(LOG_LATENCY_REGEX);
  if (!match) return undefined;
  return match[0].replace(/\s+/g, '');
};

const extractLogLevel = (value: string): LogLevel | undefined => {
  const normalized = value.trim().toLowerCase();
  if (normalized === 'warning') return 'warn';
  if (normalized === 'warn') return 'warn';
  if (normalized === 'info') return 'info';
  if (normalized === 'error') return 'error';
  if (normalized === 'fatal' || normalized === 'panic') return 'fatal';
  if (normalized === 'debug') return 'debug';
  if (normalized === 'trace') return 'trace';
  return undefined;
};

const inferLogLevel = (line: string): LogLevel | undefined => {
  const lowered = line.toLowerCase();
  if (/\b(?:fatal|panic)\b/.test(lowered)) return 'fatal';
  if (/\berror\b/.test(lowered)) return 'error';
  if (/\bwarn(?:ing)?\b/.test(lowered) || line.includes('警告')) return 'warn';
  if (/\binfo\b/.test(lowered)) return 'info';
  if (/\bdebug\b/.test(lowered)) return 'debug';
  if (/\btrace\b/.test(lowered)) return 'trace';
  return undefined;
};

const extractNamedRequestId = (text: string): string | undefined => {
  const match = text.match(LOG_NAMED_REQUEST_ID_REGEX);
  if (!match) return undefined;
  const id = match[1];
  if (LOG_DASH_ONLY_REGEX.test(id)) return undefined;
  return id;
};

const extractHttpMethodAndPath = (text: string): { method?: HttpMethod; path?: string } => {
  const match = text.match(HTTP_METHOD_REGEX);
  if (!match) return {};

  const method = match[1] as HttpMethod;
  const index = match.index ?? 0;
  const after = text.slice(index + match[0].length).trim();
  const pathMatch = after.match(LOG_PATH_AFTER_METHOD_REGEX);
  const path = pathMatch ? (pathMatch[1] ?? pathMatch[2]) : undefined;
  return { method, path };
};

// Pipes inside the backend's quoted request path are not field separators.
const splitLogSegments = (text: string): string[] => {
  const segments: string[] = [];
  let start = 0;
  let quoted = false;
  for (let index = 0; index < text.length; index += 1) {
    if (text[index] === '"') quoted = !quoted;
    if (text[index] === '|' && !quoted) {
      segments.push(text.slice(start, index).trim());
      start = index + 1;
    }
  }
  segments.push(text.slice(start).trim());
  return segments;
};

export const parseLogLine = (raw: string): ParsedLogLine => {
  let remaining = raw.trim();

  let timestamp: string | undefined;
  const tsMatch = remaining.match(LOG_TIMESTAMP_REGEX);
  if (tsMatch) {
    timestamp = tsMatch[1];
    remaining = remaining.slice(tsMatch[0].length).trim();
  }

  let requestId: string | undefined;
  const requestIdMatch = remaining.match(LOG_REQUEST_ID_PREFIX_REGEX);
  if (requestIdMatch) {
    const id = requestIdMatch[1];
    if (!LOG_DASH_ONLY_REGEX.test(id)) {
      requestId = id;
    }
    remaining = remaining.slice(requestIdMatch[0].length).trim();
  }

  let level: LogLevel | undefined;
  const lvlMatch = remaining.match(LOG_LEVEL_REGEX);
  if (lvlMatch) {
    level = extractLogLevel(lvlMatch[1]);
    remaining = remaining.slice(lvlMatch[0].length).trim();
  }

  let source: string | undefined;
  const sourceMatch = remaining.match(LOG_SOURCE_REGEX);
  if (sourceMatch) {
    source = sourceMatch[1];
    remaining = remaining.slice(sourceMatch[0].length).trim();
  }

  let statusCode: number | undefined;
  let latency: string | undefined;
  let ip: string | undefined;
  let method: HttpMethod | undefined;
  let path: string | undefined;
  let message = remaining;

  if (remaining.includes('|')) {
    const segments = splitLogSegments(remaining);
    const consumed = new Uint8Array(segments.length);
    let foundGin = false;
    let foundRequestId = false;
    let foundStatus = false;
    let foundLatency = false;
    let foundIp = false;
    let foundMethod = false;
    let foundSource = false;

    for (let index = 0; index < segments.length; index += 1) {
      let segment = segments[index];

      if (!foundGin && segment.startsWith('[GIN]')) {
        const match = segment.match(GIN_TIMESTAMP_SEGMENT_REGEX);
        if (match) {
          foundGin = true;
          const ginTimestamp = `${match[1]}-${match[2]}-${match[3]} ${match[4]}`;
          const normalizedGin = normalizeTimestampToSeconds(ginTimestamp);
          const normalizedParsed = timestamp ? normalizeTimestampToSeconds(timestamp) : undefined;

          if (!timestamp) {
            timestamp = ginTimestamp;
            consumed[index] = 1;
          } else if (normalizedParsed === normalizedGin) {
            consumed[index] = 1;
          }
        }
      }

      if (!foundRequestId) {
        const namedId = extractNamedRequestId(segment);
        if (namedId) {
          foundRequestId = true;
          requestId = namedId;
          if (LOG_NAMED_REQUEST_ID_ONLY_REGEX.test(segment)) {
            consumed[index] = 1;
          }
        } else {
          const match = segment.match(LOG_REQUEST_ID_REGEX);
          if (match) {
            foundRequestId = true;
            const id = match[1];
            if (!LOG_DASH_ONLY_REGEX.test(id)) {
              requestId = id;
            }
            consumed[index] = 1;
          }
        }
      }

      if (!foundStatus && segment.length === 3) {
        const match = segment.match(LOG_STATUS_SEGMENT_REGEX);
        if (match) {
          foundStatus = true;
          const code = Number.parseInt(match[1], 10);
          if (code >= 100 && code <= 599) {
            statusCode = code;
            consumed[index] = 1;
          }
        }
      }

      if (!foundLatency) {
        const extracted = extractLatency(segment);
        if (extracted) {
          foundLatency = true;
          latency = extracted;
          if (segment.replace(/\s+/g, '') === extracted) {
            consumed[index] = 1;
          }
        }
      }

      if (!foundIp) {
        const extracted = extractIp(segment);
        if (extracted) {
          foundIp = true;
          ip = extracted;
          if (segment === extracted) consumed[index] = 1;
        }
      }

      if (!foundMethod) {
        const parsed = extractHttpMethodAndPath(segment);
        if (parsed.method) {
          foundMethod = true;
          method = parsed.method;
          path = parsed.path;
          // Only remove the recognized request prefix; keep annotations and other text.
          const requestPrefix = segment.match(HTTP_REQUEST_PREFIX_REGEX);
          if (requestPrefix && path) {
            segment = segment.slice(requestPrefix[0].length).trim();
            segments[index] = segment;
            if (!segment) consumed[index] = 1;
          }
        }
      }

      if (!foundSource && segment.startsWith('[')) {
        const match = segment.match(LOG_SOURCE_REGEX);
        if (match) {
          foundSource = true;
          source = match[1];
          segment = segment.slice(match[0].length).trim();
          segments[index] = segment;
          if (!segment) consumed[index] = 1;
        }
      }
    }

    const remainingSegments: string[] = [];
    for (let index = 0; index < segments.length; index += 1) {
      if (!consumed[index]) remainingSegments.push(segments[index]);
    }
    message = remainingSegments.join(' | ');
  } else {
    statusCode = detectHttpStatusCode(remaining);

    const extracted = extractLatency(remaining);
    if (extracted) latency = extracted;

    ip = extractIp(remaining);

    const parsed = extractHttpMethodAndPath(remaining);
    method = parsed.method;
    path = parsed.path;

    if (!requestId) {
      requestId = extractNamedRequestId(remaining);
    }
  }

  if (!level) level = inferLogLevel(raw);

  if (message) {
    const match = message.match(GIN_TIMESTAMP_SEGMENT_REGEX);
    if (match) {
      const ginTimestamp = `${match[1]}-${match[2]}-${match[3]} ${match[4]}`;
      if (!timestamp) timestamp = ginTimestamp;
      if (normalizeTimestampToSeconds(timestamp) === normalizeTimestampToSeconds(ginTimestamp)) {
        message = '';
      }
    }
  }

  return {
    raw,
    timestamp,
    level,
    source,
    requestId,
    statusCode,
    latency,
    ip,
    method,
    path,
    message,
  };
};
