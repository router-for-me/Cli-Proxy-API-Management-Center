import type { ChangeSet } from '@codemirror/state';

/** CodeMirror positions count each line break once. Splice its edits into the
 * original stream, not the LF-normalized editor text, keeping untouched bytes. */
export function applySourceChanges(source: string, changes: ChangeSet): string {
  const separators = [...source.matchAll(/\r\n|\r|\n/g)];
  let line = 0;
  let extra = 0;
  const offset = (pos: number) => {
    while (line < separators.length && separators[line].index! - extra < pos) {
      extra += separators[line++][0].length - 1;
    }
    return pos + extra;
  };
  let result = '';
  let cursor = 0;
  changes.iterChanges((from, to, _fromB, _toB, inserted) => {
    result += source.slice(cursor, offset(from));
    const eol = separators[line]?.[0] ?? separators[line - 1]?.[0] ?? '\n';
    result += inserted.sliceString(0, inserted.length, eol);
    cursor = offset(to);
  });
  return result + source.slice(cursor);
}
