import { useTranslations } from "./i18n";
import { Fragment, useState } from "react";
import { api } from "./api";
import { Check, Copy, FileCode2, ExternalLink } from "lucide-react";

export function CopyButton({ text }: { text: string }) {
  const t = useTranslations();
  const [status, setStatus] = useState<"idle" | "copied" | "failed">("idle");

  async function copy() {
    try {
      if (navigator.clipboard?.writeText) {
        await navigator.clipboard.writeText(text);
      } else {
        const field = document.createElement("textarea");
        field.value = text;
        field.style.position = "fixed";
        field.style.opacity = "0";
        const parent = document.querySelector("dialog[open]") ?? document.body;
        parent.append(field);
        field.select();
        try {
          if (!document.execCommand("copy"))
            throw new Error("Clipboard unavailable");
        } finally {
          field.remove();
        }
      }
      setStatus("copied");
    } catch {
      setStatus("failed");
    }
  }

  return (
    <button className="copy" type="button" onClick={copy} aria-live="polite">
      {status === "copied" ? <Check size={13} /> : <Copy size={13} />}
      {status === "copied"
        ? t.copied
        : status === "failed"
          ? t.copyFailed
          : t.copy}
    </button>
  );
}

export function CodeBlock({ text, label }: { text: string; label?: string }) {
  const t = useTranslations();
  return (
    <div className="code-block">
      <div className="code-top">
        <span>{label ?? t.text}</span>
        <CopyButton text={text} />
      </div>
      <pre>
        <code>{text}</code>
      </pre>
    </div>
  );
}

function inline(text: string) {
  return text
    .split(
      /(`[^`]+`|\[[^\]]+\]\((?:file:\/\/|https?:\/\/|\/)[^\n]*?\)|\*\*[^*]+\*\*)/g,
    )
    .map((part, key) => {
      if (part.startsWith("`") && part.endsWith("`") && part.length > 2) {
        return <code key={key}>{part.slice(1, -1)}</code>;
      }
      const link = part.match(/^\[([^\]]+)\]\((.+)\)$/);
      if (link) {
        const [, label, url] = link;
        if (url.startsWith("file://") || url.startsWith("/")) {
          const fragment = url.match(/#L(\d+)(?:-L?(\d+))?$/);
          const path = url.replace(/^file:\/\//, "").split("#")[0];
          let decodedPath = path;
          try {
            decodedPath = decodeURIComponent(path);
          } catch {
            /* Keep malformed paths readable. */
          }
          const normalizedFileUrl = url.startsWith("/")
            ? `file://${encodeURI(path).replace(/#/g, "%23")}${fragment?.[0] ?? ""}`
            : url;
          return (
            <button
              key={key}
              type="button"
              className="md-file-link"
              title={decodedPath}
              onClick={() => void api.openExternalLink(normalizedFileUrl)}
            >
              <FileCode2 size={13} />
              <span>{label}</span>
              {fragment && (
                <small>
                  :{fragment[1]}
                  {fragment[2] ? `-${fragment[2]}` : ""}
                </small>
              )}
            </button>
          );
        }
        return (
          <a
            key={key}
            className="md-web-link"
            href={url}
            onClick={(event) => {
              event.preventDefault();
              void api.openExternalLink(url);
            }}
          >
            {label}
            <ExternalLink size={12} />
          </a>
        );
      }
      if (part.startsWith("**") && part.endsWith("**") && part.length > 4) {
        return <strong key={key}>{part.slice(2, -2)}</strong>;
      }
      return <Fragment key={key}>{part}</Fragment>;
    });
}

const fence = /^\s*```\s*([^\s`]*)\s*$/;
const heading = /^\s*(#{1,6})\s+(.+)/;
const list = /^\s*([-+*]|\d+\.)\s+(.+)/;

export function Markdown({ content }: { content: string }) {
  const t = useTranslations();
  const lines = content.split(/\r?\n/);
  const blocks = [];

  for (let index = 0; index < lines.length;) {
    const key = index;
    const line = lines[index++];
    if (!line.trim()) continue;

    const opening = line.match(fence);
    if (opening) {
      const code = [];
      while (index < lines.length && !/^\s*```\s*$/.test(lines[index]))
        code.push(lines[index++]);
      if (index < lines.length) index++;
      blocks.push(
        <CodeBlock
          key={key}
          text={code.join("\n")}
          label={opening[1] || t.code}
        />,
      );
      continue;
    }

    const title = line.match(heading);
    if (title) {
      const Tag = (["h1", "h2", "h3", "h4", "h5", "h6"] as const)[
        title[1].length - 1
      ];
      blocks.push(<Tag key={key}>{inline(title[2])}</Tag>);
      continue;
    }

    const item = line.match(list);
    if (item) {
      const ordered = item[1].endsWith(".");
      const Tag = ordered ? "ol" : "ul";
      const items = [item[2]];
      while (index < lines.length) {
        const next = lines[index].match(list);
        if (!next || next[1].endsWith(".") !== ordered) break;
        items.push(next[2]);
        index++;
      }
      blocks.push(
        <Tag key={key} start={ordered ? parseInt(item[1], 10) : undefined}>
          {items.map((value, i) => (
            <li key={i}>{inline(value)}</li>
          ))}
        </Tag>,
      );
      continue;
    }

    const paragraph = [line];
    while (
      index < lines.length &&
      lines[index].trim() &&
      !fence.test(lines[index]) &&
      !heading.test(lines[index]) &&
      !list.test(lines[index])
    ) {
      paragraph.push(lines[index++]);
    }
    blocks.push(<p key={key}>{inline(paragraph.join("\n"))}</p>);
  }
  return <div className="markdown">{blocks}</div>;
}
