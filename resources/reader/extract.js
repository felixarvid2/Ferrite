// Runs after Readability.js in an isolated world of the page (see
// app/src/browser/reader.rs): find the article in a copy of the document and
// answer with it as a plain tree. Rust checks everything again; this only
// keeps the answer small.
const MAX_ELEMENTS = 100000, MAX_NODES = 40000, MAX_DEPTH = 40, MAX_BYTES = 4000000;
if (document.getElementsByTagName("*").length > MAX_ELEMENTS) return null;
const article = new Readability(document.cloneNode(true), { serializer: el => el }).parse();
if (!article || !article.content) return null;

const DROP = new Set(["script", "style", "template", "noscript", "iframe", "frame", "object", "embed",
  "form", "input", "button", "select", "textarea", "canvas", "audio", "video", "dialog", "meta", "link", "base"]);
const KEEP = new Set(("a abbr address article aside b bdi bdo blockquote br caption cite code col colgroup data " +
  "dd del details dfn div dl dt em figcaption figure footer h1 h2 h3 h4 h5 h6 header hr i img ins kbd li main " +
  "mark ol p pre q rp rt ruby s samp section small span strong sub summary sup table tbody td tfoot th thead " +
  "time tr u ul var wbr").split(" "));
const ATTRS = ["href", "src", "alt", "title", "lang", "dir", "width", "height", "colspan", "rowspan", "span", "start", "value"];
let nodes = 0, bytes = 0;

function walk(from, out, depth, level) {
  for (let n = from.firstChild; n; n = n.nextSibling) {
    if (++nodes > MAX_NODES || bytes > MAX_BYTES || level > 400) return;
    if (n.nodeType === 3) {
      bytes += n.nodeValue.length;
      out.push(n.nodeValue);
      continue;
    }
    if (n.nodeType !== 1 || n.namespaceURI !== "http://www.w3.org/1999/xhtml") continue;
    const tag = n.localName;
    if (DROP.has(tag)) continue;
    if (!KEEP.has(tag) || depth >= MAX_DEPTH) {
      walk(n, out, depth, level + 1);
      continue;
    }
    const e = { t: tag, a: {}, c: [] };
    for (const name of ATTRS) {
      const v = n.getAttribute(name);
      if (v != null && v.length < 8000) { e.a[name] = v; bytes += v.length; }
    }
    walk(n, e.c, depth + 1, level + 1);
    out.push(e);
  }
}

const content = [];
walk({ firstChild: article.content }, content, 0, 0);
const line = v => typeof v === "string" ? v.slice(0, 500) : null;
return JSON.stringify({ title: line(article.title), byline: line(article.byline), siteName: line(article.siteName),
  lang: line(article.lang), dir: line(article.dir), content });
