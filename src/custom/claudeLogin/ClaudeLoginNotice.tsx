import { useState } from 'react';
import { useTranslation } from 'react-i18next';
import { IconAlertTriangle } from '@/components/ui/icons';
import type { AuthFileItem } from '@/types';
import { formatDateTimeValue } from '@/utils/format';
import { ClaudeSignInButton } from './ClaudeSignInButton';
import { claudeLoginState, daysUntil } from './state';
import styles from './ClaudeLoginNotice.module.scss';
import '../i18n';

export interface ClaudeLoginNoticeProps {
  file: AuthFileItem;
  /** Also show the quiet "login valid until" line when nothing needs doing. */
  showValid?: boolean;
  disabled?: boolean;
}

/**
 * Claude login status with a "Sign in again" action. Renders nothing for other providers,
 * or for a healthy login when `showValid` is off.
 */
export function ClaudeLoginNotice({ file, showValid = false, disabled }: ClaudeLoginNoticeProps) {
  const { t, i18n } = useTranslation();
  // Day-level precision; a re-render on the next list refresh is soon enough.
  const [nowMs] = useState(() => Date.now());
  const state = claudeLoginState(file, nowMs);
  if (state.kind === 'none' || (state.kind === 'valid' && !showValid)) return null;

  const date =
    state.kind === 'expired' ? '' : formatDateTimeValue(state.expiresAtMs, i18n.language);

  return state.kind === 'valid' ? (
    <p className={styles.valid} title={t('pd_claude_login.valid_hint')}>
      {t('pd_claude_login.valid_until', { date })}
    </p>
  ) : (
    <div
      className={styles.notice}
      data-tone={state.kind === 'expired' ? 'danger' : 'warning'}
      role={state.kind === 'expired' ? 'alert' : 'status'}
    >
      <IconAlertTriangle size={14} className={styles.icon} aria-hidden="true" />
      <div className={styles.text}>
        <strong>
          {state.kind === 'expired'
            ? t('pd_claude_login.expired_title')
            : t('pd_claude_login.expiring_title', {
                count: daysUntil(state.expiresAtMs, nowMs),
              })}
        </strong>
        <span>
          {state.kind === 'expired'
            ? t('pd_claude_login.expired_body')
            : t('pd_claude_login.expiring_body', { date })}
        </span>
      </div>
      <ClaudeSignInButton file={file} className={styles.action} disabled={disabled} />
    </div>
  );
}
