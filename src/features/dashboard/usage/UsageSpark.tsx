import { useId, useMemo, useState } from 'react';
import { buildSmoothLinePath } from '../components/curve';
import styles from './TokenUsage.module.scss';

const VIEW_W = 200;
const VIEW_H = 44;

interface UsageSparkProps {
  label: string;
  value: string;
  caption: string;
  values: number[];
  buckets: number[];
  format: (value: number) => string;
  formatBucket: (ms: number, long: boolean) => string;
  revision: number;
}

/**
 * UsageSpark is a KPI tile with a single-series trend line. Hovering the line
 * swaps the caption for that bucket's value.
 */
export function UsageSpark({
  label,
  value,
  caption,
  values,
  buckets,
  format,
  formatBucket,
  revision,
}: UsageSparkProps) {
  const gradientId = useId().replace(/:/g, '');
  const [active, setActive] = useState<number | null>(null);
  const count = values.length;

  const geometry = useMemo(() => {
    if (count === 0) return null;
    const max = Math.max(...values) || 1;
    const x = (i: number) => (count < 2 ? VIEW_W / 2 : (i / (count - 1)) * VIEW_W);
    const y = (v: number) => 3 + (1 - v / max) * (VIEW_H - 6);
    const points = values.map((v, i) => ({ x: x(i), y: y(v) }));
    const line = buildSmoothLinePath(points, 3, VIEW_H - 3);
    return { line, area: `${line} L${VIEW_W} ${VIEW_H} L0 ${VIEW_H} Z`, x };
  }, [values, count]);

  const shownCaption =
    active !== null && buckets[active] !== undefined
      ? `${formatBucket(buckets[active], true)} · ${format(values[active] ?? 0)}`
      : caption;

  return (
    <div className={`${styles.card} ${styles.kpi}`}>
      <span className={styles.kpiLabel}>{label}</span>
      <strong className={styles.kpiValue}>{value}</strong>
      <span className={styles.kpiCaption}>{shownCaption}</span>
      {geometry && (
        <svg
          className={styles.kpiSpark}
          viewBox={`0 0 ${VIEW_W} ${VIEW_H}`}
          preserveAspectRatio="none"
          aria-hidden="true"
          onPointerMove={(event) => {
            const rect = event.currentTarget.getBoundingClientRect();
            const i = Math.round(((event.clientX - rect.left) / rect.width) * (count - 1));
            setActive(Math.max(0, Math.min(count - 1, i)));
          }}
          onPointerLeave={() => setActive(null)}
        >
          <defs>
            <linearGradient id={gradientId} x1="0" x2="0" y1="0" y2="1">
              <stop offset="0" stopColor="var(--usage-accent)" stopOpacity={0.35} />
              <stop offset="1" stopColor="var(--usage-accent)" stopOpacity={0} />
            </linearGradient>
          </defs>
          <g key={revision} className={styles.reveal}>
            <path d={geometry.area} fill={`url(#${gradientId})`} />
            <path d={geometry.line} className={styles.kpiLine} />
          </g>
          {active !== null && (
            <line
              x1={geometry.x(active)}
              x2={geometry.x(active)}
              y1={0}
              y2={VIEW_H}
              className={styles.kpiCursor}
            />
          )}
        </svg>
      )}
    </div>
  );
}
