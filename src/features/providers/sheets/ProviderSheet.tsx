import { Button } from '@/components/ui/Button';
import { useCallback, useEffect, useId, useImperativeHandle, useState, type Ref } from 'react';
import { useTranslation } from 'react-i18next';
import { Sheet } from '@/components/ui/Sheet';
import { IconLoader2, IconPencil } from '@/components/ui/icons';
import type { ProviderRecentUsageMap } from '@/components/providers/utils';
import { useNotificationStore } from '@/stores';
import { PROVIDER_DESCRIPTORS } from '../descriptors';
import { isMultiProtocolSponsorBrand } from '../sponsorDefinitions';
import type { ProviderBrand, ProviderEntryFormInput, ProviderResource } from '../types';
import type { UseProviderWorkbenchResult } from '../useProviderWorkbench';
import { BaseProviderForm } from './forms/BaseProviderForm';
import { ResourceDetailView } from './ResourceDetailView';
import { SponsorProviderForm } from './forms/SponsorProviderForm';
import styles from './forms/sharedForm.module.scss';

type SheetMode = 'detail' | 'create' | 'edit';

export interface ProviderSheetState {
  open: boolean;
  brand: ProviderBrand;
  mode: SheetMode;
  resource: ProviderResource | null;
}

export interface ProviderSheetHandle {
  confirmDiscardIfDirty: () => Promise<boolean>;
}

interface ProviderSheetProps {
  state: ProviderSheetState;
  onClose: () => void;
  onSwitchToEdit: () => void;
  workbench: UseProviderWorkbenchResult;
  onCreated: () => void;
  onUpdated: () => void;
  mutationDisabled?: boolean;
  usageByProvider?: ProviderRecentUsageMap;
  ref?: Ref<ProviderSheetHandle>;
}

export function ProviderSheet({
  state,
  onClose,
  onSwitchToEdit,
  workbench,
  onCreated,
  onUpdated,
  mutationDisabled = false,
  usageByProvider,
  ref,
}: ProviderSheetProps) {
  const { t } = useTranslation();
  const { showConfirmation } = useNotificationStore();
  const formId = useId();
  const [submitting, setSubmitting] = useState(false);
  const [isDirty, setIsDirty] = useState(false);

  // Reset dirty flag whenever the sheet is closed or the editing target
  // (brand / resource / mode) changes — the child form will re-mount and
  // re-report its own dirty state.
  useEffect(() => {
    setIsDirty(false);
  }, [state.brand, state.mode, state.resource?.id, state.open]);

  const handleDirtyChange = useCallback((dirty: boolean) => {
    setIsDirty(dirty);
  }, []);

  const descriptor = PROVIDER_DESCRIPTORS[state.brand];
  const isEditingForm = state.mode === 'create' || state.mode === 'edit';
  const formMutating = submitting || mutationDisabled;
  const submitDisabled = formMutating || (state.mode === 'edit' && !isDirty);

  const confirmDiscardIfDirty = useCallback((): Promise<boolean> => {
    if (!isEditingForm || !isDirty || submitting) {
      return Promise.resolve(true);
    }
    return new Promise<boolean>((resolve) => {
      showConfirmation({
        title: t('providersPage.unsavedChanges.title'),
        message: t('providersPage.unsavedChanges.message'),
        variant: 'danger',
        confirmText: t('providersPage.unsavedChanges.discard'),
        cancelText: t('providersPage.unsavedChanges.keepEditing'),
        onConfirm: () => resolve(true),
        onCancel: () => resolve(false),
      });
    });
  }, [isDirty, isEditingForm, showConfirmation, submitting, t]);

  useImperativeHandle(ref, () => ({ confirmDiscardIfDirty }), [confirmDiscardIfDirty]);

  const handleCancelClick = useCallback(() => {
    void confirmDiscardIfDirty().then((ok) => {
      if (ok) onClose();
    });
  }, [confirmDiscardIfDirty, onClose]);

  // One task heading ("Add Gemini key"); no eyebrow or subtitle that repeats it.
  const providerName = t(`providersPage.providerNames.${state.brand}`);
  const titleKeySuffix = descriptor.supportsName ? 'TitleNamed' : 'Title';
  const titleText = t(
    `providersPage.form.${
      state.mode === 'create' ? 'create' : state.mode === 'edit' ? 'edit' : 'detail'
    }${titleKeySuffix}`,
    { provider: providerName }
  );

  const handleCreate = useCallback(
    async (input: ProviderEntryFormInput) => {
      if (mutationDisabled) return;
      setSubmitting(true);
      try {
        await workbench.createProvider(state.brand, input);
        onCreated();
      } finally {
        setSubmitting(false);
      }
    },
    [mutationDisabled, onCreated, state.brand, workbench]
  );

  const handleUpdate = useCallback(
    async (input: ProviderEntryFormInput) => {
      if (!state.resource || mutationDisabled || !isDirty) return;
      setSubmitting(true);
      try {
        await workbench.updateProvider(state.resource, input);
        onUpdated();
      } finally {
        setSubmitting(false);
      }
    },
    [isDirty, mutationDisabled, onUpdated, state.resource, workbench]
  );

  const viewKey = `${state.brand}:${state.resource?.id ?? 'new'}:${state.mode}`;

  const renderBody = () => {
    if (state.mode === 'detail') {
      if (!state.resource) {
        return null;
      }
      return <ResourceDetailView resource={state.resource} usageByProvider={usageByProvider} />;
    }
    if (isMultiProtocolSponsorBrand(state.brand)) {
      return (
        <SponsorProviderForm
          key={viewKey}
          brand={state.brand}
          resource={state.resource}
          mode={state.mode}
          mutating={formMutating}
          formId={formId}
          onSubmit={state.mode === 'create' ? handleCreate : handleUpdate}
          onDirtyChange={handleDirtyChange}
        />
      );
    }
    return (
      <BaseProviderForm
        key={viewKey}
        brand={state.brand}
        resource={state.resource}
        mode={state.mode}
        mutating={formMutating}
        formId={formId}
        onSubmit={state.mode === 'create' ? handleCreate : handleUpdate}
        onDirtyChange={handleDirtyChange}
      />
    );
  };

  const footer =
    state.mode === 'detail' ? (
      state.resource ? (
        <>
          <Button
            size="sm"
            variant="ghost"
            type="button"
            className={`${styles.footerBtn} ${styles.footerBtnGhost}`}
            onClick={onClose}
          >
            {t('providersPage.actions.cancel')}
          </Button>
          <Button
            size="sm"
            variant="primary"
            type="button"
            className={`${styles.footerBtn} ${styles.footerBtnPrimary}`}
            onClick={onSwitchToEdit}
            disabled={formMutating}
          >
            <IconPencil size={14} />
            {t('providersPage.actions.edit')}
          </Button>
        </>
      ) : (
        <Button
          size="sm"
          variant="primary"
          type="button"
          className={`${styles.footerBtn} ${styles.footerBtnPrimary}`}
          onClick={onClose}
        >
          {t('providersPage.actions.cancel')}
        </Button>
      )
    ) : (
      <>
        <Button
          size="sm"
          variant="ghost"
          type="button"
          className={`${styles.footerBtn} ${styles.footerBtnGhost}`}
          onClick={handleCancelClick}
          disabled={submitting}
        >
          {t('providersPage.actions.cancel')}
        </Button>
        <Button
          size="sm"
          variant="primary"
          type="submit"
          form={formId}
          className={`${styles.footerBtn} ${styles.footerBtnPrimary}`}
          disabled={submitDisabled}
        >
          {submitting ? <IconLoader2 size={14} /> : null}
          {/* The verb names the task ("Add key"), matching the sheet title. */}
          {state.mode === 'create'
            ? descriptor.supportsName
              ? t('providersPage.actions.addProvider')
              : t('providersPage.actions.addKey')
            : t('providersPage.actions.save')}
        </Button>
      </>
    );

  return (
    <Sheet
      open={state.open}
      viewKey={viewKey}
      onClose={onClose}
      size={descriptor.sheetSize}
      title={titleText}
      footer={footer}
      closeDisabled={submitting}
      confirmClose={confirmDiscardIfDirty}
    >
      {renderBody()}
    </Sheet>
  );
}
