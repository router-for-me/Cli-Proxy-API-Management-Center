import { isAlias, isMap, isScalar, isSeq, Parser, parseAllDocuments, parseDocument } from 'yaml';

// The Go reader also recognizes bare CR and YAML 1.1 line separators. Each
// replacement is one UTF-16 code unit, so parser offsets still index source.
function parserView(source: string) {
  return source.replace(/\r(?!\n)|[\u0085\u2028\u2029]/g, '\n');
}

// Match the backend boundary: the first explicit end marker, otherwise the next
// document start. Parser offsets distinguish actual markers from scalar text.
export function splitConfigStream(source: string) {
  const view = parserView(source);
  let seenDocument = false;
  for (const token of new Parser().parse(view)) {
    if (token.type === 'doc-end' || (seenDocument && token.type === 'document')) {
      return { first: view.slice(0, token.offset), tail: source.slice(token.offset) };
    }
    if (token.type === 'document') seenDocument = true;
  }
  return { first: view, tail: '' };
}

export function validateConfigStream(source: string) {
  const docs = parseAllDocuments(parserView(source));
  if ('empty' in docs && docs.errors.length) throw docs.errors[0];
  for (const doc of docs) {
    if (doc.errors.length) throw doc.errors[0];
    doc.toJS({ mapAsMap: true }); // Includes alias resolution/expansion limits, as for a single source draft.
  }
}

export function serializeConfigHead(doc: ReturnType<typeof parseDocument>, first: string) {
  const bom = first.startsWith('\uFEFF') ? '\uFEFF' : '';
  return bom + doc.toString({ indent: 2, lineWidth: 120, minContentWidth: 0 });
}

// JavaScript's Number() does not recognize YAML's dotted infinity literals.
function sourceNumber(source: string): number {
  if (/^[-+]?\.(?:inf|Inf|INF)$/.test(source)) return source.startsWith('-') ? -Infinity : Infinity;
  return Number(source);
}

// A number's spelling may be data: Go decodes YAML scalars into []string using
// the source value (e.g. 001, +400 or 1e3). Keep it through visual previews,
// even for an alias whose anchor also has a non-string consumer elsewhere.
export function parseConfigDocument(yaml: string) {
  return parseDocument(yaml, {
    customTags: (tags) =>
      tags.map((tag) => {
        if (
          typeof tag === 'string' ||
          !tag.stringify ||
          !['tag:yaml.org,2002:int', 'tag:yaml.org,2002:float'].includes(tag.tag)
        )
          return tag;
        const stringify = tag.stringify;
        return {
          ...tag,
          stringify(node, ctx, onComment, onChompKeep) {
            if (
              node.type === 'PLAIN' &&
              node.source &&
              Object.is(sourceNumber(node.source), node.value)
            )
              return node.source;
            return stringify(node, ctx, onComment, onChompKeep);
          },
        };
      }),
  });
}

export const oauthRulesPath = ['oauth', 'request-scoped-errors'];

export const rebindModelsPath = ['routing', 'session-affinity-rebind-on-models'] as const;

const resolveNode = (doc: ReturnType<typeof parseDocument>, node: unknown): unknown =>
  isAlias(node) ? node.resolve(doc) : node;

export function resolveConfigNode(
  doc: ReturnType<typeof parseDocument>,
  path: readonly (string | number)[]
) {
  const resolve = (node: unknown) => resolveNode(doc, node);
  let node: unknown = resolve(doc.contents);
  for (const key of path) {
    node = resolve(isMap(node) || isSeq(node) ? node.get(key, true) : undefined);
  }
  return node;
}

/** Project just the typed []string field, never its anchor definition or unknown siblings. */
export function sourceStringList(
  doc: ReturnType<typeof parseDocument>,
  path: readonly (string | number)[],
  values: unknown[]
) {
  const node = resolveConfigNode(doc, path);
  if (!isSeq(node)) return values;
  return node.items.map((item, i) => {
    const term = resolveNode(doc, item);
    return isScalar(term) && term.value !== null ? (term.source ?? values[i]) : values[i];
  });
}
