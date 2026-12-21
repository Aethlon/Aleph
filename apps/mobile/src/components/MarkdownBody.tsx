import * as Clipboard from 'expo-clipboard';
import * as Haptics from 'expo-haptics';
import React, { useState } from 'react';
import { Platform, ScrollView, StyleSheet, Text, TouchableOpacity, View } from 'react-native';
import { Check, Copy, Shapes } from 'phosphor-react-native';
import type { HaruTheme } from '../theme/tokens';

type Block =
  | { type: 'code'; lang: string; code: string }
  | { type: 'heading'; level: number; text: string }
  | { type: 'quote'; text: string }
  | { type: 'list'; items: { marker: string; text: string }[] }
  | { type: 'paragraph'; text: string };

/* -- Diagram fences -------------------------------------------------------- */

/**
 * The phone has no Excalidraw renderer, so a diagram fence would otherwise be
 * a wall of JSON. Recognize it and show a compact artifact card instead.
 */
export interface DiagramSummary {
  title: string;
  artifactId?: string;
  meta?: string;
}

const DIAGRAM_FENCE_RE =
  /```(?:genui|haru-ui|widget|ui-widget|excalidraw)(?:[ \t]+[^\r\n`]*)?[ \t]*\r?\n([\s\S]*?)```/i;

function asRecord(value: unknown): Record<string, unknown> | null {
  return value && typeof value === 'object' && !Array.isArray(value)
    ? (value as Record<string, unknown>)
    : null;
}

function str(value: unknown): string | undefined {
  return typeof value === 'string' && value.trim() ? value.trim() : undefined;
}

/** Summarize a genui block, a card document or a raw Excalidraw scene. */
function summarizeDiagram(value: unknown, depth = 0): DiagramSummary | null {
  if (depth > 4) return null;
  if (typeof value === 'string') {
    try {
      return summarizeDiagram(JSON.parse(value), depth + 1);
    } catch {
      return null;
    }
  }
  if (Array.isArray(value)) {
    const elements = value.filter((entry) => asRecord(entry)?.type);
    return elements.length ? { title: 'Diagram', meta: `${elements.length} elements` } : null;
  }
  const rec = asRecord(value);
  if (!rec) return null;
  if (Array.isArray(rec.blocks)) {
    for (const block of rec.blocks) {
      const summary = summarizeDiagram(block, depth + 1);
      if (summary) return summary;
    }
  }
  const type = str(rec.type)?.toLowerCase();
  const isDiagram =
    type === 'excalidraw' ||
    rec.document !== undefined ||
    rec.scene !== undefined ||
    Array.isArray(rec.elements) ||
    Array.isArray(rec.nodes);
  if (!isDiagram) return null;
  const document = asRecord(rec.document);
  const nodes = Array.isArray(document?.nodes)
    ? document.nodes.length
    : Array.isArray(rec.nodes)
      ? rec.nodes.length
      : undefined;
  const edges = Array.isArray(document?.edges)
    ? document.edges.length
    : Array.isArray(rec.edges)
      ? rec.edges.length
      : undefined;
  const elements = Array.isArray(rec.elements) ? rec.elements.length : undefined;
  const parts: string[] = [];
  if (nodes !== undefined) parts.push(`${nodes} ${nodes === 1 ? 'node' : 'nodes'}`);
  if (edges) parts.push(`${edges} ${edges === 1 ? 'link' : 'links'}`);
  if (elements !== undefined) parts.push(`${elements} elements`);
  return {
    title: str(rec.title) ?? str(document?.title) ?? 'Diagram',
    artifactId: str(rec.artifactId) ?? str(rec.artifact_id),
    meta: parts.join(' · ') || undefined,
  };
}

/** Detect a diagram fence in plain text (assistant prose or tool output). */
export function diagramSummaryFromText(text: string): DiagramSummary | null {
  if (!text || text.indexOf('```') === -1) return null;
  const match = DIAGRAM_FENCE_RE.exec(text);
  if (!match) return null;
  const body = (match[1] ?? '').trim();
  if (!body) return null;
  try {
    return summarizeDiagram(JSON.parse(body));
  } catch {
    return null;
  }
}

function codeDiagram(lang: string, code: string): DiagramSummary | null {
  const id = lang.toLowerCase().split(/[\s:.-]/)[0];
  if (!['genui', 'haru-ui', 'widget', 'ui-widget', 'excalidraw'].includes(id)) return null;
  try {
    return summarizeDiagram(JSON.parse(code));
  } catch {
    return null;
  }
}

function DiagramArtifactCard({
  summary,
  theme,
}: {
  summary: DiagramSummary;
  theme: HaruTheme;
}) {
  const meta = [summary.meta, summary.artifactId ? `artifact ${summary.artifactId}` : undefined]
    .filter(Boolean)
    .join(' · ');
  return (
    <View
      style={[
        styles.diagramCard,
        { backgroundColor: theme.bgSurface, borderColor: theme.borderSubtle },
      ]}
    >
      <View style={[styles.diagramIcon, { backgroundColor: theme.accentSoft }]}>
        <Shapes size={18} color={theme.accent} />
      </View>
      <View style={styles.diagramCopy}>
        <Text style={[styles.diagramTitle, { color: theme.textMain }]} numberOfLines={1}>
          {summary.title}
        </Text>
        <Text style={[styles.diagramMeta, { color: theme.textDim }]} numberOfLines={1}>
          {meta ? `${meta} · ` : ''}Open the desktop app to view
        </Text>
      </View>
    </View>
  );
}

function parseBlocks(markdown: string): Block[] {
  const lines = markdown.replace(/\r\n/g, '\n').split('\n');
  const blocks: Block[] = [];
  let i = 0;

  while (i < lines.length) {
    const line = lines[i];

    const fence = line.match(/^```([\w.+-]*)\s*$/);
    if (fence) {
      const lang = fence[1] || 'code';
      const codeLines: string[] = [];
      i += 1;
      while (i < lines.length && !/^```\s*$/.test(lines[i])) {
        codeLines.push(lines[i]);
        i += 1;
      }
      if (i < lines.length) i += 1;
      blocks.push({ type: 'code', lang, code: codeLines.join('\n') });
      continue;
    }

    if (!line.trim()) {
      i += 1;
      continue;
    }

    const heading = line.match(/^(#{1,4})\s+(.+)$/);
    if (heading) {
      blocks.push({ type: 'heading', level: heading[1].length, text: heading[2].trim() });
      i += 1;
      continue;
    }

    if (line.startsWith('>')) {
      const quoteLines: string[] = [];
      while (i < lines.length && lines[i].startsWith('>')) {
        quoteLines.push(lines[i].replace(/^>\s?/, ''));
        i += 1;
      }
      blocks.push({ type: 'quote', text: quoteLines.join('\n') });
      continue;
    }

    if (/^\s*(?:[-*+]|\d+\.)\s+/.test(line)) {
      const items: { marker: string; text: string }[] = [];
      while (i < lines.length) {
        const m = lines[i].match(/^\s*([-*+]|\d+\.)\s+(.+)$/);
        if (!m) break;
        items.push({ marker: m[1] === '-' || m[1] === '*' || m[1] === '+' ? '•' : m[1], text: m[2] });
        i += 1;
      }
      blocks.push({ type: 'list', items });
      continue;
    }

    const paraLines: string[] = [];
    while (
      i < lines.length &&
      lines[i].trim() &&
      !/^```/.test(lines[i]) &&
      !/^#{1,4}\s+/.test(lines[i]) &&
      !lines[i].startsWith('>') &&
      !/^\s*(?:[-*+]|\d+\.)\s+/.test(lines[i])
    ) {
      paraLines.push(lines[i]);
      i += 1;
    }
    if (paraLines.length) {
      blocks.push({ type: 'paragraph', text: paraLines.join('\n') });
    }
  }
  return blocks;
}

function renderInline(text: string, theme: HaruTheme, baseStyle: object) {
  const parts = text.split(/(`[^`]+`|\*\*[^*]+\*\*)/g);
  return parts.map((part, idx) => {
    if (part.startsWith('`') && part.endsWith('`') && part.length >= 2) {
      return (
        <Text
          key={idx}
          style={[
            baseStyle,
            {
              fontFamily: Platform.OS === 'ios' ? 'Menlo' : 'monospace',
              fontSize: 13.5,
              backgroundColor: theme.overlayActive,
              color: theme.accent,
            },
          ]}
        >
          {` ${part.slice(1, -1)} `}
        </Text>
      );
    }
    if (part.startsWith('**') && part.endsWith('**') && part.length >= 4) {
      return (
        <Text key={idx} style={[baseStyle, { fontWeight: '700', color: theme.textMain }]}>
          {part.slice(2, -2)}
        </Text>
      );
    }
    return (
      <Text key={idx} style={baseStyle}>
        {part}
      </Text>
    );
  });
}

function CodeBlockCard({ lang, code, theme }: { lang: string; code: string; theme: HaruTheme }) {
  const [copied, setCopied] = useState(false);

  const handleCopy = async () => {
    await Clipboard.setStringAsync(code);
    void Haptics.impactAsync(Haptics.ImpactFeedbackStyle.Light).catch(() => {});
    setCopied(true);
    setTimeout(() => setCopied(false), 1400);
  };

  return (
    <View
      style={[
        styles.codeWrap,
        {
          backgroundColor: theme.bgDeep,
          borderColor: theme.borderSubtle,
        },
      ]}
    >
      <View style={[styles.codeHead, { borderBottomColor: theme.borderSubtle }]}>
        <Text style={[styles.codeLang, { color: theme.textDim }]}>{lang}</Text>
        <TouchableOpacity onPress={handleCopy} style={styles.copyBtn} hitSlop={8}>
          {copied ? (
            <Check size={13} color={theme.success} weight="bold" />
          ) : (
            <Copy size={13} color={theme.textDim} />
          )}
          <Text style={[styles.copyText, { color: copied ? theme.success : theme.textDim }]}>
            {copied ? 'Copied' : 'Copy'}
          </Text>
        </TouchableOpacity>
      </View>
      <ScrollView horizontal showsHorizontalScrollIndicator={false}>
        <Text
          selectable
          style={[
            styles.codeText,
            {
              color: theme.textMain,
              fontFamily: Platform.OS === 'ios' ? 'Menlo' : 'monospace',
            },
          ]}
        >
          {code}
        </Text>
      </ScrollView>
    </View>
  );
}

export function MarkdownBody({ content, theme }: { content: string; theme: HaruTheme }) {
  const blocks = parseBlocks(content);
  const bodyStyle = { color: theme.textMain, fontSize: 15.5, lineHeight: 23.5 };

  return (
    <View style={styles.wrap}>
      {blocks.map((block, index) => {
        if (block.type === 'code') {
          const diagram = codeDiagram(block.lang, block.code);
          if (diagram) {
            return <DiagramArtifactCard key={index} summary={diagram} theme={theme} />;
          }
          return <CodeBlockCard key={index} lang={block.lang} code={block.code} theme={theme} />;
        }
        if (block.type === 'heading') {
          const size = block.level === 1 ? 20 : block.level === 2 ? 18 : 16;
          return (
            <Text
              key={index}
              selectable
              style={{
                color: theme.textMain,
                fontSize: size,
                fontWeight: '700',
                lineHeight: size + 7,
                marginTop: index === 0 ? 0 : 8,
              }}
            >
              {block.text}
            </Text>
          );
        }
        if (block.type === 'quote') {
          return (
            <View
              key={index}
              style={[
                styles.quote,
                {
                  borderLeftColor: theme.accent,
                  backgroundColor: theme.overlayHover,
                },
              ]}
            >
              <Text selectable style={[bodyStyle, { color: theme.textMuted }]}>
                {block.text}
              </Text>
            </View>
          );
        }
        if (block.type === 'list') {
          return (
            <View key={index} style={styles.list}>
              {block.items.map((item, li) => (
                <View key={li} style={styles.listItem}>
                  <Text style={[bodyStyle, { color: theme.textDim, width: 20 }]}>{item.marker}</Text>
                  <Text selectable style={[bodyStyle, { flex: 1 }]}>
                    {renderInline(item.text, theme, bodyStyle)}
                  </Text>
                </View>
              ))}
            </View>
          );
        }
        return (
          <Text key={index} selectable style={bodyStyle}>
            {renderInline(block.text, theme, bodyStyle)}
          </Text>
        );
      })}
    </View>
  );
}

const styles = StyleSheet.create({
  wrap: {
    gap: 10,
  },
  codeWrap: {
    borderWidth: 1,
    borderRadius: 12,
    overflow: 'hidden',
    marginVertical: 2,
  },
  codeHead: {
    flexDirection: 'row',
    alignItems: 'center',
    justifyContent: 'space-between',
    paddingHorizontal: 12,
    paddingVertical: 7,
    borderBottomWidth: StyleSheet.hairlineWidth,
  },
  codeLang: {
    fontSize: 11,
    fontWeight: '600',
    textTransform: 'uppercase',
    letterSpacing: 0.6,
  },
  copyBtn: {
    flexDirection: 'row',
    alignItems: 'center',
    gap: 5,
  },
  copyText: {
    fontSize: 11.5,
    fontWeight: '600',
  },
  codeText: {
    padding: 12,
    fontSize: 12.5,
    lineHeight: 19,
  },
  diagramCard: {
    flexDirection: 'row',
    alignItems: 'center',
    gap: 10,
    borderWidth: 1,
    borderRadius: 12,
    padding: 12,
    marginVertical: 2,
  },
  diagramIcon: {
    width: 34,
    height: 34,
    borderRadius: 9,
    alignItems: 'center',
    justifyContent: 'center',
  },
  diagramCopy: {
    flex: 1,
    gap: 2,
  },
  diagramTitle: {
    fontSize: 14,
    fontWeight: '700',
  },
  diagramMeta: {
    fontSize: 12,
  },
  quote: {
    borderLeftWidth: 2.5,
    borderRadius: 8,
    paddingHorizontal: 12,
    paddingVertical: 8,
  },
  list: {
    gap: 5,
  },
  listItem: {
    flexDirection: 'row',
    alignItems: 'flex-start',
  },
});
