import { useState, type FormEvent } from 'react';
import { useTranslation } from 'react-i18next';
import { Modal } from '@/components/ui/Modal';
import { Input } from '@/components/ui/Input';
import { checkEnterpriseProjectId } from '../antigravityEnterprise';
import { DialogTitle, type DialogHeading } from './OAuthFlowDialog';
import dialogStyles from './OAuthFlowDialog.module.scss';

export interface AntigravityEnterpriseDialogProps {
  open: boolean;
  heading: DialogHeading;
  /** Called with the bare, validated Google Cloud project ID. */
  onSubmit: (projectId: string) => void;
  onClose: () => void;
}

/**
 * Antigravity enterprise sign-in: collects the Google Cloud project that holds the enterprise
 * licence, then hands over to the regular Antigravity authorization dialog. The parent remounts
 * it with a new key on every open, so the field always starts empty.
 */
export function AntigravityEnterpriseDialog({
  open,
  heading,
  onSubmit,
  onClose,
}: AntigravityEnterpriseDialogProps) {
  const { t } = useTranslation();
  const [value, setValue] = useState('');
  const [touched, setTouched] = useState(false);
  const check = checkEnterpriseProjectId(value);
  const showError = touched && check.kind === 'invalid';

  const submit = (event: FormEvent<HTMLFormElement>) => {
    event.preventDefault();
    setTouched(true);
    if (check.kind === 'valid') onSubmit(check.projectId);
  };

  return (
    <Modal
      open={open}
      onClose={onClose}
      width={500}
      className={dialogStyles.dialog}
      title={<DialogTitle {...heading} />}
    >
      <form className={dialogStyles.stack} onSubmit={submit} noValidate>
        <p className={dialogStyles.hint}>{t('auth_login.antigravity_enterprise_description')}</p>
        <Input
          label={t('auth_login.antigravity_enterprise_project_label')}
          hint={t('auth_login.antigravity_enterprise_project_hint')}
          value={value}
          onChange={(event) => setValue(event.target.value)}
          onBlur={() => setTouched(true)}
          placeholder={t('auth_login.antigravity_enterprise_project_placeholder')}
          error={showError ? t('auth_login.antigravity_enterprise_project_invalid') : undefined}
          autoComplete="off"
          autoCapitalize="off"
          autoCorrect="off"
          spellCheck={false}
        />
        <div>
          <button type="submit" className={dialogStyles.primary} disabled={check.kind === 'empty'}>
            {t('auth_login.antigravity_enterprise_continue')}
          </button>
        </div>
      </form>
    </Modal>
  );
}
