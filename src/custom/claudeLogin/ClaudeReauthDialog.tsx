import { useEffect, useId, useRef, useState } from 'react';
import { useTranslation } from 'react-i18next';
import { Modal } from '@/components/ui/Modal';
import { IconExternalLink, IconLoader2 } from '@/components/ui/icons';
import iconClaude from '@/assets/icons/claude.svg';
import { apiClient } from '@/services/api/client';
import type { AuthFileItem } from '@/types';
import { notifyAuthFilesChanged } from '@/features/authFiles/authFilesEvents';
import { deriveAuthFileIdentity } from '@/features/authFiles/identity';
import { createOAuthAttempts, type OAuthAttempt } from '@/features/oauth/oauthAttempts';
import { createSiwcStart } from '@/features/oauth/siwcBinding';
import { splitAuthUrl } from '@/features/oauth/flowView';
import { CopyButton } from '@/features/oauth/components/CopyButton';
import { DialogTitle } from '@/features/oauth/components/OAuthFlowDialog';
import dialogStyles from '@/features/oauth/components/OAuthFlowDialog.module.scss';
import { isClaudeCallbackValid } from './state';

type Phase = 'starting' | 'wait' | 'ok' | 'error' | 'expired';
type Feedback = 'submitted' | 'invalid_callback' | 'callback_failed';

interface StartResponse {
  status?: string;
  url: string;
  state: string;
}

interface StatusResponse {
  status: 'wait' | 'ok' | 'error' | 'expired';
  error?: string;
  verification_error?: string;
}

/** The backend abandons an unanswered login after five minutes. */
const SESSION_MS = 5 * 60 * 1000;
const MISMATCH = 'Authenticated account does not match target credential';
const CALLBACK_PLACEHOLDER = 'http://localhost:54545/callback?code=…&state=…';

/**
 * Sign an existing Claude credential in again. The backend replaces the same file and keeps
 * its note, priority and other settings; it refuses a different Claude account.
 * Mounted fresh for each opening; closing cancels a session still in progress.
 */
export function ClaudeReauthDialog({ file, onClose }: { file: AuthFileItem; onClose: () => void }) {
  const { t } = useTranslation();
  const [run, setRun] = useState(0);
  const [phase, setPhase] = useState<Phase>('starting');
  const [session, setSession] = useState<StartResponse>();
  const [error, setError] = useState('');
  const [verifyError, setVerifyError] = useState('');
  const [callback, setCallback] = useState('');
  const [feedback, setFeedback] = useState<Feedback | ''>('');
  const [submitting, setSubmitting] = useState(false);
  const attemptRef = useRef<OAuthAttempt | null>(null);
  const clientRef = useRef<typeof apiClient | null>(null);
  const startRef = useRef<ReturnType<typeof createSiwcStart<StartResponse>> | null>(null);
  const identity = deriveAuthFileIdentity(file);
  const account = identity.primary;

  useEffect(() => {
    const attempts = createOAuthAttempts({
      setTimeout: (fn, delay) => window.setTimeout(fn, delay),
      clearTimeout: (timer) => window.clearTimeout(timer),
    });
    const attempt = attempts.begin(file.name);
    attemptRef.current = attempt;
    // Start, polling and cleanup stay on the connection that opened the dialog.
    const client = apiClient.captureConnection();
    clientRef.current = client;
    const startup = createSiwcStart<StartResponse>({
      start: () =>
        client.post<StartResponse>('/oauth/auth-url', {
          provider: 'claude',
          name: file.name,
          is_webui: true,
          verify: true,
        }),
      cancel: (state) => client.delete('/oauth/session', { params: { state } }),
      onResult: (result) => {
        if (!attempt.isCurrent()) return;
        if (!result.state || !/^https?:/.test(result.url ?? '')) {
          setPhase('error');
          return;
        }
        setSession(result);
        setPhase('wait');
        const expiresAt = Date.now() + SESSION_MS;
        attempt.poll<StatusResponse>(
          () =>
            Date.now() >= expiresAt
              ? Promise.resolve({ status: 'expired' })
              : client.get<StatusResponse>('/oauth/status', {
                  params: { state: result.state },
                  signal: attempt.signal,
                }),
          (status) => {
            if (status.status === 'wait') return true;
            if (status.status === 'ok') {
              startup.complete();
              setVerifyError(status.verification_error ?? '');
              notifyAuthFilesChanged();
            } else {
              setError(status.error ?? '');
            }
            setPhase(status.status);
            return false;
          },
          () => setPhase('error'),
          2000
        );
      },
      onError: () => {
        if (attempt.isCurrent()) setPhase('error');
      },
    });
    startRef.current = startup;
    void startup.start();
    return () => {
      attempt.invalidate();
      startup.close();
    };
  }, [file.name, run]);

  const close = () => {
    attemptRef.current?.invalidate();
    startRef.current?.close();
    onClose();
  };

  const retry = () => {
    setSession(undefined);
    setError('');
    setCallback('');
    setFeedback('');
    setSubmitting(false);
    setPhase('starting');
    setRun((value) => value + 1);
  };

  const submit = async () => {
    const attempt = attemptRef.current;
    const client = clientRef.current;
    if (!session || !client || !attempt?.isCurrent() || phase !== 'wait' || submitting) return;
    if (!isClaudeCallbackValid(callback, session.state)) {
      setFeedback('invalid_callback');
      return;
    }
    setSubmitting(true);
    setFeedback('');
    try {
      await client.post(
        '/oauth/callback',
        { provider: 'claude', redirect_url: callback.trim() },
        { signal: attempt.signal }
      );
      if (attempt.isCurrent()) setFeedback('submitted');
    } catch {
      if (attempt.isCurrent()) setFeedback('callback_failed');
    } finally {
      if (attempt.isCurrent()) setSubmitting(false);
    }
  };

  const inputId = useId();
  const hintId = useId();
  const feedbackId = useId();
  const parts = session?.url ? splitAuthUrl(session.url) : null;
  const callbackError = feedback === 'invalid_callback' || feedback === 'callback_failed';
  const failureText =
    phase === 'expired'
      ? t('pd_claude_login.dialog_expired')
      : error === MISMATCH
        ? t('pd_claude_login.dialog_mismatch', { account })
        : error || t('pd_claude_login.dialog_failed');

  return (
    <Modal
      open
      onClose={close}
      width={520}
      className={dialogStyles.dialog}
      title={
        <DialogTitle
          title={t('pd_claude_login.dialog_title')}
          caption={account}
          icon={iconClaude}
        />
      }
      footer={
        phase === 'starting' || phase === 'wait' ? (
          <div className={dialogStyles.statusBar} data-tone="waiting">
            <p className={dialogStyles.statusText} role="status" aria-live="polite">
              {phase === 'starting' ? (
                <IconLoader2 size={13} className={dialogStyles.spinning} aria-hidden="true" />
              ) : (
                <span className={dialogStyles.statusDot} aria-hidden="true" />
              )}
              <span className={dialogStyles.statusLabel}>
                {t(phase === 'starting' ? 'pd_claude_login.starting' : 'pd_claude_login.waiting')}
              </span>
            </p>
            <button type="button" className={dialogStyles.ghost} onClick={close}>
              {t('common.cancel')}
            </button>
          </div>
        ) : undefined
      }
    >
      <div className={dialogStyles.view} key={phase === 'starting' ? 'wait' : phase}>
        {(phase === 'starting' || phase === 'wait') && (
          <div className={dialogStyles.stack}>
            <p className={dialogStyles.hint}>{t('pd_claude_login.dialog_intro', { account })}</p>
            <ol className={dialogStyles.steps}>
              <li className={dialogStyles.step}>
                <span className={dialogStyles.stepIndex} aria-hidden="true" />
                <div className={dialogStyles.stepBody}>
                  <div className={dialogStyles.stepHead}>
                    <span className={dialogStyles.stepTitle}>
                      {t('pd_claude_login.step_open', { account })}
                    </span>
                  </div>
                  <div className={dialogStyles.urlField} aria-busy={!session}>
                    {parts && session ? (
                      <span className={dialogStyles.urlText} title={session.url}>
                        <span className={dialogStyles.urlHost}>{parts.host}</span>
                        <span className={dialogStyles.urlRest}>{parts.rest}</span>
                      </span>
                    ) : (
                      <span
                        className={dialogStyles.urlSkeleton}
                        aria-label={t('pd_claude_login.starting')}
                      />
                    )}
                    {session && (
                      <CopyButton value={session.url} label={t('pd_claude_login.copy_link')} />
                    )}
                  </div>
                  <div>
                    <button
                      type="button"
                      className={dialogStyles.primary}
                      disabled={!session}
                      onClick={() =>
                        session && window.open(session.url, '_blank', 'noopener,noreferrer')
                      }
                    >
                      {t('pd_claude_login.open')}
                      <IconExternalLink size={14} aria-hidden="true" />
                    </button>
                  </div>
                </div>
              </li>
              <li className={dialogStyles.step}>
                <span className={dialogStyles.stepIndex} aria-hidden="true" />
                <div className={dialogStyles.stepBody}>
                  <div className={dialogStyles.stepHead}>
                    <label className={dialogStyles.stepTitle} htmlFor={inputId}>
                      {t('pd_claude_login.step_callback')}
                    </label>
                  </div>
                  <p className={dialogStyles.stepHint} id={hintId}>
                    {t('pd_claude_login.callback_hint')}
                  </p>
                  <form
                    className={dialogStyles.callbackRow}
                    onSubmit={(event) => {
                      event.preventDefault();
                      void submit();
                    }}
                  >
                    <input
                      id={inputId}
                      className={`input ${dialogStyles.callbackInput}`}
                      value={callback}
                      onChange={(event) => {
                        setCallback(event.target.value);
                        if (feedback && feedback !== 'submitted') setFeedback('');
                      }}
                      placeholder={CALLBACK_PLACEHOLDER}
                      disabled={phase !== 'wait'}
                      autoComplete="off"
                      spellCheck={false}
                      aria-invalid={callbackError}
                      aria-describedby={feedback ? `${feedbackId} ${hintId}` : hintId}
                    />
                    <button
                      type="submit"
                      className={dialogStyles.secondary}
                      disabled={phase !== 'wait' || submitting || !callback.trim()}
                    >
                      {submitting && (
                        <IconLoader2
                          size={14}
                          className={dialogStyles.spinning}
                          aria-hidden="true"
                        />
                      )}
                      {t('pd_claude_login.submit')}
                    </button>
                  </form>
                  {feedback && (
                    <p
                      id={feedbackId}
                      className={
                        callbackError ? dialogStyles.feedbackError : dialogStyles.feedbackSuccess
                      }
                      role={callbackError ? 'alert' : 'status'}
                    >
                      {t(`pd_claude_login.${feedback}`)}
                    </p>
                  )}
                </div>
              </li>
            </ol>
          </div>
        )}

        {(phase === 'error' || phase === 'expired') && (
          <div className={dialogStyles.stack}>
            <div className={dialogStyles.alert} role="alert">
              {failureText}
            </div>
            <div>
              <button type="button" className={dialogStyles.primary} onClick={retry}>
                {t('pd_claude_login.retry')}
              </button>
            </div>
          </div>
        )}

        {phase === 'ok' && (
          <div className={dialogStyles.result} role="status">
            <svg className={dialogStyles.successMark} viewBox="0 0 52 52" aria-hidden="true">
              <circle className={dialogStyles.successRing} cx="26" cy="26" r="24" />
              <path className={dialogStyles.successCheck} d="M16 27l7 7 14-15" />
            </svg>
            <div className={dialogStyles.resultTitle}>{t('pd_claude_login.done_title')}</div>
            <p className={dialogStyles.resultHint}>{t('pd_claude_login.done_hint', { account })}</p>
            {verifyError && (
              <p className={dialogStyles.feedbackError} role="alert">
                {t('pd_claude_login.verify_failed', { message: verifyError })}
              </p>
            )}
            <div className={dialogStyles.resultActions}>
              <button type="button" className={dialogStyles.primary} onClick={close}>
                {t('pd_claude_login.done')}
              </button>
            </div>
          </div>
        )}
      </div>
    </Modal>
  );
}
