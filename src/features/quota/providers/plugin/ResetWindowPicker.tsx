import { useId } from 'react';
import type { TFunction } from 'i18next';
import { resetWindowOptions } from './data';
import { FieldLabel } from '@/components/ui/FieldLabel';
import styles from '../codex/ResetCreditPicker.module.scss';

export function ResetWindowPicker({
  fileName,
  options,
  defaultId,
  onSelect,
  t,
}: {
  fileName: string;
  options: ReturnType<typeof resetWindowOptions>;
  defaultId: string;
  onSelect: (id: string) => void;
  t: TFunction;
}) {
  const id = useId();
  return (
    <div className={styles.picker}>
      <FieldLabel
        id={`${id}-label`}
        label={t('plugin_quota.reset_select')}
        hint={t('plugin_quota.reset_confirm_message', { name: fileName })}
      />
      <div role="radiogroup" aria-labelledby={`${id}-label`} className={styles.list}>
        {options.map((option) => (
          <label key={option.id} className={styles.option} aria-disabled={option.count <= 0}>
            <input
              type="radio"
              name={id}
              value={option.id}
              defaultChecked={option.id === defaultId}
              disabled={option.count <= 0}
              onChange={() => onSelect(option.id)}
              className={styles.radio}
            />
            <span className={styles.number}>{t(option.labelKey)}</span>
            <span className={styles.expiry}>
              {t('plugin_quota.reset_available', { count: option.count })}
            </span>
          </label>
        ))}
      </div>
    </div>
  );
}
