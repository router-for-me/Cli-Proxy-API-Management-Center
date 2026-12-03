import { isAlias, isMap, isNode, isScalar, parseDocument, visit } from 'yaml';
import { ConfigDraftConflictError } from '@/services/api/configPatch';

// Copying anchored descendants would shadow their definitions. Moving an alias
// could also bind it to a different anchor at its destination.
export function assertPortable(node: unknown, path: readonly string[]) {
  if (!isNode(node)) return;
  visit(node, {
    Node: (_, child) => {
      if (isAlias(child) || child.anchor)
        throw new ConfigDraftConflictError(path, 'unsafe_yaml_structure');
    },
  });
}

export function prepareParents(
  doc: ReturnType<typeof parseDocument>,
  root: readonly string[],
  create: boolean
) {
  for (let i = 1; i <= root.length; i++) {
    const path = root.slice(0, i);
    const node = doc.getIn(path, true);
    if (isAlias(node)) {
      const target = node.resolve(doc);
      if (!isMap(target)) throw new ConfigDraftConflictError(path, 'unsafe_yaml_structure');
      const copy = target.clone();
      delete copy.anchor;
      assertPortable(copy, path);
      doc.setIn(path, copy);
    } else if (isMap(node)) {
      if (node.anchor) throw new ConfigDraftConflictError(path, 'unsafe_yaml_structure');
    } else if (node === undefined || (isScalar(node) && node.value === null && !node.anchor)) {
      if (!create) return;
      doc.setIn(path, doc.createNode({}));
    } else {
      throw new ConfigDraftConflictError(path, 'unsafe_yaml_structure');
    }
  }
}
