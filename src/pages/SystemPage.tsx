import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { useTranslation } from 'react-i18next';
import { Link } from 'react-router-dom';
import { Input } from '@/components/ui/Input';
import { Button } from '@/components/ui/Button';
import { Modal } from '@/components/ui/Modal';
import { ToggleSwitch } from '@/components/ui/ToggleSwitch';
import { InfoTip, Tooltip } from '@/components/ui/Tooltip';
import {
  IconCheck,
  IconCopy,
  IconLock,
  IconModelCluster,
  IconSearch,
  IconTrash2,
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
import { useRevealGroup } from '@/hooks/motion';
import { formatDateTimeValue } from '@/utils/format';
import { compareVersions } from '@/utils/compareVersions';
import { classifyModels } from '@/utils/models';
import { STORAGE_KEY_AUTH } from '@/utils/constants';
import { copyToClipboard } from '@/utils/clipboard';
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

const resources = [
  {
    href: 'https://github.com/router-for-me/CLIProxyAPI',
    Icon: IconGithub,
    label: 'system_info.link_main_repo',
  },
  {
    href: 'https://github.com/router-for-me/Cli-Proxy-API-Management-Center',
    Icon: IconCode,
    label: 'system_info.link_webui_repo',
  },
  { href: 'https://help.router-for.me/', Icon: IconBookOpen, label: 'system_info.link_docs' },
] as const;

function CopyValue({
  value,
  label,
  description,
}: {
  value: string;
  label?: string;
  description?: string;
}) {
  const { t } = useTranslation();
  const [copied, setCopied] = useState(false);
  const timer = useRef<ReturnType<typeof setTimeout> | undefined>(undefined);
  useEffect(() => () => clearTimeout(timer.current), []);

  const copy = async () => {
    if (!(await copyToClipboard(value))) {
      useNotificationStore.getState().showNotification(t('notification.copy_failed'), 'error');
      return;
    }
    setCopied(true);
    clearTimeout(timer.current);
    timer.current = setTimeout(() => setCopied(false), 1400);
  };

  return (
    <button
      type="button"
      title={description}
      aria-label={t('system_info.copy_value', { value })}
      aria-description={label}
      onClick={() => void copy()}
    >
      <span>{value}</span>
      {label && <small>{label}</small>}
      <span className={styles.copyGlyph} data-copied={copied} aria-hidden="true">
        <IconCopy size={14} />
        <IconCheck size={14} />
      </span>
      <span className="visually-hidden" role="status">
        {copied ? t('auth_login.copied') : ''}
      </span>
    </button>
  );
}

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

  const pageRef = useRevealGroup<HTMLDivElement>();
  const [query, setQuery] = useState('');
  const filteredModels = useMemo(() => {
    const term = query.trim().toLowerCase();
    if (!term) return models;
    return models.filter(({ name, alias, displayName }) =>
      [name, alias, displayName].some((value) => value?.toLowerCase().includes(term))
    );
  }, [models, query]);
  const otherLabel = t('system_info.other_models');
  const groupedModels = useMemo(
    () => classifyModels(filteredModels, { otherLabel }),
    [filteredModels, otherLabel]
  );
  const requestLogEnabled = config?.requestLog ?? false;
  const requestLogDirty = requestLogDraft !== requestLogEnabled;
  const canEditRequestLog = connectionStatus === 'connected' && Boolean(config);

  const appVersion = __APP_VERSION__ || t('system_info.version_unknown');
  const apiVersion = serverVersion || t('system_info.version_unknown');
  const buildTime =
    formatDateTimeValue(serverBuildDate, i18n.language) || t('system_info.version_unknown');

  const connectionLabel =
    connectionStatus === 'error' ? t('common.error') : t(`common.${connectionStatus}_status`);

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
    <div className={styles.page} ref={pageRef}>
      <header className={styles.header} data-reveal>
        <div className={styles.identity}>
          <h1>{t('system_info.title')}</h1>
          <div className={styles.connection} data-status={connectionStatus}>
            <span role="status">{connectionLabel}</span>
            {apiBase && (
              <>
                <span className={styles.dot} aria-hidden="true">
                  ·
                </span>
                <CopyValue key={apiBase} value={apiBase} />
              </>
            )}
            {config?.serverId && (
              <>
                <span className={styles.dot} aria-hidden="true">
                  ·
                </span>
                <span className={styles.deployment}>
                  {t('config_management.visual.serverExtras.serverId.label')} {config.serverId}
                </span>
              </>
            )}
          </div>
        </div>
        <Button
          type="button"
          className={styles.update}
          onClick={() => void handleVersionCheck()}
          loading={checkingVersion}
        >
          {!checkingVersion && <IconRefreshCw size={14} />}
          {t('system_info.version_check_button')}
        </Button>
      </header>

      <section className={styles.panorama} data-reveal>
        <h2>{t('system_info.about_title')}</h2>
        <div className={styles.versions}>
          <button type="button" onClick={handleInfoVersionTap}>
            <span>{t('footer.version')}</span>
            <strong>{appVersion}</strong>
          </button>
          <div>
            <span>{t('footer.api_version')}</span>
            <strong>{apiVersion}</strong>
          </div>
          <div>
            <span>{t('footer.build_date')}</span>
            <strong>{buildTime}</strong>
          </div>
        </div>
      </section>

      <div className={styles.workspace}>
        <section data-reveal>
          <header className={styles.catalogHeader}>
            <div className={styles.heading}>
              <h2>{t('system_info.models_title')}</h2>
              <InfoTip
                content={t('system_info.models_desc')}
                label={t('system_info.models_title')}
              />
              {models.length > 0 && (
                <span className={styles.total} role="status">
                  <span aria-hidden="true">{filteredModels.length}</span>
                  <span className="visually-hidden">
                    {t('system_info.models_count', { count: filteredModels.length })}
                  </span>
                </span>
              )}
            </div>
            <div className={styles.actions}>
              <Button
                type="button"
                variant="ghost"
                size="sm"
                onClick={() => void fetchModels({ forceRefresh: true, notify: true })}
                loading={modelsLoading}
                disabled={syncingModelCatalog || connectionStatus !== 'connected'}
              >
                {!modelsLoading && <IconRefreshCw size={15} />}
                {t('system_info.models_refresh_button')}
              </Button>
              <Tooltip content={t('system_info.models_catalog_refresh_hint')}>
                <Button
                  type="button"
                  variant="ghost"
                  size="sm"
                  onClick={() => void handleCatalogRefresh()}
                  loading={syncingModelCatalog}
                  disabled={modelsLoading || connectionStatus !== 'connected'}
                >
                  {!syncingModelCatalog && <IconDownload size={15} />}
                  {t('system_info.models_catalog_refresh_button')}
                </Button>
              </Tooltip>
            </div>
          </header>
          <div className={styles.toolbar}>
            <div className={styles.search}>
              <IconSearch size={17} />
              <Input
                type="search"
                value={query}
                onChange={(event) => setQuery(event.target.value)}
                placeholder={t('system_info.models_search')}
                aria-label={t('system_info.models_search')}
              />
            </div>
            <Link to="/config?field=modelCatalog">
              <IconSlidersHorizontal size={15} />
              {t('system_info.models_catalog_sources_link')}
            </Link>
          </div>

          {groupedModels.length === 0 && (
            <div className={styles.notice} role="status" data-tone={modelStatus?.type}>
              <IconModelCluster size={32} />
              {models.length > 0
                ? t('system_info.models_no_matches')
                : modelsLoading
                  ? t('system_info.models_loading')
                  : (modelStatus?.message ?? t('system_info.models_empty'))}
            </div>
          )}
          {groupedModels.map((group) => {
            const icon = getIconForCategory(group.id);
            return (
              <div key={group.id} className={styles.family}>
                <h3>
                  {icon ? <img src={icon} alt="" /> : <IconModelCluster size={20} />}
                  {group.label}
                  <span>{group.items.length}</span>
                </h3>
                <ul>
                  {group.items.map((model) => (
                    <li key={model.name}>
                      <CopyValue
                        value={model.name}
                        label={model.alias || model.displayName}
                        description={model.description}
                      />
                    </li>
                  ))}
                </ul>
              </div>
            );
          })}
        </section>

        <aside className={styles.sidebar}>
          <section className={styles.resources} data-reveal>
            <header>
              <h2>{t('system_info.quick_links_title')}</h2>
            </header>
            <div>
              {resources.map(({ href, Icon, label }) => (
                <a href={href} key={href} target="_blank" rel="noopener noreferrer">
                  <span>
                    <Icon size={18} />
                  </span>
                  <span>{t(label)}</span>
                  <span aria-hidden="true">
                    <IconExternalLink size={15} />
                  </span>
                </a>
              ))}
            </div>
          </section>
          <section className={styles.session} data-reveal>
            <h2>
              <IconLock size={18} />
              {t('system_info.clear_login_title')}
            </h2>
            <p>{t('system_info.clear_login_desc')}</p>
            <Button variant="ghost" onClick={handleClearLoginStorage} fullWidth>
              <IconTrash2 size={15} />
              {t('system_info.clear_login_button')}
            </Button>
          </section>
        </aside>
      </div>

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
