import { useEffect, useId, useMemo, useRef, useState, type ReactNode } from 'react';
import { buildSmoothLinePath, type CurvePoint } from '../components/curve';
import { niceMax } from './usageModel';
import styles from './TokenUsage.module.scss';

export interface ChartSeries {
  key: string;
  label: string;
  color: string;
  /** null marks a bucket without data; lines break there instead of dropping to zero. */
  values: Array<number | null>;
}

export interface TooltipRow {
  label: string;
  value: string;
  color?: string;
  total?: boolean;
}

interface UsageChartProps {
  kind: 'area' | 'bars';
  buckets: number[];
  series: ChartSeries[];
  height: number;
  formatAxis: (value: number) => string;
  formatBucket: (ms: number, long: boolean) => string;
  tooltipRows: (index: number) => TooltipRow[];
  ariaLabel: string;
  /** Fixed axis maximum (e.g. 1 for a percentage); otherwise derived from the data. */
  yMax?: number;
  /** Changes whenever new data arrives so the reveal animation replays. */
  revision: number;
  emptyLabel?: ReactNode;
}

const PAD = { left: 52, right: 8, top: 10, bottom: 26 };

function useWidth<T extends HTMLElement>() {
  const ref = useRef<T | null>(null);
  const [width, setWidth] = useState(0);
  useEffect(() => {
    const node = ref.current;
    if (!node) return;
    setWidth(node.clientWidth);
    if (typeof ResizeObserver === 'undefined') return;
    const observer = new ResizeObserver((entries) => {
      const next = Math.round(entries[0]?.contentRect.width ?? 0);
      setWidth((prev) => (prev === next ? prev : next));
    });
    observer.observe(node);
    return () => observer.disconnect();
  }, []);
  return { ref, width };
}

/**
 * UsageChart draws a time series as smooth areas or rounded bars with a shared
 * crosshair tooltip. Coordinates are in real pixels so text never stretches.
 */
export function UsageChart({
  kind,
  buckets,
  series,
  height,
  formatAxis,
  formatBucket,
  tooltipRows,
  ariaLabel,
  yMax,
  revision,
  emptyLabel,
}: UsageChartProps) {
  const { ref, width } = useWidth<HTMLDivElement>();
  const [active, setActive] = useState<number | null>(null);
  const gradientBase = useId().replace(/:/g, '');
  const count = buckets.length;
  const band = kind === 'bars';

  const top = useMemo(() => {
    if (yMax) return yMax;
    let max = 0;
    for (const s of series) for (const v of s.values) if (v !== null && v > max) max = v;
    return niceMax(max);
  }, [series, yMax]);

  const W = Math.max(width, 1);
  const H = height;
  const innerW = Math.max(1, W - PAD.left - PAD.right);
  const bandW = count ? innerW / count : innerW;
  const x = (i: number) =>
    band
      ? PAD.left + (i + 0.5) * bandW
      : PAD.left + (count < 2 ? innerW / 2 : (i / (count - 1)) * innerW);
  const y = (v: number) => PAD.top + (1 - Math.min(v, top) / top) * (H - PAD.top - PAD.bottom);
  const baseline = y(0);

  const xTicks = count <= 1 ? [0] : [0, Math.floor((count - 1) / 2), count - 1];

  const indexAt = (clientX: number, rect: DOMRect) => {
    const px = ((clientX - rect.left) / rect.width) * W;
    const raw = band
      ? Math.floor((px - PAD.left) / bandW)
      : Math.round(((px - PAD.left) / innerW) * (count - 1));
    return Math.max(0, Math.min(count - 1, count < 2 ? 0 : raw));
  };

  const onPointer = (event: React.PointerEvent<SVGRectElement>) => {
    if (!count) return;
    const rect = (event.currentTarget.ownerSVGElement as SVGSVGElement).getBoundingClientRect();
    setActive(indexAt(event.clientX, rect));
  };

  const paths = useMemo(() => {
    if (band || width === 0) return [];
    return series.map((s) => {
      // Split into runs so gaps (null) break the line.
      const runs: CurvePoint[][] = [];
      let current: CurvePoint[] | null = null;
      s.values.forEach((v, i) => {
        if (v === null) {
          current = null;
          return;
        }
        if (!current) {
          current = [];
          runs.push(current);
        }
        current.push({ x: x(i), y: y(v) });
      });
      return {
        key: s.key,
        color: s.color,
        runs: runs.map((pts) => {
          const line = buildSmoothLinePath(pts, PAD.top, baseline);
          const first = pts[0];
          const last = pts[pts.length - 1];
          return {
            line,
            area: `${line} L${last.x.toFixed(1)} ${baseline.toFixed(1)} L${first.x.toFixed(1)} ${baseline.toFixed(1)} Z`,
            dot: pts.length === 1 ? first : null,
          };
        }),
      };
    });
    // x and y depend only on the values listed here.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [series, width, height, top, count, band]);

  const tooltip = active === null ? null : tooltipRows(active);
  const tipLeftPct = active === null ? 0 : (x(active) / W) * 100;

  return (
    <div className={styles.chart} ref={ref} style={{ height }}>
      {width > 0 && (
        <svg
          width={W}
          height={H}
          viewBox={`0 0 ${W} ${H}`}
          role="img"
          aria-label={ariaLabel}
          className={styles.chartSvg}
        >
          <defs>
            {series.map((s, i) => (
              <linearGradient key={s.key} id={`${gradientBase}-${i}`} x1="0" x2="0" y1="0" y2="1">
                <stop offset="0" stopColor={s.color} stopOpacity={band ? 1 : 0.32} />
                <stop offset="1" stopColor={s.color} stopOpacity={band ? 0.55 : 0.02} />
              </linearGradient>
            ))}
          </defs>

          {[0, 0.5, 1].map((f) => (
            <g key={f}>
              <line
                x1={PAD.left}
                x2={W - PAD.right}
                y1={y(top * f)}
                y2={y(top * f)}
                className={styles.gridLine}
              />
              <text x={PAD.left - 10} y={y(top * f) + 4} textAnchor="end" className={styles.axis}>
                {formatAxis(top * f)}
              </text>
            </g>
          ))}
          {xTicks.map((i, k) => (
            <text
              key={`${i}-${k}`}
              x={x(i)}
              y={H - 6}
              textAnchor={
                xTicks.length === 1 || band
                  ? 'middle'
                  : k === 0
                    ? 'start'
                    : k === xTicks.length - 1
                      ? 'end'
                      : 'middle'
              }
              className={styles.axis}
            >
              {buckets[i] !== undefined ? formatBucket(buckets[i], false).toUpperCase() : ''}
            </text>
          ))}

          {active !== null &&
            (band ? (
              <rect
                x={x(active) - bandW / 2}
                y={PAD.top}
                width={Math.max(1, bandW)}
                height={H - PAD.top - PAD.bottom}
                rx={4}
                className={styles.bandCursor}
              />
            ) : (
              <line
                x1={x(active)}
                x2={x(active)}
                y1={PAD.top}
                y2={H - PAD.bottom}
                className={styles.crosshair}
              />
            ))}

          <g key={revision} className={styles.reveal}>
            {band
              ? series.map((s, si) =>
                  s.values.map((v, i) => {
                    if (v === null || v <= 0) return null;
                    const bw = Math.max(1, bandW - 2);
                    const x0 = x(i) - bw / 2;
                    const y0 = y(v);
                    const h = Math.max(1, baseline - y0);
                    const r = Math.min(4, bw / 2, h);
                    // Rounded top, square base anchored to the axis.
                    const d = `M${x0} ${y0 + h}V${y0 + r}Q${x0} ${y0} ${x0 + r} ${y0}H${x0 + bw - r}Q${x0 + bw} ${y0} ${x0 + bw} ${y0 + r}V${y0 + h}Z`;
                    return (
                      <path key={`${s.key}-${i}`} d={d} fill={`url(#${gradientBase}-${si})`} />
                    );
                  })
                )
              : [...paths].reverse().map((p) => {
                  const si = series.findIndex((s) => s.key === p.key);
                  return (
                    <g key={p.key}>
                      {p.runs.map((run, ri) =>
                        run.dot ? (
                          <circle key={ri} cx={run.dot.x} cy={run.dot.y} r={3.5} fill={p.color} />
                        ) : (
                          <g key={ri}>
                            <path d={run.area} fill={`url(#${gradientBase}-${si})`} />
                            <path
                              d={run.line}
                              fill="none"
                              stroke={p.color}
                              style={{ color: p.color }}
                              className={styles.seriesLine}
                            />
                          </g>
                        )
                      )}
                    </g>
                  );
                })}
          </g>

          {active !== null &&
            !band &&
            series.map((s) => {
              const v = s.values[active];
              if (v === null || v === undefined) return null;
              return (
                <circle
                  key={s.key}
                  cx={x(active)}
                  cy={y(v)}
                  r={4.5}
                  fill={s.color}
                  className={styles.hoverDot}
                />
              );
            })}

          <rect
            x={PAD.left}
            y={0}
            width={innerW}
            height={H}
            fill="transparent"
            onPointerMove={onPointer}
            onPointerDown={onPointer}
            onPointerLeave={() => setActive(null)}
          />
        </svg>
      )}

      {emptyLabel && <p className={styles.chartEmpty}>{emptyLabel}</p>}

      {tooltip && active !== null && (
        <div
          className={styles.tooltip}
          role="status"
          style={{
            left: `${tipLeftPct}%`,
            transform: tipLeftPct > 60 ? 'translateX(calc(-100% - 16px))' : 'translateX(16px)',
          }}
        >
          <span className={styles.tooltipWhen}>{formatBucket(buckets[active], true)}</span>
          {tooltip.map((row) => (
            <span
              key={row.label}
              className={`${styles.tooltipRow} ${row.total ? styles.tooltipTotal : ''}`}
            >
              <span className={styles.tooltipLabel}>
                {row.color && (
                  <i className={styles.dot} style={{ background: row.color }} aria-hidden="true" />
                )}
                {row.label}
              </span>
              <b>{row.value}</b>
            </span>
          ))}
        </div>
      )}
    </div>
  );
}
