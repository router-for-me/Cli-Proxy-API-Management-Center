import { useEffect, useId, useRef, useState, type ReactNode } from 'react';
import { useTranslation } from 'react-i18next';
import { Modal } from '@/components/ui/Modal';
import { InfoTip } from '@/components/ui/Tooltip';
import { IconExternalLink, IconLoader2 } from '@/components/ui/icons';
import { getAuthFileIcon } from '@/features/authFiles/constants';
import { deriveAuthFileIdentity } from '@/features/authFiles/identity';
import { createOAuthAttempts } from '@/features/oauth/oauthAttempts';
import { validateDevinCallback } from '@/features/oauth/devinOAuth';
import { splitAuthUrl } from '@/features/oauth/flowView';
import { CopyButton } from '@/features/oauth/components/CopyButton';
import { DialogTitle } from '@/features/oauth/components/OAuthFlowDialog';
import dialogStyles from '@/features/oauth/components/OAuthFlowDialog.module.scss';
import { captureCredentialRecovery } from '@/services/api/credentialRecovery';
import { apiClient } from '@/services/api/client';
import { useAuthStore, useThemeStore } from '@/stores';
import type { AuthFileItem } from '@/types/authFile';
import { getErrorMessage } from '@/utils/helpers';
import styles from './CredentialRecoveryDialog.module.scss';

type Login = { state: string; url: string; code?: string };
type Phase = 'starting' | 'wait' | 'success' | 'error';
type Feedback = { tone: 'success' | 'error'; text: string };

/**
 * Targeted re-sign-in for one credential. Opening the dialog is the intent, so the session
 * starts immediately; the backend binds it to this credential and updates it in place.
 * Each run owns one attempt: closing, retrying or switching connection cancels it.
 */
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
  const resolvedTheme = useThemeStore((state) => state.resolvedTheme);
  const [daybreakRecovery] = useState(() => file.recovery?.daybreakKeyRequired === true);
  const [run, setRun] = useState(0);
  const [phase, setPhase] = useState<Phase>('starting');
  const [login, setLogin] = useState<Login>();
  const [error, setError] = useState('');
  const [callback, setCallback] = useState('');
  const [submitting, setSubmitting] = useState(false);
  const [feedback, setFeedback] = useState<Feedback>();
  const [attempts] = useState(() =>
    createOAuthAttempts({
      setTimeout: (cb, ms) => window.setTimeout(cb, ms),
      clearTimeout: (id) => window.clearTimeout(id),
    })
  );
  // The list reload after sign-in hands us a new `file` object and the parent passes fresh
  // callbacks each render; neither may restart the session, so the run effect reads refs.
  const latest = useRef({ file, onRefresh, t });
  useEffect(() => {
    latest.current = { file, onRefresh, t };
  });

  useEffect(() => {
    const unsubscribe = useAuthStore.subscribe((current, prev) => {
      if (
        current.isAuthenticated !== prev.isAuthenticated ||
        current.apiBase !== prev.apiBase ||
        current.managementKey !== prev.managementKey ||
        revision !== apiClient.getConnectionRevision()
      ) {
        attempts.invalidateAll();
        onClose();
      }
    });
    return unsubscribe;
  }, [attempts, onClose, revision]);

  useEffect(() => {
    if (revision !== apiClient.getConnectionRevision()) return;
    const { file: target, t: tr } = latest.current;
    const attempt = attempts.begin('recovery');
    const current = () => attempt.isCurrent() && revision === apiClient.getConnectionRevision();
    const api = captureCredentialRecovery(target, current);
    let cancelSession = () => {};
    const fail = (message: string) => {
      if (!current()) return;
      setError(message);
      setPhase('error');
    };

    // Deferred one tick: an immediate unmount (StrictMode's double effect, a quick close)
    // clears the timer before any server session exists.
    const timer = window.setTimeout(async () => {
      try {
        const res = await api.start();
        const state = res.state;
        if (state) {
          cancelSession = () => void api.cancel(state).catch(() => {});
          if (!current()) {
            cancelSession();
            return;
          }
        }
        if (!current()) return;
        if (!state || !/^https?:\/\//i.test(res.url)) {
          fail(tr('auth_login.missing_state'));
          return;
        }
        setLogin({ state, url: res.url, code: res.user_code });
        setPhase('wait');
        attempt.poll(
          () => api.status(state, attempt.signal),
          (status) => {
            if (!current()) return false;
            if (status.status === 'wait') return true;
            cancelSession = () => {}; // The server closed the session itself.
            if (status.status === 'ok' && !status.error) setPhase('success');
            else fail(status.error || tr('common.error'));
            latest.current.onRefresh();
            return false;
          },
          (err) => fail(getErrorMessage(err, tr('common.error'))),
          3000
        );
      } catch (err) {
        fail(getErrorMessage(err, tr('common.error')));
      }
    }, 0);

    return () => {
      window.clearTimeout(timer);
      attempt.invalidate();
      cancelSession();
    };
  }, [attempts, revision, run]);

  const retry = () => {
    setLogin(undefined);
    setError('');
    setCallback('');
    setSubmitting(false);
    setFeedback(undefined);
    setPhase('starting');
    setRun((value) => value + 1);
  };

  const submit = async () => {
    const attempt = attempts.get('recovery');
    if (!attempt || !login || submitting || revision !== apiClient.getConnectionRevision()) return;
    if (validateDevinCallback(callback, login.state)) {
      setFeedback({ tone: 'error', text: t('recovery.wrongCallback') });
      return;
    }
    const current = () => attempt.isCurrent() && revision === apiClient.getConnectionRevision();
    setSubmitting(true);
    setFeedback(undefined);
    try {
      await captureCredentialRecovery(file, current).callback(callback.trim(), attempt.signal);
      if (current()) {
        setFeedback({ tone: 'success', text: t('auth_login.oauth_callback_success') });
        setCallback('');
      }
    } catch (err) {
      if (current()) setFeedback({ tone: 'error', text: getErrorMessage(err, t('common.error')) });
    } finally {
      if (current()) setSubmitting(false);
    }
  };

  const identity = deriveAuthFileIdentity(file);
  const account = identity.kind === 'fileName' ? file.name : identity.primary || file.name;
  const inFlow = phase === 'starting' || phase === 'wait';

  return (
    <Modal
      open
      onClose={onClose}
      width={500}
      className={dialogStyles.dialog}
      title={
        <DialogTitle
          title={t('recovery.sign_in')}
          caption={account}
          icon={getAuthFileIcon(String(file.type ?? file.provider ?? ''), resolvedTheme) ?? ''}
        />
      }
      footer={
        inFlow ? (
          <div className={dialogStyles.statusBar} data-tone="waiting">
            <p className={dialogStyles.statusText} role="status" aria-live="polite">
              {phase === 'wait' ? (
                <span className={dialogStyles.statusDot} aria-hidden="true" />
              ) : (
                <IconLoader2 size={13} className={dialogStyles.spinning} aria-hidden="true" />
              )}
              <span className={dialogStyles.statusLabel}>
                {t(phase === 'wait' ? 'auth_login.tile_waiting' : 'siwc.starting')}
              </span>
            </p>
            <button type="button" className={dialogStyles.ghost} onClick={onClose}>
              {t('common.cancel')}
            </button>
          </div>
        ) : undefined
      }
    >
      <div className={dialogStyles.view} key={inFlow ? 'flow' : phase}>
        {inFlow && daybreakRecovery && <p className="hint">{t('recovery.daybreak_sign_in')}</p>}
        {inFlow && (
          <SignInSteps
            login={login}
            callback={callback}
            submitting={submitting}
            feedback={feedback}
            onCallbackChange={(value) => {
              setCallback(value);
              if (feedback?.tone === 'error') setFeedback(undefined);
            }}
            onSubmit={() => void submit()}
          />
        )}

        {phase === 'error' && (
          <div className={dialogStyles.stack}>
            <div className={dialogStyles.alert} role="alert">
              {error}
            </div>
            <div>
              <button type="button" className={dialogStyles.primary} onClick={retry}>
                {t('auth_login.restart_login')}
              </button>
            </div>
          </div>
        )}

        {phase === 'success' && (
          <div className={dialogStyles.result} role="status">
            <svg className={dialogStyles.successMark} viewBox="0 0 52 52" aria-hidden="true">
              <circle className={dialogStyles.successRing} cx="26" cy="26" r="24" />
              <path className={dialogStyles.successCheck} d="M16 27l7 7 14-15" />
            </svg>
            <div className={dialogStyles.resultTitle}>{t('recovery.signed_in')}</div>
            {daybreakRecovery && <p className="hint">{t('recovery.daybreak_retry')}</p>}
            <div className={dialogStyles.resultActions}>
              <button type="button" className={dialogStyles.primary} onClick={onClose}>
                {t('siwc.done')}
              </button>
            </div>
          </div>
        )}
      </div>
    </Modal>
  );
}

function SignInSteps({
  login,
  callback,
  submitting,
  feedback,
  onCallbackChange,
  onSubmit,
}: {
  login: Login | undefined;
  callback: string;
  submitting: boolean;
  feedback: Feedback | undefined;
  onCallbackChange: (value: string) => void;
  onSubmit: () => void;
}) {
  const { t } = useTranslation();
  const inputId = useId();
  const feedbackId = useId();
  const url = login?.url;
  const parts = url ? splitAuthUrl(url) : null;
  const openTitle = t('auth_login.step_open_auth_page');
  return (
    <ol className={dialogStyles.steps}>
      <Step
        title={openTitle}
        tip={<InfoTip content={t('recovery.sign_in_hint')} label={openTitle} />}
      >
        <div className={dialogStyles.urlField} aria-busy={!url}>
          {parts ? (
            <span className={dialogStyles.urlText} title={url}>
              <span className={dialogStyles.urlHost}>{parts.host}</span>
              <span className={dialogStyles.urlRest}>{parts.rest}</span>
            </span>
          ) : (
            <span className={dialogStyles.urlSkeleton} aria-label={t('siwc.starting')} />
          )}
          {url && <CopyButton value={url} label={t('siwc.copy')} />}
        </div>
        <div>
          {url ? (
            <a
              className={`${dialogStyles.primary} ${styles.openLink}`}
              href={url}
              target="_blank"
              rel="noopener noreferrer"
            >
              {t('siwc.open')}
              <IconExternalLink size={14} aria-hidden="true" />
            </a>
          ) : (
            <button type="button" className={dialogStyles.primary} disabled>
              {t('siwc.open')}
              <IconExternalLink size={14} aria-hidden="true" />
            </button>
          )}
        </div>
      </Step>
      {login?.code ? (
        <Step title={t('auth_login.step_enter_device_code')}>
          <div className={dialogStyles.codeRow}>
            <output className={dialogStyles.code} aria-label={t('auth_login.device_code_label')}>
              {login.code}
            </output>
            <CopyButton value={login.code} label={t('auth_login.device_code_copy')} showLabel />
          </div>
        </Step>
      ) : (
        <Step title={t('auth_login.oauth_callback_label')} titleFor={inputId}>
          <form
            className={dialogStyles.callbackRow}
            onSubmit={(event) => {
              event.preventDefault();
              onSubmit();
            }}
          >
            <input
              id={inputId}
              className={`input ${dialogStyles.callbackInput}`}
              value={callback}
              onChange={(event) => onCallbackChange(event.target.value)}
              placeholder={t('auth_login.oauth_callback_placeholder')}
              disabled={!login}
              autoComplete="off"
              spellCheck={false}
              aria-invalid={feedback?.tone === 'error'}
              aria-describedby={feedback ? feedbackId : undefined}
            />
            <button
              type="submit"
              className={dialogStyles.secondary}
              disabled={!login || submitting || !callback.trim()}
            >
              {submitting && (
                <IconLoader2 size={14} className={dialogStyles.spinning} aria-hidden="true" />
              )}
              {t('siwc.submit')}
            </button>
          </form>
          {feedback && (
            <p
              id={feedbackId}
              className={
                feedback.tone === 'error'
                  ? dialogStyles.feedbackError
                  : dialogStyles.feedbackSuccess
              }
              role={feedback.tone === 'error' ? 'alert' : 'status'}
            >
              {feedback.text}
            </p>
          )}
        </Step>
      )}
    </ol>
  );
}

function Step({
  title,
  titleFor,
  tip,
  children,
}: {
  title: string;
  titleFor?: string;
  tip?: ReactNode;
  children: ReactNode;
}) {
  return (
    <li className={dialogStyles.step}>
      <span className={dialogStyles.stepIndex} aria-hidden="true" />
      <div className={dialogStyles.stepBody}>
        <div className={dialogStyles.stepHead}>
          {titleFor ? (
            <label className={dialogStyles.stepTitle} htmlFor={titleFor}>
              {title}
            </label>
          ) : (
            <span className={dialogStyles.stepTitle}>{title}</span>
          )}
          {tip}
        </div>
        {children}
      </div>
    </li>
  );
}
