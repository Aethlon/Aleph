import { useCallback, useEffect, useRef, useState } from 'react';
import { PhosphorIcon } from '../../components/PhosphorIcon';
import {
  WarningCircleIcon as AlertCircleIcon,
  ArrowUpRightIcon as ArrowUpRight01Icon,
  CheckCircleIcon as CheckmarkCircle01Icon,
  CopyIcon as Copy01Icon,
  CursorIcon as Cursor01Icon,
  GlobeIcon,
  MagicWandIcon as MagicWand01Icon,
  ArrowClockwiseIcon as RefreshIcon,
} from '@phosphor-icons/react';
import { openUrl } from '@tauri-apps/plugin-opener';
import { detectLocalhostPorts } from '../../lib/api/system';
import {
  designPreviewClose,
  designPreviewOpen,
  designPreviewPoll,
  designPreviewSetPicker,
  designPreviewStatus,
  normalizePreviewUrl,
  type DesignPick,
} from '../../lib/api/design';

function CopyAction({
  id,
  label,
  text,
  copied,
  onCopy,
}: {
  id: string;
  label: string;
  text: string;
  copied: string | null;
  onCopy: (id: string, text: string) => void;
}) {
  return (
    <button type="button" className="haw-mini-btn" onClick={() => onCopy(id, text)}>
      <PhosphorIcon
        icon={copied === id ? CheckmarkCircle01Icon : Copy01Icon}
        size={11}
        strokeWidth={1.7}
        color="currentColor"
      />
      {copied === id ? 'Copied' : label}
    </button>
  );
}

export default function DesignModePanel({ browser = false, embedded = false }: { browser?: boolean; embedded?: boolean }) {
  const [url, setUrl] = useState('http://localhost:3000');
  const [open, setOpen] = useState(false);
  const [picker, setPicker] = useState(true);
  const [pick, setPick] = useState<DesignPick | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [copied, setCopied] = useState<string | null>(null);
  const lastSeq = useRef(0);
  const urlTouched = useRef(false);

  useEffect(() => {
    let alive = true;
    void designPreviewStatus()
      .then((status) => {
        if (!alive) return;
        setOpen(status.open);
        if (status.url) setUrl(status.url);
      })
      .catch(() => {});
    void detectLocalhostPorts()
      .then((ports) => {
        if (!alive || urlTouched.current) return;
        const preferred = ports.find((port) => port >= 3000 && port <= 9999) ?? ports[0];
        if (preferred) setUrl(`http://localhost:${preferred}`);
      })
      .catch(() => {});
    return () => {
      alive = false;
    };
  }, []);

  useEffect(() => {
    return () => {
      // The preview is a separate webview; leaving Design mode closes it.
      void designPreviewClose().catch(() => {});
    };
  }, []);

  useEffect(() => {
    if (!open) return;
    let alive = true;
    const tick = async () => {
      try {
        const result = await designPreviewPoll();
        if (!alive) return;
        if (!result.open) {
          setOpen(false);
          return;
        }
        if (result.pick && result.pick.seq !== lastSeq.current) {
          lastSeq.current = result.pick.seq;
          setPick(result.pick);
          setError(null);
        }
      } catch {
        // A navigation can make one poll fail; the next tick recovers.
      }
    };
    void tick();
    const timer = window.setInterval(() => void tick(), 700);
    return () => {
      alive = false;
      window.clearInterval(timer);
    };
  }, [open]);

  useEffect(() => {
    if (!open) return;
    void designPreviewSetPicker(picker).catch(() => {});
  }, [open, picker]);

  const openPreview = useCallback(async () => {
    const target = normalizePreviewUrl(url);
    setUrl(target);
    urlTouched.current = true;
    setBusy(true);
    setError(null);
    try {
      const status = await designPreviewOpen(target);
      setOpen(status.open);
      setPick(null);
      lastSeq.current = 0;
      await designPreviewSetPicker(picker);
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
    } finally {
      setBusy(false);
    }
  }, [picker, url]);

  const closePreview = async () => {
    setBusy(true);
    try {
      await designPreviewClose();
      setOpen(false);
      setPicker(true);
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
    } finally {
      setBusy(false);
    }
  };

  const copy = async (id: string, text: string) => {
    try {
      await navigator.clipboard.writeText(text);
      setCopied(id);
      window.setTimeout(() => setCopied((current) => (current === id ? null : current)), 1600);
    } catch {
      setError('Clipboard is unavailable; select the text and copy it manually');
    }
  };

  const previewUrl = pick?.url || url;
  const bundle = pick
    ? `/* Selector */\n${pick.selector}\n\n/* Styles */\n${pick.css}\n\n<!-- Markup -->\n${pick.markup}`
    : '';

  return (
    <div className="haw-design-tab">
      <header className="haw-design-bar">
        <div className="haw-design-title">
          {!embedded && (
            <PhosphorIcon icon={browser ? GlobeIcon : MagicWand01Icon} size={13} strokeWidth={1.7} color="currentColor" />
          )}
          {!embedded && (browser ? 'Browser' : 'Design mode')}
          <span className={`haw-design-status${open ? ' open' : ''}`}>
            {open ? 'preview open' : 'closed'}
          </span>
        </div>
        <div className="haw-design-actions">
          {open && !browser && (
            <label className="haw-design-picker">
              <input
                type="checkbox"
                checked={picker}
                onChange={(e) => setPicker(e.target.checked)}
              />
              Pick elements
            </label>
          )}
          {open && (
            <button
              type="button"
              className="haw-icon-btn"
              title="Reload preview"
              onClick={() => void openPreview()}
              disabled={busy}
            >
              <PhosphorIcon icon={RefreshIcon} size={12} strokeWidth={1.8} color="currentColor" />
            </button>
          )}
          {open && (
            <button type="button" className="haw-mini-btn" onClick={() => void closePreview()}>
              Close
            </button>
          )}
        </div>
      </header>

      <form
        className="haw-design-url"
        onSubmit={(e) => {
          e.preventDefault();
          void openPreview();
        }}
      >
        <input
          value={url}
          onChange={(e) => {
            urlTouched.current = true;
            setUrl(e.target.value);
          }}
          placeholder="http://localhost:3000"
          aria-label="Preview URL"
          spellCheck={false}
        />
        <button type="submit" className="haw-mini-btn haw-primary" disabled={busy}>
          {busy ? 'Opening…' : open ? 'Navigate' : 'Open preview'}
        </button>
        <button
          type="button"
          className="haw-icon-btn"
          title="Open in browser"
          onClick={() => void openUrl(previewUrl).catch((e) => setError(String(e)))}
        >
          <PhosphorIcon icon={ArrowUpRight01Icon} size={12} strokeWidth={1.7} color="currentColor" />
        </button>
      </form>

      {error && (
        <div className="haw-design-error" role="alert">
          <PhosphorIcon icon={AlertCircleIcon} size={12} strokeWidth={1.7} color="currentColor" />
          {error}
        </div>
      )}

      {!pick && (
        <div className="haw-design-empty">
          <PhosphorIcon icon={Cursor01Icon} size={20} strokeWidth={1.4} color="currentColor" />
          <div>
            <strong>{open ? 'Click any element in the preview window.' : 'Open a local dev server to inspect it.'}</strong>
            <p>
              The preview runs in its own browser window so SPAs, stylesheets and fonts load
              normally. Click an element there; its selector, computed styles and markup appear
              here with copy actions.
            </p>
          </div>
        </div>
      )}

      {pick && (
        <div className="haw-design-result">
          <div className="haw-design-picked">
            <div className="haw-design-picked-main">
              <span className="haw-design-tag">
                {pick.tag}
                {pick.id ? `#${pick.id}` : ''}
                {pick.classes.length ? `.${pick.classes.slice(0, 3).join('.')}` : ''}
              </span>
              <span className="haw-design-dim">
                {Math.round(pick.rect.width)} × {Math.round(pick.rect.height)}
                {pick.title ? ` · ${pick.title}` : ''}
              </span>
            </div>
            <CopyAction
              id="all"
              label="Copy all"
              text={bundle}
              copied={copied}
              onCopy={(id, text) => void copy(id, text)}
            />
          </div>

          <section className="haw-design-block">
            <header>
              <span>Selector</span>
              <CopyAction
                id="selector"
                label="Copy"
                text={pick.selector}
                copied={copied}
                onCopy={(id, text) => void copy(id, text)}
              />
            </header>
            <pre>{pick.selector}</pre>
          </section>

          <section className="haw-design-block">
            <header>
              <span>Styles</span>
              <CopyAction
                id="css"
                label="Copy CSS"
                text={pick.css}
                copied={copied}
                onCopy={(id, text) => void copy(id, text)}
              />
            </header>
            <pre>{pick.css}</pre>
          </section>

          <section className="haw-design-block">
            <header>
              <span>
                Markup
                {pick.markup_truncated && <span className="haw-design-dim"> · truncated</span>}
              </span>
              <CopyAction
                id="markup"
                label="Copy HTML"
                text={pick.markup}
                copied={copied}
                onCopy={(id, text) => void copy(id, text)}
              />
            </header>
            <pre>{pick.markup}</pre>
          </section>

          {pick.text && (
            <section className="haw-design-block">
              <header>
                <span>
                  Text
                  {pick.text_truncated && <span className="haw-design-dim"> · truncated</span>}
                </span>
                <CopyAction
                  id="text"
                  label="Copy"
                  text={pick.text}
                  copied={copied}
                  onCopy={(id, text) => void copy(id, text)}
                />
              </header>
              <pre>{pick.text}</pre>
            </section>
          )}
        </div>
      )}
    </div>
  );
}
