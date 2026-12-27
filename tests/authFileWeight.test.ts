import { describe, expect, test } from 'bun:test';
import {
  buildAuthFileFieldsPatch,
  codexEditorTargetChanged,
  type PrefixProxyEditorState,
} from '../src/features/authFiles/hooks/useAuthFilesPrefixProxyEditor';
import {
  readAuthFileDisableCooling,
  readAuthFileUseSiwc,
  supportsAuthFileSiwc,
} from '../src/features/authFiles/constants';

const makeEditor = (json: Record<string, unknown>, weight: string): PrefixProxyEditorState => ({
  fileName: 'credential.json',
  fileInfoText: '',
  loading: false,
  saving: false,
  error: null,
  originalText: JSON.stringify(json),
  rawText: JSON.stringify(json),
  invalidContentPreview: '',
  json,
  providerKey: 'codex',
  prefix: '',
  proxyUrl: '',
  priority: '',
  weight,
  weightError: null,
  disableCooling: false,
  disableCoolingTouched: false,
  websockets: false,
  websocketsTouched: false,
  useSiwc: false,
  useSiwcTouched: false,
  usingApi: false,
  usingApiTouched: false,
  note: '',
  noteTouched: false,
  excludedModelsText: '',
  excludedModelsTouched: false,
  headersText: '',
  headersTouched: false,
  headersError: null,
});

const resolveError = (key: string) => key;

describe('auth-file SIWC toggle', () => {
  test('is Codex-only and reads stored boolean-compatible values', () => {
    expect(supportsAuthFileSiwc('codex')).toBe(true);
    expect(supportsAuthFileSiwc('claude')).toBe(false);
    expect(readAuthFileUseSiwc({})).toBe(false);
    expect(readAuthFileUseSiwc({ use_siwc: false })).toBe(false);
    expect(readAuthFileUseSiwc({ use_siwc: true })).toBe(true);
    expect(readAuthFileUseSiwc({ use_siwc: 'true' })).toBe(true);
  });

  test('disables SIWC without touching binding data or outer credentials', () => {
    const json = { use_siwc: true, siwc: { access_token: 'test-only' }, note: 'keep' };
    const original = JSON.stringify(json);
    const editor = { ...makeEditor(json, ''), useSiwcTouched: true };
    expect(buildAuthFileFieldsPatch(editor, resolveError)).toEqual({ use_siwc: false });
    expect(JSON.stringify(json)).toBe(original);
  });

  test('enables SIWC and ignores untouched, unchanged, or non-Codex state', () => {
    const editor = { ...makeEditor({}, ''), useSiwc: true, useSiwcTouched: true };
    expect(buildAuthFileFieldsPatch(editor, resolveError)).toEqual({ use_siwc: true });
    expect(buildAuthFileFieldsPatch({ ...editor, useSiwcTouched: false }, resolveError)).toEqual({});
    expect(buildAuthFileFieldsPatch({ ...editor, useSiwc: false }, resolveError)).toEqual({});
    expect(buildAuthFileFieldsPatch({ ...editor, providerKey: 'claude' }, resolveError)).toEqual({});
    expect(buildAuthFileFieldsPatch({ ...editor, json: { use_siwc: true } }, resolveError)).toEqual({});
  });
});

test('a delayed Codex lookup cannot grant the drawer another member’s revision', () => {
  const card = { name: 'same.json', authIndex: 'same', email: 'first@example.test' };
  const live = {
    ...card,
    id_token: { chatgpt_account_id: 'workspace' },
    daybreakBlue: { enabled: false, models: ['model'], revision: 'fresh' },
  };
  const changed = (email: string) => ({ ...live, email });
  const known = { ...card, id_token: live.id_token };
  expect(codexEditorTargetChanged(known, {}, changed('FIRST@example.test'))).toBe(false);
  expect(codexEditorTargetChanged(card, { account_id: 'workspace' }, live)).toBe(true);
  const noClaims = { ...card, daybreakBlue: live.daybreakBlue };
  expect(codexEditorTargetChanged(known, {}, noClaims)).toBe(true);
  expect(codexEditorTargetChanged(noClaims, {}, noClaims)).toBe(false);
  const other = changed('second@example.test');
  expect(codexEditorTargetChanged(card, card, other)).toBe(true);
  expect(codexEditorTargetChanged(card, other, other)).toBe(true);
  expect(codexEditorTargetChanged(card, other, live)).toBe(true);
  expect(codexEditorTargetChanged(card, { account_id: 'other' }, live)).toBe(true);
  const next = { ...live, daybreakBlue: { ...live.daybreakBlue, revision: 'next' } };
  expect(codexEditorTargetChanged(live, card, next)).toBe(true);
});

test('Daybreak patches only a changed preference for an eligible Codex account', () => {
  const draft = { models: ['gpt-6-sol'], initial: false, enabled: true, revision: 'r1' };
  const editor = { ...makeEditor({}, ''), daybreakBlue: draft };
  const patch = (daybreakBlue: typeof draft) =>
    buildAuthFileFieldsPatch({ ...editor, daybreakBlue }, resolveError);
  expect(patch(draft)).toEqual({ daybreak_blue: true });
  expect(patch({ ...draft, enabled: false, initial: true })).toEqual({ daybreak_blue: false });
  expect(patch({ ...draft, enabled: false })).toEqual({});
  expect(patch({ ...draft, models: [] })).toEqual({});
  expect(buildAuthFileFieldsPatch({ ...editor, providerKey: 'claude' }, resolveError)).toEqual({});
});

describe('auth-file credential weight patch', () => {
  test('writes numeric weight and uses null to restore the default', () => {
    expect(buildAuthFileFieldsPatch(makeEditor({}, '0'), resolveError)).toEqual({ weight: 0 });
    expect(buildAuthFileFieldsPatch(makeEditor({ weight: 5 }, ''), resolveError)).toEqual({
      weight: null,
    });
  });

  test('recognizes a numeric string in an existing auth file', () => {
    expect(buildAuthFileFieldsPatch(makeEditor({ weight: '7' }, '7'), resolveError)).toEqual({});
    expect(buildAuthFileFieldsPatch(makeEditor({ weight: '7' }, ''), resolveError)).toEqual({
      weight: null,
    });
  });

  test('rejects invalid and oversized values before PATCH', () => {
    expect(() => buildAuthFileFieldsPatch(makeEditor({}, '1.5'), resolveError)).toThrow(
      'auth_files.weight_invalid_integer'
    );
    expect(() => buildAuthFileFieldsPatch(makeEditor({}, '1000001'), resolveError)).toThrow(
      'auth_files.weight_invalid_max'
    );
  });
});

describe('auth-file disable cooling patch', () => {
  test('reads canonical and legacy boolean-compatible metadata', () => {
    expect(readAuthFileDisableCooling({ disable_cooling: 'true' })).toBe(true);
    expect(readAuthFileDisableCooling({ 'disable-cooling': 1 })).toBe(true);
    expect(
      readAuthFileDisableCooling({ disable_cooling: 'invalid', 'disable-cooling': true })
    ).toBe(true);
    expect(readAuthFileDisableCooling({ disable_cooling: false, 'disable-cooling': true })).toBe(
      false
    );
  });

  test('writes the canonical field when enabling the per-credential override', () => {
    const editor = {
      ...makeEditor({}, ''),
      disableCooling: true,
      disableCoolingTouched: true,
    };

    expect(buildAuthFileFieldsPatch(editor, resolveError)).toEqual({ disable_cooling: true });
  });

  test('preserves the legacy field name and writes false when disabling it', () => {
    const editor = {
      ...makeEditor({ 'disable-cooling': true }, ''),
      disableCooling: false,
      disableCoolingTouched: true,
    };

    expect(buildAuthFileFieldsPatch(editor, resolveError)).toEqual({ 'disable-cooling': false });
  });

  test('does not patch an untouched or unchanged override', () => {
    expect(buildAuthFileFieldsPatch(makeEditor({ disable_cooling: true }, ''), resolveError)).toEqual(
      {}
    );
    expect(
      buildAuthFileFieldsPatch(
        {
          ...makeEditor({ disable_cooling: 'true' }, ''),
          disableCooling: true,
          disableCoolingTouched: true,
        },
        resolveError
      )
    ).toEqual({});
  });
});

describe('auth-file excluded models patch', () => {
  test('writes normalized model patterns to the canonical field', () => {
    const editor = {
      ...makeEditor({}, ''),
      excludedModelsText: ' gpt-5-*\nGPT-5-*\nclaude-opus ',
      excludedModelsTouched: true,
    };

    expect(buildAuthFileFieldsPatch(editor, resolveError)).toEqual({
      excluded_models: ['gpt-5-*', 'claude-opus'],
    });
  });

  test('preserves the legacy hyphenated field name', () => {
    const editor = {
      ...makeEditor({ 'excluded-models': ['old-model'] }, ''),
      excludedModelsText: 'new-model',
      excludedModelsTouched: true,
    };

    expect(buildAuthFileFieldsPatch(editor, resolveError)).toEqual({
      'excluded-models': ['new-model'],
    });
  });

  test('clears exclusions with an empty array and ignores untouched values', () => {
    const original = { excluded_models: ['gpt-5-*'] };
    expect(buildAuthFileFieldsPatch(makeEditor(original, ''), resolveError)).toEqual({});
    expect(
      buildAuthFileFieldsPatch(
        {
          ...makeEditor(original, ''),
          excludedModelsText: '',
          excludedModelsTouched: true,
        },
        resolveError
      )
    ).toEqual({ excluded_models: [] });
  });
});
