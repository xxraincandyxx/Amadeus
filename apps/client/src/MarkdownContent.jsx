// @amadeus-header
// summary: Renders safe GitHub-flavored Markdown for agent responses.
// layer: ui
// status: active
// feature_flags: none
// provides:
// - fn: MarkdownContent
// uses:
// - module: apps/client/src/CopyButton.jsx
// - module: apps/client/src/translationContext.js
// - library: react-markdown
// - library: remark-gfm
// invariants:
// - Raw HTML remains escaped by default.
// - External links open without granting opener access.
// side_effects:
// - Copies fenced code content through the browser clipboard API.
// tests:
// - cmd: npm run build
// @end-amadeus-header

import { useContext } from "react";
import { CopyButton } from "./CopyButton";
import { TranslationContext } from "./translationContext";
import ReactMarkdown from "react-markdown";
import remarkGfm from "remark-gfm";

function MarkdownCode({ children }) {
  const t = useContext(TranslationContext);
  const { className, children: source } = children.props;
  const text = String(source ?? "").replace(/\n$/, "");
  const language = className?.replace("language-", "");
  return (
    <div className="markdown-code-block">
      <div className="markdown-code-header">
        <span>{language || t("Code")}</span>
        <CopyButton text={text} label="Copy code" />
      </div>
      <pre><code className={className}>{text}</code></pre>
    </div>
  );
}

export function MarkdownContent({ text }) {
  return (
    <div className="markdown-content">
      <ReactMarkdown
        remarkPlugins={[remarkGfm]}
        components={{
          a: ({ children, ...props }) => <a {...props} target="_blank" rel="noreferrer">{children}</a>,
          code: ({ children }) => <code className="markdown-inline-code">{children}</code>,
          pre: MarkdownCode,
        }}
      >
        {text}
      </ReactMarkdown>
    </div>
  );
}
