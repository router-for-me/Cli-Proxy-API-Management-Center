import { useId } from 'react';
import type { TFunction } from 'i18next';
import { FieldLabel } from '@/components/ui/FieldLabel';
import { formatDateTimeValue } from '@/utils/format';
import type { selectableResetCredits } from '@/utils/quota/resetCredits';
import styles from './ResetCreditPicker.module.scss';

type ResetCreditOption = ReturnType<typeof selectableResetCredits>[number];

interface ResetCreditPickerProps {
  fileName: string;
  options: readonly ResetCreditOption[];
  defaultId: string;
  onSelect: (creditId: string) => void;
  t: TFunction;
}

/** Earliest expiry first and preselected; the original reset number stays as the row name. */
export function ResetCreditPicker({
  fileName,
  options,
  defaultId,
  onSelect,
  t,
}: ResetCreditPickerProps) {
  const id = useId();
  const labelId = `${id}-label`;
  const hintId = `${id}-hint`;
  return (
    <div className={styles.picker}>
      <FieldLabel
        id={labelId}
        label={t('codex_quota.reset_credit_select')}
        hint={t('codex_quota.reset_credit_hint', { name: fileName })}
        hintId={hintId}
        className={styles.head}
        labelClassName={styles.label}
      />
      <div
        role="radiogroup"
        aria-labelledby={labelId}
        aria-describedby={hintId}
        className={styles.list}
      >
        {options.map(({ id: creditId, index, expiresAt }) => (
          <label key={index} className={styles.option}>
            <input
              type="radio"
              name={id}
              value={creditId}
              defaultChecked={creditId === defaultId}
              onChange={() => onSelect(creditId)}
              className={styles.radio}
            />
            <span className={styles.number}>
              {t('codex_quota.reset_credit_number', { index: index + 1 })}
            </span>
            <time className={styles.expiry} dateTime={expiresAt}>
              {formatDateTimeValue(expiresAt)}
            </time>
          </label>
        ))}
      </div>
    </div>
  );
}
