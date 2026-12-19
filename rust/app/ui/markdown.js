import { h, html, useMemo, useState } from "./preact.js";
import { lexer } from "./marked.js";
import { copy, openLink } from "./app.js";

export function Copy({ text, label = "Copy" }) {
  const [status, setStatus] = useState(label);
  async function save() {
    try {
      await copy(text);
      setStatus("Copied");
    } catch {
      setStatus("Copy failed");
    }
    setTimeout(() => setStatus(label), 1600);
  }
  return html`<button class="copy" onClick=${save}>${status}</button>`;
}

function link(token) {
  const label = renderTokens(token.tokens);
  if (!/^https?:\/\//i.test(token.href) || !URL.canParse(token.href)) return label;
  return html`<a href=${token.href} title=${token.href} onClick=${(event) => {
    event.preventDefault();
    openLink(token.href);
  }}>${label}</a>`;
}

const cells = (row, tag) => h("tr", {}, row.map((cell) => h(tag, {}, renderTokens(cell.tokens))));

// Only construct known elements. HTML, images and unsupported tokens remain text.
function renderTokens(tokens) {
  return tokens.map((token) => {
    const { type, text, tokens } = token;
    switch (type) {
      case "space": return null;
      case "br": return h("br");
      case "text": return tokens ? renderTokens(tokens) : text;
      case "paragraph": return h("p", {}, renderTokens(tokens));
      case "strong": case "em": case "del": case "blockquote": return h(type, {}, renderTokens(tokens));
      case "heading": return h("h" + token.depth, {}, renderTokens(tokens));
      case "codespan": return h("code", {}, text);
      case "code": return html`<div class="snippet"><${Copy} text=${text} label="Copy code" /><pre><code>${text}</code></pre></div>`;
      case "link": return link(token);
      case "image": return text;
      case "list": return h(token.ordered ? "ol" : "ul", token.ordered ? { start: token.start } : {},
        token.items.map((item) => h("li", {}, renderTokens(item.tokens))));
      case "table": return html`<div class="table-scroll"><table>
        <thead>${cells(token.header, "th")}</thead><tbody>${token.rows.map((row) => cells(row, "td"))}</tbody>
      </table></div>`;
      default: return token.raw;
    }
  });
}

export function Markdown({ text }) {
  const body = useMemo(() => {
    try {
      return renderTokens(lexer(text));
    } catch {
      return text;
    }
  }, [text]);
  return html`<div class="markdown selectable">${body}</div>`;
}
