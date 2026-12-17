import { useState } from 'react';
import { Modal } from '@/components/ui/Modal';
import { Button } from '@/components/ui/Button';
import { apiClient } from '@/services/api';
import styles from './PasteCredentialDialog.module.scss';

type ImportResult = {
  count?: number;
  imported?: string[];
  notice?: string;
};

type Props = {
  open: boolean;
  onClose: () => void;
  onImported: () => void;
};

export function PasteCredentialDialog({ open, onClose, onImported }: Props) {
  const [text, setText] = useState('');
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState('');
  const [result, setResult] = useState<ImportResult | null>(null);

  const reset = () => {
    setText('');
    setLoading(false);
    setError('');
    setResult(null);
  };

  const close = () => {
    if (loading) return;
    reset();
    onClose();
  };

  const importCredentials = async () => {
    const input = text.trim();
    if (!input) {
      setError('请先粘贴凭证内容 / Paste credential content first.');
      return;
    }
    setLoading(true);
    setError('');
    setResult(null);
    try {
      const response = await apiClient.post<ImportResult>(
        '/resource/plugins/cpa-credential-splitter/split',
        { text: input, import: true }
      );
      setResult(response);
      onImported();
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : '导入失败 / Import failed.');
    } finally {
      setLoading(false);
    }
  };

  return (
    <Modal
      open={open}
      onClose={close}
      width={720}
      title="粘贴导入认证 / Paste credentials"
      closeDisabled={loading}
      footer={
        <div className={styles.footer}>
          <Button variant="ghost" size="sm" onClick={close} disabled={loading}>
            取消 / Cancel
          </Button>
          <Button size="sm" onClick={() => void importCredentials()} loading={loading}>
            导入 CPA / Import to CPA
          </Button>
        </div>
      }
    >
      <div className={styles.body}>
        <p className={styles.hint}>
          支持混杂文本、代码块、连续 JSON 和对象数组。/ Mixed text, code blocks, concatenated JSON,
          and arrays of objects are supported.
        </p>
        <textarea
          className={styles.textarea}
          value={text}
          onChange={(event) => setText(event.target.value)}
          placeholder={'把凭证内容粘贴到这里…\nPaste credentials here…'}
          spellCheck={false}
          disabled={loading}
          autoFocus
        />
        {error && <div className={styles.error}>{error}</div>}
        {result && (
          <div className={styles.success} role="status">
            已导入 {result.imported?.length ?? result.count ?? 0} 个认证文件 / Imported{' '}
            {result.imported?.length ?? result.count ?? 0} auth file(s).
          </div>
        )}
      </div>
    </Modal>
  );
}
