import { useState, type ReactNode } from 'react';
import { useTranslation } from 'react-i18next';
import { IconKey } from '@/components/ui/icons';
import type { AuthFileItem } from '@/types';
import { ClaudeReauthDialog } from './ClaudeReauthDialog';
import '../i18n';

/** "Sign in again" for one Claude credential; owns its re-authentication dialog. */
export function ClaudeSignInButton({
  file,
  className,
  disabled,
  children,
}: {
  file: AuthFileItem;
  className?: string;
  disabled?: boolean;
  children?: ReactNode;
}) {
  const { t } = useTranslation();
  const [open, setOpen] = useState(false);
  return (
    <>
      <button
        type="button"
        className={className}
        onClick={() => setOpen(true)}
        disabled={disabled || file.disabled === true}
        aria-haspopup="dialog"
      >
        <IconKey size={13} aria-hidden="true" />
        {children ?? t('pd_claude_login.sign_in_again')}
      </button>
      {open && <ClaudeReauthDialog file={file} onClose={() => setOpen(false)} />}
    </>
  );
}
