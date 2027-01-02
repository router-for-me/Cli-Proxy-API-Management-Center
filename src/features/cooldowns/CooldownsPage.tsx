import { useCallback, useEffect, useMemo, useRef, useState, useSyncExternalStore } from 'react';
import { useTranslation } from 'react-i18next';
import { ProviderArtwork } from '@/components/common/ProviderArtwork';
import { Button } from '@/components/ui/Button';
import { EmptyState } from '@/components/ui/EmptyState';
import { IconRefreshCw, IconSearch } from '@/components/ui/icons';
import {
  AUTH_FILES_CHANGED_EVENT,
  notifyAuthFilesChanged,
} from '@/features/authFiles/authFilesEvents';
import { AuthFileCooldownSection } from '@/features/authFiles/components/AuthFileCooldownSection';
import { ProviderTabs } from '@/features/authFiles/components/ProviderTabs';
import {
  getAuthFileIcon,
  getThemeSurfaceIconBackground,
  getTypeLabel,
  isThemeSurfaceIconProvider,
} from '@/features/authFiles/constants';
import { useCooldownReset } from '@/features/authFiles/hooks/useAuthFilesData';
import { useHeaderRefresh } from '@/hooks/useHeaderRefresh';
import { apiClient, authFilesApi } from '@/services/api';
import { useAuthStore, useNotificationStore, useQuotaStore, useThemeStore } from '@/stores';
import type { AuthFileItem } from '@/types';
import {
  buildCooldownProviderCounts,
  collectCooldownEntries,
  cooldownClock,
  filterCooldownEntries,
  getCooldownProviderTabs,
  hasCooldownRecords,
  type CooldownEntry,
} from './logic';
import styles from './CooldownsPage.module.scss';

const noSubscription = () => () => {};

export function CooldownsPage() {
  const generation = useQuotaStore((state) => state.cacheGeneration);
  return <CooldownList key={generation} />;
}

function CooldownList() {
  const { t } = useTranslation();
  const theme = useThemeStore((state) => state.resolvedTheme);
  const connected = useAuthStore((state) => state.connectionStatus === 'connected');
  const [files, setFiles] = useState<AuthFileItem[]>([]);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState(false);
  const [tab, setTab] = useState('all');
  const [search, setSearch] = useState('');
  const [clearingAll, setClearingAll] = useState(false);
  const request = useRef(0);
  const invalidate = useCallback(() => {
    request.current += 1;
  }, []);
  const loadFiles = useCallback(async () => {
    const id = ++request.current;
    if (!connected) {
      setFiles([]);
      setLoading(false);
      return;
    }
    const revision = apiClient.getConnectionRevision();
    const current = () => id === request.current && revision === apiClient.getConnectionRevision();
    setLoading(true);
    setError(false);
    try {
      const response = await authFilesApi.list();
      if (current()) setFiles(response.files ?? []);
    } catch {
      if (current()) setError(true);
    } finally {
      if (current()) setLoading(false);
    }
  }, [connected]);
  useHeaderRefresh(loadFiles);
  useEffect(() => {
    void loadFiles();
    window.addEventListener(AUTH_FILES_CHANGED_EVENT, loadFiles);
    return () => {
      invalidate();
      window.removeEventListener(AUTH_FILES_CHANGED_EVENT, loadFiles);
    };
  }, [invalidate, loadFiles]);

  const { cooldownResetting: resetting, handleCooldownReset } = useCooldownReset(
    setFiles,
    invalidate
  );
  const handleClearOne = (entry: CooldownEntry) => handleCooldownReset(entry.file);
  const now = useSyncExternalStore(
    files.some(hasCooldownRecords) ? cooldownClock.subscribe : noSubscription,
    cooldownClock.getSnapshot,
    cooldownClock.getSnapshot
  );
  const entries = useMemo(() => collectCooldownEntries(files, now), [files, now]);
  const tabs = getCooldownProviderTabs(entries);
  const activeTab = tabs.includes(tab) ? tab : 'all';
  const filteredEntries = filterCooldownEntries(entries, activeTab, search);
  const clearableEntries = filteredEntries.filter((entry) => entry.authIndex);
  const disableControls = !connected || loading || error;
  const oldBackend = files.length > 0 && files.every((file) => file.cooldownSnapshot === undefined);

  const handleClearAll = () => {
    const indices = [...new Set(clearableEntries.map((entry) => entry.authIndex))];
    const revision = apiClient.getConnectionRevision();
    const { showConfirmation, showNotification } = useNotificationStore.getState();
    showConfirmation({
      title: t('cooldowns_page.clear_all'),
      message: t('cooldowns_page.confirm', { count: indices.length }),
      confirmText: t('cooldowns_page.clear_all'),
      variant: 'primary',
      onConfirm: async () => {
        if (revision !== apiClient.getConnectionRevision()) return;
        setClearingAll(true);
        const cleared = new Set<string>();
        try {
          for (const index of indices) {
            if (revision !== apiClient.getConnectionRevision()) return;
            try {
              await authFilesApi.resetCooldown(index);
              cleared.add(index);
            } catch {
              // Continue with independent credentials and report the failure count below.
            }
          }
          if (revision !== apiClient.getConnectionRevision()) return;
          invalidate();
          setFiles((previous) =>
            previous.map((file) =>
              cleared.has(String(file.authIndex ?? '').trim()) && file.cooldownSnapshot
                ? { ...file, cooldownSnapshot: { ...file.cooldownSnapshot, records: [] } }
                : file
            )
          );
          const failed = indices.length - cleared.size;
          showNotification(
            failed
              ? t('cooldowns_page.failed', { count: cleared.size, failed })
              : t('cooldowns_page.cleared', { count: cleared.size }),
            failed ? 'error' : 'success'
          );
          // The event refreshes both this list and the sidebar badge.
          notifyAuthFilesChanged();
        } finally {
          setClearingAll(false);
        }
      },
    });
  };

  return (
    <div className={styles.page}>
      <header className={styles.header}>
        <div className={styles.copy}>
          <h1 className={styles.title}>{t('nav.cooldowns')}</h1>
          {connected && !oldBackend && !error && (!loading || files.length > 0) && (
            <p className={`${styles.meta} ${entries.length > 0 ? styles.metaCooling : ''}`}>
              {t('cooldowns_page.meta', {
                count: entries.length,
                records: entries.reduce((sum, entry) => sum + entry.summary.rows.length, 0),
              })}
            </p>
          )}
        </div>
        <div className={styles.actions}>
          {clearableEntries.length > 0 && (
            <button
              type="button"
              className={styles.secondaryAction}
              onClick={handleClearAll}
              disabled={disableControls || clearingAll || Object.keys(resetting).length > 0}
              aria-busy={clearingAll}
            >
              {clearingAll && (
                <IconRefreshCw size={14} className={styles.spinning} aria-hidden="true" />
              )}
              {t('cooldowns_page.clear_all')}
            </button>
          )}
          <button
            type="button"
            className={styles.primaryAction}
            onClick={loadFiles}
            disabled={!connected || loading || clearingAll}
            aria-busy={loading}
          >
            <IconRefreshCw
              size={14}
              className={loading ? styles.spinning : undefined}
              aria-hidden="true"
            />
            {t('common.refresh')}
          </button>
        </div>
      </header>
      {!connected ? (
        <EmptyState title={t('common.disconnected')} />
      ) : error ? (
        <EmptyState title={t('notification.refresh_failed')} />
      ) : loading && !files.length ? (
        <p role="status">{t('common.loading')}</p>
      ) : oldBackend ? (
        <EmptyState title={t('cooldowns_page.unsupported')} />
      ) : !entries.length ? (
        <EmptyState
          title={t('cooldowns_page.empty')}
          description={t('cooldowns_page.empty_hint')}
        />
      ) : (
        <div className={styles.workbench}>
          <ProviderTabs
            types={tabs}
            counts={buildCooldownProviderCounts(entries)}
            active={activeTab}
            resolvedTheme={theme}
            onChange={setTab}
          />
          <label className={styles.search}>
            <IconSearch size={16} aria-hidden="true" />
            <input
              type="search"
              aria-label={t('cooldowns_page.search')}
              placeholder={t('cooldowns_page.search')}
              value={search}
              onChange={(event) => setSearch(event.target.value)}
            />
          </label>
          {!filteredEntries.length ? (
            <EmptyState
              title={t('cooldowns_page.no_matches')}
              action={
                <Button
                  variant="secondary"
                  onClick={() => {
                    setSearch('');
                    setTab('all');
                  }}
                >
                  {t('cooldowns_page.reset')}
                </Button>
              }
            />
          ) : (
            <div className={styles.grid}>
              {filteredEntries.map((entry) => {
                const { file, provider, authIndex, displayName } = entry;
                const label = getTypeLabel(t, provider);
                return (
                  <article className={styles.card} key={`${provider}:${file.name}:${authIndex}`}>
                    <header className={styles.head}>
                      <span
                        className={styles.iconWrap}
                        style={
                          isThemeSurfaceIconProvider(provider)
                            ? { background: getThemeSurfaceIconBackground(theme) }
                            : undefined
                        }
                      >
                        <ProviderArtwork
                          provider={provider}
                          src={getAuthFileIcon(provider, theme)}
                          className={styles.icon}
                        >
                          <span className={styles.iconFallback} aria-hidden="true">
                            {label.slice(0, 1).toUpperCase()}
                          </span>
                        </ProviderArtwork>
                      </span>
                      <div className={styles.identity}>
                        <h2 className={styles.fileName} title={displayName}>
                          {displayName}
                        </h2>
                        <p className={styles.provider}>
                          {label}
                          {file.disabled && (
                            <span className={styles.disabled}>
                              {t('auth_files.health_status_disabled')}
                            </span>
                          )}
                        </p>
                      </div>
                    </header>
                    <AuthFileCooldownSection
                      snapshot={entry.snapshot}
                      defaultOpen
                      embedded
                      resetting={Boolean(resetting[authIndex])}
                      resetDisabled={
                        disableControls || Boolean(resetting[authIndex]) || clearingAll
                      }
                      onReset={authIndex ? () => handleClearOne(entry) : undefined}
                    />
                  </article>
                );
              })}
            </div>
          )}
        </div>
      )}
    </div>
  );
}
