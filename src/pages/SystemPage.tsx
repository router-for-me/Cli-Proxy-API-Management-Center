import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { useTranslation } from 'react-i18next';
import { Link } from 'react-router-dom';
import { Button } from '@/components/ui/Button';
import { Modal } from '@/components/ui/Modal';
import { ToggleSwitch } from '@/components/ui/ToggleSwitch';
import { InfoTip, Tooltip } from '@/components/ui/Tooltip';
import {
  IconGithub,
  IconBookOpen,
  IconExternalLink,
  IconCode,
  IconDownload,
  IconRefreshCw,
  IconSlidersHorizontal,
} from '@/components/ui/icons';
import {
  useAuthStore,
  useConfigStore,
  useNotificationStore,
  useModelsStore,
  useThemeStore,
} from '@/stores';
import { apiClient, configApi, modelsApi, versionApi } from '@/services/api';
import { useApiKeyForModels } from '@/hooks/useApiKeysForModels';
import { useRevealGroup, useRevealOnScroll } from '@/hooks/motion';
import { formatDateTimeValue } from '@/utils/format';
import { compareVersions } from '@/utils/compareVersions';
import { classifyModels } from '@/utils/models';
import { STORAGE_KEY_AUTH } from '@/utils/constants';
import { INLINE_LOGO_JPEG } from '@/assets/logoInline';
import iconGemini from '@/assets/icons/gemini.svg';
import iconClaude from '@/assets/icons/claude.svg';
import iconMeta from '@/assets/icons/meta.svg';
import iconCopilot from '@/assets/icons/copilot.svg';
import iconDevinLight from '@/assets/icons/devin.svg';
import iconDevinDark from '@/assets/icons/devin-dark.svg';
import iconOpenaiLight from '@/assets/icons/openai-light.svg';
import iconOpenaiDark from '@/assets/icons/openai-dark.svg';
import iconQwen from '@/assets/icons/qwen.svg';
import iconKimiLight from '@/assets/icons/kimi-light.svg';
import iconKimiDark from '@/assets/icons/kimi-dark.svg';
import iconGlm from '@/assets/icons/glm.svg';
import iconGrok from '@/assets/icons/grok.svg';
import iconGrokDark from '@/assets/icons/grok-dark.svg';
import iconDeepseek from '@/assets/icons/deepseek.svg';
import iconMinimax from '@/assets/icons/minimax.svg';
import iconXiaomi from '@/assets/icons/xiaomi.svg';
import iconStepfun from '@/assets/icons/stepfun.svg';
import iconStepfunDark from '@/assets/icons/stepfun-dark.svg';
import styles from './SystemPage.module.scss';

const MODEL_CATEGORY_ICONS: Record<string, string | { light: string; dark: string }> = {
  devin: { light: iconDevinLight, dark: iconDevinDark },
  gpt: { light: iconOpenaiLight, dark: iconOpenaiDark },
  claude: iconClaude,
  meta: iconMeta,
  copilot: iconCopilot,
  gemini: iconGemini,
  qwen: iconQwen,
  kimi: { light: iconKimiDark, dark: iconKimiLight },
  glm: iconGlm,
  grok: { light: iconGrok, dark: iconGrokDark },
  deepseek: iconDeepseek,
  minimax: iconMinimax,
  xiaomi: iconXiaomi,
  stepfun: { light: iconStepfun, dark: iconStepfunDark },
};

export function SystemPage() {
  const { t, i18n } = useTranslation();
  const showNotification = useNotificationStore((state) => state.showNotification);
  const showConfirmation = useNotificationStore((state) => state.showConfirmation);
  const resolvedTheme = useThemeStore((state) => state.resolvedTheme);
  const connectionStatus = useAuthStore((state) => state.connectionStatus);
  const apiBase = useAuthStore((state) => state.apiBase);
  const managementKey = useAuthStore((state) => state.managementKey);
  const serverVersion = useAuthStore((state) => state.serverVersion);
  const serverBuildDate = useAuthStore((state) => state.serverBuildDate);
  const logout = useAuthStore((state) => state.logout);
  const config = useConfigStore((state) => state.config);
  const fetchConfig = useConfigStore((state) => state.fetchConfig);
  const updateConfigValue = useConfigStore((state) => state.updateConfigValue);

  const models = useModelsStore((state) => state.models);
  const modelsStoreLoading = useModelsStore((state) => state.loading);
  const fetchModelsFromStore = useModelsStore((state) => state.fetchModels);

  const [modelStatus, setModelStatus] = useState<{
    type: 'warning' | 'error';
    message: string;
  }>();
  const [modelsRequestLoading, setModelsRequestLoading] = useState(false);
  const [syncingModelCatalog, setSyncingModelCatalog] = useState(false);
  const modelsLoading = modelsStoreLoading || modelsRequestLoading;
  const [requestLogModalOpen, setRequestLogModalOpen] = useState(false);
  const [requestLogDraft, setRequestLogDraft] = useState(false);
  const [requestLogTouched, setRequestLogTouched] = useState(false);
  const [requestLogSaving, setRequestLogSaving] = useState(false);
  const [checkingVersion, setCheckingVersion] = useState(false);

  const versionTapCount = useRef(0);
  const modelsRequestId = useRef(0);
  const catalogRequestId = useRef(0);
  const versionTapTimer = useRef<ReturnType<typeof setTimeout> | null>(null);

  const heroRef = useRevealGroup<HTMLElement>();
  const specsRef = useRevealGroup<HTMLElement>(0.1);
  const linksRef = useRevealOnScroll<HTMLElement>();
  const modelsRef = useRevealOnScroll<HTMLElement>();
  const dangerRef = useRevealOnScroll<HTMLElement>();

  const otherLabel = useMemo(
    () => (i18n.language?.toLowerCase().startsWith('zh') ? '其他' : 'Other'),
    [i18n.language]
  );
  const groupedModels = useMemo(() => classifyModels(models, { otherLabel }), [models, otherLabel]);
  const requestLogEnabled = config?.requestLog ?? false;
  const requestLogDirty = requestLogDraft !== requestLogEnabled;
  const canEditRequestLog = connectionStatus === 'connected' && Boolean(config);

  const appVersion = __APP_VERSION__ || t('system_info.version_unknown');
  const apiVersion = serverVersion || t('system_info.version_unknown');
  const buildTime =
    formatDateTimeValue(serverBuildDate, i18n.language) || t('system_info.version_unknown');

  const connectionLabel = t(`common.${connectionStatus}_status`);
  const connectionToneClass =
    connectionStatus === 'connected'
      ? styles.statusConnected
      : connectionStatus === 'connecting'
        ? styles.statusConnecting
        : styles.statusDisconnected;
  /** The label ships with a trailing colon for sentence use; an eyebrow label does not want one. */
  const connectionTitle = t('connection.status').replace(/[:：]\s*$/, '');

  const getIconForCategory = (categoryId: string): string | null => {
    const iconEntry = MODEL_CATEGORY_ICONS[categoryId];
    if (!iconEntry) return null;
    if (typeof iconEntry === 'string') return iconEntry;
    return resolvedTheme === 'dark' ? iconEntry.dark : iconEntry.light;
  };

  const resolveApiKey = useApiKeyForModels();

  const fetchModels = async ({
    forceRefresh = false,
    notify = false,
  }: { forceRefresh?: boolean; notify?: boolean } = {}) => {
    const requestId = ++modelsRequestId.current;
    const revision = apiClient.getConnectionRevision();
    const isCurrent = () =>
      requestId === modelsRequestId.current && revision === apiClient.getConnectionRevision();
    if (connectionStatus !== 'connected') {
      setModelStatus({
        type: 'warning',
        message: t('notification.connection_required'),
      });
      return;
    }

    if (!apiBase) {
      showNotification(t('notification.connection_required'), 'warning');
      return;
    }

    setModelStatus(undefined);
    setModelsRequestLoading(true);
    try {
      const list = await fetchModelsFromStore(apiBase, resolveApiKey, forceRefresh);
      if (!isCurrent()) return;
      if (notify) {
        showNotification(
          t('system_info.models_refresh_success', { count: list.length }),
          'success'
        );
      }
    } catch (err: unknown) {
      if (!isCurrent()) return;
      const message = err instanceof Error ? err.message : typeof err === 'string' ? err : '';
      const suffix = message ? `: ${message}` : '';
      const text = `${t('system_info.models_error')}${suffix}`;
      setModelStatus({ type: 'error', message: text });
      if (notify) showNotification(text, 'error');
    } finally {
      if (isCurrent()) setModelsRequestLoading(false);
    }
  };

  const handleCatalogRefresh = async () => {
    if (syncingModelCatalog || modelsLoading || connectionStatus !== 'connected') return;
    const requestId = ++catalogRequestId.current;
    const revision = apiClient.getConnectionRevision();
    const isCurrent = () =>
      requestId === catalogRequestId.current && revision === apiClient.getConnectionRevision();
    setSyncingModelCatalog(true);
    try {
      await modelsApi.refreshCatalog(isCurrent);
      if (!isCurrent()) return;
      await fetchModels({ forceRefresh: true });
      if (!isCurrent()) return;
      showNotification(t('system_info.models_catalog_refresh_success'), 'success');
    } catch (error: unknown) {
      if (!isCurrent()) return;
      const message = error instanceof Error ? error.message : '';
      showNotification(
        `${t('system_info.models_catalog_refresh_failed')}${message ? `: ${message}` : ''}`,
        'error'
      );
    } finally {
      if (isCurrent()) setSyncingModelCatalog(false);
    }
  };

  const handleClearLoginStorage = () => {
    showConfirmation({
      title: t('system_info.clear_login_title', { defaultValue: 'Clear Login Storage' }),
      message: t('system_info.clear_login_confirm'),
      variant: 'danger',
      confirmText: t('common.confirm'),
      onConfirm: () => {
        logout();
        if (typeof localStorage === 'undefined') return;
        const keysToRemove = [STORAGE_KEY_AUTH, 'isLoggedIn', 'apiBase', 'apiUrl', 'managementKey'];
        keysToRemove.forEach((key) => localStorage.removeItem(key));
        showNotification(t('notification.login_storage_cleared'), 'success');
      },
    });
  };

  const openRequestLogModal = useCallback(() => {
    setRequestLogTouched(false);
    setRequestLogDraft(requestLogEnabled);
    setRequestLogModalOpen(true);
  }, [requestLogEnabled]);

  const handleInfoVersionTap = useCallback(() => {
    versionTapCount.current += 1;
    if (versionTapTimer.current) {
      clearTimeout(versionTapTimer.current);
    }

    if (versionTapCount.current >= 7) {
      versionTapCount.current = 0;
      versionTapTimer.current = null;
      openRequestLogModal();
      return;
    }

    versionTapTimer.current = setTimeout(() => {
      versionTapCount.current = 0;
      versionTapTimer.current = null;
    }, 1500);
  }, [openRequestLogModal]);

  const handleRequestLogClose = useCallback(() => {
    setRequestLogModalOpen(false);
    setRequestLogTouched(false);
  }, []);

  const handleRequestLogSave = async () => {
    if (!canEditRequestLog) return;
    if (!requestLogDirty) {
      setRequestLogModalOpen(false);
      return;
    }

    const revision = apiClient.getConnectionRevision();
    setRequestLogSaving(true);

    try {
      await configApi.updateRequestLog(requestLogDraft);
      if (revision !== apiClient.getConnectionRevision()) return;
      updateConfigValue('request-log', requestLogDraft);
      showNotification(t('notification.request_log_updated'), 'success');
      setRequestLogModalOpen(false);
    } catch (error: unknown) {
      if (revision !== apiClient.getConnectionRevision()) return;
      const message =
        error instanceof Error ? error.message : typeof error === 'string' ? error : '';
      showNotification(
        `${t('notification.update_failed')}${message ? `: ${message}` : ''}`,
        'error'
      );
    } finally {
      setRequestLogSaving(false);
    }
  };

  const handleVersionCheck = useCallback(async () => {
    setCheckingVersion(true);
    try {
      const data = await versionApi.checkLatest();
      const latestRaw = data?.['latest-version'] ?? data?.latest_version ?? data?.latest ?? '';
      const latest = typeof latestRaw === 'string' ? latestRaw : String(latestRaw ?? '');
      const comparison = compareVersions(latest, serverVersion);

      if (!latest) {
        showNotification(t('system_info.version_check_error'), 'error');
        return;
      }

      if (comparison === null) {
        showNotification(t('system_info.version_current_missing'), 'warning');
        return;
      }

      if (comparison > 0) {
        showNotification(t('system_info.version_update_available', { version: latest }), 'info');
      } else {
        showNotification(t('system_info.version_is_latest'), 'success');
      }
    } catch (error: unknown) {
      const message =
        error instanceof Error ? error.message : typeof error === 'string' ? error : '';
      const suffix = message ? `: ${message}` : '';
      showNotification(`${t('system_info.version_check_error')}${suffix}`, 'error');
    } finally {
      setCheckingVersion(false);
    }
  }, [serverVersion, showNotification, t]);

  useEffect(() => {
    fetchConfig().catch(() => {
      // ignore
    });
  }, [fetchConfig]);

  useEffect(() => {
    if (requestLogModalOpen && !requestLogTouched) {
      setRequestLogDraft(requestLogEnabled);
    }
  }, [requestLogModalOpen, requestLogTouched, requestLogEnabled]);

  useEffect(() => {
    return () => {
      if (versionTapTimer.current) {
        clearTimeout(versionTapTimer.current);
      }
    };
  }, []);

  useEffect(() => {
    setModelsRequestLoading(false);
    setSyncingModelCatalog(false);
    fetchModels();
    return () => {
      modelsRequestId.current += 1;
      catalogRequestId.current += 1;
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [connectionStatus, apiBase, managementKey]);

  return (
    <div className={styles.page}>
      <div className={styles.ambient} aria-hidden="true">
        <div className={styles.ambientWash} />
        <div className={styles.ambientGrid} />
      </div>

      <header className={styles.hero} ref={heroRef}>
        <div className={styles.logoStage} data-reveal="scale">
          <span className={styles.logoRing} aria-hidden="true" />
          <span className={styles.logoGlow} aria-hidden="true" />
          <img src={INLINE_LOGO_JPEG} alt="CPAMC" className={styles.logo} />
        </div>
        <p className={styles.eyebrow} data-reveal>
          {t('system_info.title')}
        </p>
        <h1 className={styles.title} data-reveal>
          {t('system_info.about_title')}
        </h1>
        <div className={styles.heroMeta} data-reveal>
          <span className={`${styles.statusPill} ${connectionToneClass}`}>
            <span className={styles.statusDot} aria-hidden="true" />
            {connectionLabel}
          </span>
          {apiBase && <span className={styles.endpoint}>{apiBase}</span>}
        </div>
      </header>

      <section className={styles.specs} ref={specsRef}>
        <button
          type="button"
          className={`${styles.tile} ${styles.tileInteractive}`}
          onClick={handleInfoVersionTap}
          data-reveal
        >
          <span className={styles.tileLabel}>{t('footer.version')}</span>
          <span className={`${styles.tileValue} ${styles.tileMono}`}>{appVersion}</span>
        </button>

        <div className={styles.tile} data-reveal>
          <span className={styles.tileLabel}>{t('footer.api_version')}</span>
          <div className={styles.tileValueRow}>
            <span className={`${styles.tileValue} ${styles.tileMono}`}>{apiVersion}</span>
            <Button
              type="button"
              variant="ghost"
              size="sm"
              className={styles.tileAction}
              onClick={() => void handleVersionCheck()}
              loading={checkingVersion}
              aria-label={t('system_info.version_check_button')}
            >
              {t('system_info.version_check_button')}
            </Button>
          </div>
        </div>

        <div className={styles.tile} data-reveal>
          <span className={styles.tileLabel}>{t('footer.build_date')}</span>
          <span className={`${styles.tileValue} ${styles.tileMono} ${styles.tileValueSmall}`}>
            {buildTime}
          </span>
        </div>

        <div className={styles.tile} data-reveal>
          <span className={styles.tileLabel}>{connectionTitle}</span>
          <span className={styles.tileValue}>{connectionLabel}</span>
          {config?.serverId && (
            <span className={styles.tileSub}>
              {t('config_management.visual.serverExtras.serverId.label')}{' '}
              <code>{config.serverId}</code>
            </span>
          )}
        </div>
      </section>

      <section className={styles.section} ref={linksRef}>
        <header className={styles.sectionHead}>
          <h2 className={styles.sectionTitle}>{t('system_info.quick_links_title')}</h2>
        </header>
        <div className={styles.linkGrid}>
          <a
            href="https://github.com/router-for-me/CLIProxyAPI"
            target="_blank"
            rel="noopener noreferrer"
            className={styles.linkCard}
          >
            <span className={styles.linkIcon}>
              <IconGithub size={18} />
            </span>
            <span className={styles.linkTitle}>{t('system_info.link_main_repo')}</span>
            <span className={styles.linkArrow} aria-hidden="true">
              <IconExternalLink size={14} />
            </span>
          </a>

          <a
            href="https://github.com/router-for-me/Cli-Proxy-API-Management-Center"
            target="_blank"
            rel="noopener noreferrer"
            className={styles.linkCard}
          >
            <span className={styles.linkIcon}>
              <IconCode size={18} />
            </span>
            <span className={styles.linkTitle}>{t('system_info.link_webui_repo')}</span>
            <span className={styles.linkArrow} aria-hidden="true">
              <IconExternalLink size={14} />
            </span>
          </a>

          <a
            href="https://help.router-for.me/"
            target="_blank"
            rel="noopener noreferrer"
            className={styles.linkCard}
          >
            <span className={styles.linkIcon}>
              <IconBookOpen size={18} />
            </span>
            <span className={styles.linkTitle}>{t('system_info.link_docs')}</span>
            <span className={styles.linkArrow} aria-hidden="true">
              <IconExternalLink size={14} />
            </span>
          </a>
        </div>
      </section>

      <section className={styles.section} ref={modelsRef}>
        <header className={styles.sectionHead}>
          <div className={styles.sectionTitleRow}>
            <h2 className={styles.sectionTitle}>{t('system_info.models_title')}</h2>
            {/* When to use which of the two buttons on the right. */}
            <InfoTip
              content={t('system_info.models_desc')}
              label={t('system_info.models_title')}
            />
          </div>
          <div className={styles.modelsActions}>
            <Button
              type="button"
              variant="secondary"
              size="sm"
              onClick={() => void fetchModels({ forceRefresh: true, notify: true })}
              loading={modelsLoading}
              disabled={syncingModelCatalog || connectionStatus !== 'connected'}
            >
              <span className={styles.modelsActionLabel}>
                {!modelsLoading && <IconRefreshCw size={16} />}
                {t('system_info.models_refresh_button')}
              </span>
            </Button>
            {/* The catalog is shared by every user of the backend: say so before it is pressed. */}
            <Tooltip content={t('system_info.models_catalog_refresh_hint')}>
              <Button
                type="button"
                variant="secondary"
                size="sm"
                onClick={() => void handleCatalogRefresh()}
                loading={syncingModelCatalog}
                disabled={modelsLoading || connectionStatus !== 'connected'}
              >
                <span className={styles.modelsActionLabel}>
                  {!syncingModelCatalog && <IconDownload size={16} />}
                  {t('system_info.models_catalog_refresh_button')}
                </span>
              </Button>
            </Tooltip>
            {/* Sources are edited only in the config editor; this just jumps there. */}
            <Link className="btn btn-secondary btn-sm" to="/config?field=modelCatalog">
              <span className={styles.modelsActionLabel}>
                <IconSlidersHorizontal size={16} />
                {t('system_info.models_catalog_sources_link')}
              </span>
            </Link>
          </div>
        </header>

        <div className={styles.panel}>
          {modelStatus && models.length === 0 && (
            <div className={`status-badge ${modelStatus.type}`}>{modelStatus.message}</div>
          )}
          {modelsLoading && models.length === 0 ? (
            <p className={styles.note}>{t('common.loading')}</p>
          ) : models.length === 0 ? (
            modelStatus ? null : (
              <p className={styles.note}>{t('system_info.models_empty')}</p>
            )
          ) : (
            <div className={styles.groupList}>
              {groupedModels.map((group) => {
                const iconSrc = getIconForCategory(group.id);
                return (
                  <article key={group.id} className={styles.group}>
                    <header className={styles.groupHead}>
                      {iconSrc && <img src={iconSrc} alt="" className={styles.groupIcon} />}
                      <h3 className={styles.groupName}>{group.label}</h3>
                      <span className={styles.groupCount}>
                        {t('system_info.models_count', { count: group.items.length })}
                      </span>
                    </header>
                    <div className={styles.modelTags}>
                      {group.items.map((model) => (
                        <span
                          key={`${model.name}-${model.alias ?? 'default'}`}
                          className={styles.modelTag}
                          title={model.description || ''}
                        >
                          <span className={styles.modelName}>{model.name}</span>
                          {(model.alias || model.displayName) && (
                            <span className={styles.modelAlias}>
                              {model.alias || model.displayName}
                            </span>
                          )}
                        </span>
                      ))}
                    </div>
                  </article>
                );
              })}
            </div>
          )}
        </div>
      </section>

      <section className={styles.section} ref={dangerRef}>
        <div className={styles.dangerPanel}>
          <div className={styles.dangerCopy}>
            <h2 className={styles.dangerTitle}>{t('system_info.clear_login_title')}</h2>
            <p className={styles.dangerDesc}>{t('system_info.clear_login_desc')}</p>
          </div>
          <Button variant="danger" onClick={handleClearLoginStorage}>
            {t('system_info.clear_login_button')}
          </Button>
        </div>
      </section>

      <Modal
        open={requestLogModalOpen}
        onClose={handleRequestLogClose}
        title={t('basic_settings.request_log_title')}
        footer={
          <>
            <Button variant="secondary" onClick={handleRequestLogClose} disabled={requestLogSaving}>
              {t('common.cancel')}
            </Button>
            <Button
              onClick={handleRequestLogSave}
              loading={requestLogSaving}
              disabled={!canEditRequestLog || !requestLogDirty}
            >
              {t('common.save')}
            </Button>
          </>
        }
      >
        <div className="request-log-modal">
          <div className="status-badge warning">{t('basic_settings.request_log_warning')}</div>
          <ToggleSwitch
            label={t('basic_settings.request_log_enable')}
            labelPosition="left"
            checked={requestLogDraft}
            disabled={!canEditRequestLog || requestLogSaving}
            onChange={(value) => {
              setRequestLogDraft(value);
              setRequestLogTouched(true);
            }}
          />
        </div>
      </Modal>
    </div>
  );
}
