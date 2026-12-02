import { useEffect, useRef, useState } from 'react';
import { useTranslation } from 'react-i18next';
import { Button } from '@/components/ui/Button';
import { Modal } from '@/components/ui/Modal';
import { Input } from '@/components/ui/Input';
import { createOAuthAttempts } from '@/features/oauth/oauthAttempts';
import { validateDevinCallback } from '@/features/oauth/devinOAuth';
import { captureCredentialRecovery } from '@/services/api/credentialRecovery';
import { apiClient } from '@/services/api/client';
import { useAuthStore } from '@/stores';
import type { AuthFileItem, CredentialRecovery } from '@/types/authFile';
import { getErrorMessage } from '@/utils/helpers';
import styles from './CredentialRecoveryDialog.module.scss';
import { recoveryValue } from '../recoveryValue';

const diagnosticFields = [
  'stage',
  'action',
  'renewal',
  'saved',
  'adopted',
  'inferenceVerified',
  'renewalVerified',
  'quotaBlocked',
  'requiresSignIn',
] as const;

type Login = { state: string; url: string; code?: string };

export function CredentialRecoveryDialog({
  file,
  revision,
  onClose,
  onRefresh,
}: {
  file: AuthFileItem;
  revision: number;
  onClose: () => void;
  onRefresh: () => void;
}) {
  const { t } = useTranslation();
  const [model, setModel] = useState('');
  const [verifyAfter, setVerifyAfter] = useState(false);
  const [busy, setBusy] = useState(false);
  const [login, setLogin] = useState<Login>();
  const [callback, setCallback] = useState('');
  const [submitting, setSubmitting] = useState(false);
  const [message, setMessage] = useState('');
  const [receipt, setReceipt] = useState<CredentialRecovery>();
  const [attempts] = useState(() =>
    createOAuthAttempts({
      setTimeout: (cb, ms) => window.setTimeout(cb, ms),
      clearTimeout: (id) => window.clearTimeout(id),
    })
  );
  const cleanup = useRef<() => void>(() => {});
  useEffect(() => {
    const stop = () => {
      attempts.invalidateAll();
      cleanup.current();
      cleanup.current = () => {};
    };
    const unsubscribe = useAuthStore.subscribe((current, prev) => {
      if (
        current.isAuthenticated !== prev.isAuthenticated ||
        current.apiBase !== prev.apiBase ||
        current.managementKey !== prev.managementKey ||
        revision !== apiClient.getConnectionRevision()
      ) {
        stop();
        onClose();
      }
    });
    return () => {
      unsubscribe();
      stop();
    };
  }, [attempts, onClose, revision]);

  const run = async (kind: 'login' | 'verify') => {
    if (revision !== apiClient.getConnectionRevision() || attempts.get('recovery')) return;
    const attempt = attempts.begin('recovery');
    const current = () => attempt.isCurrent() && revision === apiClient.getConnectionRevision();
    const api = captureCredentialRecovery(file, current);
    const finish = (text: string, result?: CredentialRecovery) => {
      if (!current()) return;
      cleanup.current();
      cleanup.current = () => {};
      attempt.invalidate();
      setBusy(false);
      setLogin(undefined);
      setCallback('');
      setSubmitting(false);
      setMessage(text);
      setReceipt(result);
      onRefresh();
    };
    const fail = (err: unknown) => finish(getErrorMessage(err, t('common.error')));
    setBusy(true);
    setMessage('');
    setReceipt(undefined);
    try {
      if (kind === 'verify') {
        const res = await api.verify(model, attempt.signal);
        finish(
          res.error || t(res.verified ? 'recovery.inference_verified' : 'recovery.notVerified'),
          res.recovery
        );
        return;
      }
      const res = await api.start(verifyAfter, model);
      const state = res.state;
      if (state) {
        const cancel = () => void api.cancel(state).catch(() => {});
        if (!current()) {
          cancel();
          return;
        }
        cleanup.current = cancel;
      }
      if (!current()) return;
      if (!state || !/^https?:\/\//i.test(res.url)) {
        finish(t('auth_login.missing_state'));
        return;
      }
      setLogin({ state, url: res.url, code: res.user_code });
      attempt.poll(
        () => {
          if (!current()) throw new Error('Obsolete session');
          return api.status(state, attempt.signal);
        },
        (status) => {
          if (!current()) return false;
          if (status.status === 'wait') return true;
          cleanup.current = () => {};
          finish(
            status.error ||
              (status.status === 'ok' ? t('recovery.loginFinished') : t('common.error')),
            status.recovery
          );
          return false;
        },
        fail,
        3000
      );
    } catch (err) {
      fail(err);
    }
  };
  const submit = async () => {
    const attempt = attempts.get('recovery');
    if (!attempt || !login || submitting || revision !== apiClient.getConnectionRevision()) return;
    if (validateDevinCallback(callback, login.state)) {
      setMessage(t('recovery.wrongCallback'));
      return;
    }
    const current = () => attempt.isCurrent() && revision === apiClient.getConnectionRevision();
    setSubmitting(true);
    try {
      await captureCredentialRecovery(file, current).callback(callback.trim(), attempt.signal);
      if (current()) {
        setMessage(t('auth_login.oauth_callback_success'));
        setCallback('');
      }
    } catch (err) {
      if (current()) setMessage(getErrorMessage(err, t('common.error')));
    } finally {
      if (current()) setSubmitting(false);
    }
  };
  const info = receipt ?? file.recovery;
  return (
    <Modal open title={`${t('recovery.title')} · ${file.name}`} onClose={onClose}>
      <div className={styles.fields}>
        <dl>
          {diagnosticFields.map((key) => {
            const value = info?.[key];
            return value === undefined ? null : (
              <div key={key}>
                <dt>{t(`recovery.${key}`)}</dt>
                <dd>
                  {typeof value === 'string'
                    ? recoveryValue(t, value)
                    : t(value ? 'common.yes' : 'common.no')}
                </dd>
              </div>
            );
          })}
        </dl>
        {info?.hint && <p>{info.hint}</p>}
        <Input
          label={t('recovery.model')}
          disabled={busy}
          value={model}
          onChange={(e) => setModel(e.target.value)}
        />
        <label>
          <input
            type="checkbox"
            disabled={busy}
            checked={verifyAfter}
            onChange={(e) => setVerifyAfter(e.target.checked)}
          />
          {t('recovery.verifyAfter')}
        </label>
        <div className={styles.actions}>
          <Button disabled={busy} onClick={() => void run('login')}>
            {t('recovery.sign_in')}
          </Button>
          <Button disabled={busy} variant="secondary" onClick={() => void run('verify')}>
            {t('recovery.verify')}
          </Button>
        </div>
        {login && (
          <div>
            <a href={login.url} target="_blank" rel="noopener noreferrer">
              {t('siwc.open')}
            </a>
            {login.code ? (
              <p>
                <code>{login.code}</code>
              </p>
            ) : (
              <>
                <Input
                  label={t('auth_login.oauth_callback_label')}
                  value={callback}
                  onChange={(e) => setCallback(e.target.value)}
                />
                <Button disabled={!callback.trim() || submitting} onClick={() => void submit()}>
                  {t('auth_login.oauth_callback_button')}
                </Button>
              </>
            )}
          </div>
        )}
        <p role="status">
          {message || (busy ? t(login ? 'auth_login.tile_waiting' : 'common.loading') : '')}
        </p>
      </div>
    </Modal>
  );
}
