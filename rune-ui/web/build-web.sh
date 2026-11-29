#!/usr/bin/env bash
# Builds the CPAMC Rune UI for the web.
#
#   web/build-web.sh [--dev] [--opt] [--out DIR] [--dist DIR] [--no-single] [--names]
#   web/build-web.sh --sync-brand      # only refresh web/index.html's brand icon, then exit
#
# 0. Inlines the Cobalt Matrix app tile (src/assets/brand/cpamc-icon.svg in the React project)
#    into index.html: as the SVG favicon (data: URI) and as the boot / WebGPU-fallback logo.
# 1. cargo build --lib --target wasm32-unknown-unknown (--release unless --dev)
# 2. wasm-bindgen --target web → DIR/app.js, DIR/app_bg.wasm, DIR/snippets/
#    (+ optional `wasm-opt -Oz` with --opt), Rune's full Inter faces, web/index.html
#    → a static folder (default rune-ui/target/web) to serve over HTTPS or localhost.
# 3. Unless --no-single: packs that folder into ONE self-contained HTML file,
#    DIST/management.html (default rune-ui/dist-rune), for CLIProxyAPI's management.html
#    hosting (50 MiB limit). Every asset is gzip-compressed and base64-inlined, then inflated in
#    the browser with DecompressionStream('gzip'); snippet modules load from blob: URLs and the
#    full Inter faces are served to Rune's font fetch from memory.
#
# Needs: rustup target wasm32-unknown-unknown, python3 (3.11+), and the wasm-bindgen CLI at
# exactly the version in Cargo.lock: cargo install wasm-bindgen-cli --version <v> --locked
set -euo pipefail

here=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
crate=$(cd "$here/.." && pwd)
out="$crate/target/web"
dist="$crate/dist-rune"
dev=false
opt=false
single=true
names=false
sync_only=false
usage="usage: web/build-web.sh [--dev] [--opt] [--out DIR] [--dist DIR] [--no-single] [--names] | --sync-brand"
while (($#)); do
    case "$1" in
        --dev) dev=true; shift ;;
        --opt) opt=true; shift ;;
        --out) out=${2:?--out needs a directory}; shift 2 ;;
        --dist) dist=${2:?--dist needs a directory}; shift 2 ;;
        --no-single) single=false; shift ;;
        --names) names=true; shift ;;
        --sync-brand) sync_only=true; shift ;;
        -h|--help) echo "$usage"; exit 0 ;;
        *) echo "unknown option: $1" >&2; echo "$usage" >&2; exit 2 ;;
    esac
done

# Brand icon: one source of truth, inlined so the single-file build needs no extra asset.
brand_svg="$crate/../src/assets/brand/cpamc-icon.svg"
sync_brand() { # sync_brand FILE: rewrites the favicon data URI and the boot logo in FILE.
    [[ -f $brand_svg ]] || { echo "warning: $brand_svg not found; keeping the inlined icon" >&2; return 0; }
    python3 - "$brand_svg" "$1" <<'PY'
import re, sys, urllib.parse
svg_path, html_path = sys.argv[1], sys.argv[2]
svg = open(svg_path, encoding="utf-8").read()
svg = re.sub(r"<!--.*?-->", "", svg, flags=re.S)
svg = re.sub(r">\s+<", "><", svg).strip()
html = open(html_path, encoding="utf-8").read()
uri = "data:image/svg+xml," + urllib.parse.quote(svg, safe=" /:=,;-_.()#'")
html, n = re.subn(r'(<link rel="icon" type="image/svg\+xml" id="cpamc-favicon" href=")[^"]*(")',
                  lambda m: m.group(1) + uri + m.group(2), html)
if n != 1:
    sys.exit(f"sync-brand: {html_path} lacks the cpamc-favicon <link>")
# Decorative next to the visible product name: hide it from assistive tech.
inline = re.sub(r'\s(role|aria-label)="[^"]*"', "", svg).replace("<svg ", '<svg aria-hidden="true" focusable="false" ', 1)
start, end = "<!-- cpamc:icon:start -->", "<!-- cpamc:icon:end -->"
i, j = html.find(start), html.find(end)
if i < 0 or j < 0:
    sys.exit(f"sync-brand: {html_path} lacks the cpamc:icon markers")
html = html[: i + len(start)] + inline + html[j:]
open(html_path, "w", encoding="utf-8").write(html)
print(f"sync-brand: {html_path} <- {svg_path} ({len(svg):,} bytes)")
PY
}
if $sync_only; then
    sync_brand "$here/index.html"
    exit 0
fi

mkdir -p "$out"
out=$(cd "$out" && pwd)

cd "$crate"
# The toolchain's own cargo, not a wrapper that might build elsewhere (as Rune's web-build.sh).
cargo=${CARGO:-$(rustup which cargo 2>/dev/null || command -v cargo)}
if [[ -z ${RUSTUP_TOOLCHAIN:-} ]] && toolchain=$(rustup show active-toolchain 2>/dev/null); then
    export RUSTUP_TOOLCHAIN=${toolchain%% *}
fi

# wasm-bindgen CLI must match the wasm-bindgen crate in Cargo.lock exactly.
[[ -f "$crate/Cargo.lock" ]] || "$cargo" fetch
want=$(python3 -c 'import sys,tomllib; print(next(p["version"] for p in tomllib.load(open(sys.argv[1],"rb"))["package"] if p["name"]=="wasm-bindgen"))' "$crate/Cargo.lock")
if ! command -v wasm-bindgen >/dev/null || [[ $(wasm-bindgen --version) != "wasm-bindgen $want" ]]; then
    echo "Install the matching CLI: cargo install wasm-bindgen-cli --version $want --locked" >&2
    exit 2
fi

if $dev; then
    profile=web-dev
    build=(--profile web-dev --config 'profile.web-dev.inherits="dev"' --config 'profile.web-dev.debug=0'
        --config 'profile.web-dev.package."*".opt-level=1')
    opt=false
else
    profile=release
    build=(--release)
    # Size-tuned release defaults (Rune's web-build.sh); override any via the environment.
    export CARGO_PROFILE_RELEASE_OPT_LEVEL=${CARGO_PROFILE_RELEASE_OPT_LEVEL:-s} \
        CARGO_PROFILE_RELEASE_LTO=${CARGO_PROFILE_RELEASE_LTO:-thin} \
        CARGO_PROFILE_RELEASE_CODEGEN_UNITS=${CARGO_PROFILE_RELEASE_CODEGEN_UNITS:-1} \
        CARGO_PROFILE_RELEASE_INCREMENTAL=false \
        CARGO_PROFILE_RELEASE_DEBUG=0 CARGO_PROFILE_RELEASE_STRIP=debuginfo
    # Keep the builder's home folder out of panic paths in a public wasm.
    export RUSTFLAGS="${RUSTFLAGS:-} --remap-path-prefix=$HOME=/home --remap-path-prefix=${CARGO_HOME:-$HOME/.cargo}=/cargo"
fi

start=$SECONDS
"$cargo" build --lib --target wasm32-unknown-unknown "${build[@]}"
target_dir=$("$cargo" metadata --format-version 1 --no-deps | python3 -c 'import json,sys; print(json.load(sys.stdin)["target_directory"])')
artifact="$target_dir/wasm32-unknown-unknown/$profile/cpamc_ui.wasm"
[[ -f $artifact ]] || { echo "cargo finished but $artifact is missing" >&2; exit 1; }

# Stage, then move into place, so a page loading mid-build never mixes builds.
next="$out/.next"
rm -rf "$next"
mkdir -p "$next"
bindgen=(--target web --out-dir "$next" --out-name app)
$dev || $names || bindgen+=(--remove-name-section)
wasm-bindgen "${bindgen[@]}" "$artifact"
if $opt; then
    command -v wasm-opt >/dev/null || { echo "--opt needs wasm-opt (binaryen) on PATH" >&2; exit 2; }
    keep=()
    $names && keep=(-g)
    wasm-opt -Oz ${keep[@]+"${keep[@]}"} --enable-bulk-memory --enable-nontrapping-float-to-int \
        --enable-sign-ext --enable-reference-types --enable-exception-handling \
        "$next/app_bg.wasm" -o "$next/app_bg.opt.wasm"
    mv "$next/app_bg.opt.wasm" "$next/app_bg.wasm"
fi

# Rune embeds Inter cut to Latin/Greek/Cyrillic and fetches the full faces from beside app.js
# after the first frame. Copy them from the resolved `rune` package.
rune_dir=$("$cargo" metadata --format-version 1 --filter-platform wasm32-unknown-unknown | python3 -c '
import json, sys, os
m = json.load(sys.stdin)
p = next((p for p in m["packages"] if p["name"] == "rune" and p.get("source")), None) \
    or next((p for p in m["packages"] if p["name"] == "rune"), None)
print(os.path.dirname(p["manifest_path"]) if p else "")
')
if [[ -n $rune_dir && -d "$rune_dir/assets/web" ]]; then
    cp "$rune_dir"/assets/web/Inter-*.ttf "$next/"
else
    echo "warning: Rune's assets/web fonts not found; text uses the embedded cut only" >&2
fi
cp "$here/index.html" "$next/index.html"
sync_brand "$next/index.html"

for entry in "$next"/*; do
    [[ -d $entry ]] && rm -rf "${out:?}/$(basename "$entry")"
    mv -f "$entry" "$out/"
done
rmdir "$next"
python3 -c 'import gzip,pathlib,sys; p=pathlib.Path(sys.argv[1]); b=p.read_bytes(); print(f"{p}: {len(b):,} bytes raw, {len(gzip.compress(b,mtime=0)):,} bytes gzip")' "$out/app_bg.wasm"
echo "Built $profile in $((SECONDS - start)) s. Static folder: $out"
echo "Serve it with: python3 -m http.server 8000 -d $out   (then open http://localhost:8000)"

$single || exit 0

# ---------------------------------------------------------------------------------------------
# Single-file management.html
# ---------------------------------------------------------------------------------------------
mkdir -p "$dist"
python3 - "$out" "$dist/management.html" <<'PY'
import base64, gzip, json, pathlib, re, sys

src = pathlib.Path(sys.argv[1])
dest = pathlib.Path(sys.argv[2])
LIMIT = 50 * 1024 * 1024  # CLIProxyAPI's management.html size limit

def packed(data: bytes) -> str:
    return base64.b64encode(gzip.compress(data, compresslevel=9, mtime=0)).decode("ascii")

# JS modules: app.js plus every wasm-bindgen snippet (Rune's bridge/platform JS, inline_js).
modules = {}
for path in sorted([src / "app.js", *src.glob("snippets/**/*.js")]):
    rel = path.relative_to(src).as_posix()
    text = path.read_text(encoding="utf-8")
    # A blob:/data: module has no hierarchical URL: resolve relative URLs against the page.
    text = text.replace("import.meta.url", "document.baseURI")
    modules[rel] = text

# Relative import specifiers each module uses, resolved to module paths.
spec_re = re.compile(r"""(\bfrom\s*|\bimport\s*\(?\s*)(['"])(\.{1,2}/[^'"]+)\2""")
def deps(rel):
    base = pathlib.PurePosixPath(rel).parent
    out = []
    for m in spec_re.finditer(modules[rel]):
        target = pathlib.PurePosixPath(*(base / m.group(3)).parts)
        parts = []
        for part in target.parts:
            if part == "..":
                parts.pop()
            elif part != ".":
                parts.append(part)
        # Third field: a dynamic `import(...)`, which may run after the loader has finished.
        out.append((m.group(3), "/".join(parts), m.group(1).lstrip().startswith("import") and "(" in m.group(1)))
    return out

for rel in modules:
    for spec, target, _dynamic in deps(rel):
        if target not in modules:
            sys.exit(f"single-file: {rel} imports {spec} ({target}), which was not built")

wasm = (src / "app_bg.wasm").read_bytes()
fonts = {p.name: packed(p.read_bytes()) for p in sorted(src.glob("Inter-*.ttf"))}
payload = {
    "modules": {rel: {"code": packed(code.encode("utf-8")), "deps": deps(rel)} for rel, code in modules.items()},
    "wasm": packed(wasm),
    "fonts": fonts,
}

loader = r"""
const CPAMC_ASSETS = __PAYLOAD__;
async function inflate(b64) {
  // Decode base64 through fetch(data:) (fast, streaming), else atob.
  let stream;
  try {
    stream = (await fetch('data:application/octet-stream;base64,' + b64)).body;
  } catch {
    const bin = atob(b64);
    const bytes = new Uint8Array(bin.length);
    for (let i = 0; i < bin.length; i++) bytes[i] = bin.charCodeAt(i);
    stream = new Blob([bytes]).stream();
  }
  return new Uint8Array(await new Response(stream.pipeThrough(new DecompressionStream('gzip'))).arrayBuffer());
}
async function loadApp() {
  if (typeof DecompressionStream !== 'function') {
    throw new Error('This browser lacks DecompressionStream; update it to load the single-file build.');
  }
  // Rune fetches its full Inter faces beside the app; serve them from memory.
  const fonts = {};
  for (const [name, b64] of Object.entries(CPAMC_ASSETS.fonts)) fonts[name] = inflate(b64);
  const realFetch = window.fetch.bind(window);
  window.fetch = (input, init) => {
    try {
      // Only plain reads of the font files are served from memory; anything else goes out as is.
      const method = String((init && init.method) || (input instanceof Request ? input.method : 'GET')).toUpperCase();
      if (method !== 'GET') return realFetch(input, init);
      const url = new URL(input instanceof Request ? input.url : String(input), document.baseURI);
      const name = url.pathname.split('/').pop();
      if (url.origin === location.origin && Object.hasOwn(fonts, name)) {
        return fonts[name].then((bytes) => new Response(bytes, { headers: { 'content-type': 'font/ttf' } }));
      }
    } catch {}
    return realFetch(input, init);
  };
  // Modules become blob: URLs, dependencies first, with relative specifiers rewritten.
  const urls = {};
  const texts = {};
  for (const [rel, m] of Object.entries(CPAMC_ASSETS.modules)) texts[rel] = new TextDecoder().decode(await inflate(m.code));
  const link = (rel, seen = new Set()) => {
    if (urls[rel]) return urls[rel];
    if (seen.has(rel)) throw new Error('import cycle at ' + rel);
    seen.add(rel);
    const map = Object.fromEntries(CPAMC_ASSETS.modules[rel].deps.map(([spec, target]) => [spec, link(target, seen)]));
    // Only import specifiers: the glue also uses these paths as wasm import-object keys.
    const code = texts[rel].replace(/(\bfrom\s*|\bimport\s*\(?\s*)(['"])(\.{1,2}\/[^'"]+)\2/g,
      (whole, pre, q, spec) => (map[spec] ? pre + q + map[spec] + q : whole));
    return (urls[rel] = URL.createObjectURL(new Blob([code], { type: 'text/javascript' })));
  };
  const { default: init } = await import(link('app.js'));
  // The static module graph is loaded and evaluated: release its blob: URLs. Modules reachable
  // through a dynamic import() may still be fetched later, so those (and their deps) stay.
  const keep = new Set();
  const hold = (rel) => {
    if (keep.has(rel)) return;
    keep.add(rel);
    for (const [, target] of CPAMC_ASSETS.modules[rel].deps) hold(target);
  };
  for (const m of Object.values(CPAMC_ASSETS.modules)) {
    for (const [, target, dynamic] of m.deps) if (dynamic) hold(target);
  }
  for (const [rel, url] of Object.entries(urls)) if (!keep.has(rel)) URL.revokeObjectURL(url);
  await init({ module_or_path: await inflate(CPAMC_ASSETS.wasm) });
}
"""
# Inline <script> safety: "</" (as in "</script>") and "<!--" must not appear in the embedded JSON;
# "<\/" and "<\!--" are the same strings to JavaScript.
payload_js = json.dumps(payload, separators=(",", ":")).replace("</", "<\\/").replace("<!--", "<\\!--")
loader = loader.replace("__PAYLOAD__", payload_js)

html = (src / "index.html").read_text(encoding="utf-8")
start, end = "/* cpamc:loader:start */", "/* cpamc:loader:end */"
i, j = html.find(start), html.find(end)
if i < 0 or j < 0:
    sys.exit("single-file: index.html lacks the cpamc:loader markers")
html = html[: i + len(start)] + loader + html[j:]
html = html.replace("<!doctype html>", "<!doctype html>\n<!-- CPAMC rune single-file build: generated by web/build-web.sh -->", 1)
dest.write_text(html, encoding="utf-8")
size = dest.stat().st_size
print(f"{dest}: {size:,} bytes ({size / 1048576:.1f} MiB of the 50 MiB limit)")
if size > LIMIT:
    sys.exit(f"single-file: {dest} is over CLIProxyAPI's 50 MiB management.html limit")
PY
