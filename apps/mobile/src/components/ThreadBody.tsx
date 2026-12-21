import * as Clipboard from 'expo-clipboard';
import * as Haptics from 'expo-haptics';
import React, { useEffect, useRef, useState } from 'react';
import {
  ActivityIndicator,
  ScrollView,
  StyleSheet,
  Text,
  TextInput,
  TouchableOpacity,
  View,
} from 'react-native';
import {
  Brain,
  CaretDown,
  CaretRight,
  Check,
  CheckCircle,
  Copy,
  GitBranch,
  ListChecks,
  Terminal,
  WarningCircle,
  X,
} from 'phosphor-react-native';
import { isActiveRunStatus, relTime, toolLabel } from '../lib/format';
import type { ThreadDetail, ThreadMessage, ThreadToolPart } from '../lib/types';
import { useAppStore } from '../store/useAppStore';
import type { HaruTheme } from '../theme/tokens';
import { diagramSummaryFromText, MarkdownBody } from './MarkdownBody';

function ToolTraceCard({ tools, theme }: { tools: ThreadToolPart[]; theme: HaruTheme }) {
  const [open, setOpen] = useState(false);
  if (!tools.length) return null;
  const activeCount = tools.filter((t) => isActiveRunStatus(t.status)).length;

  return (
    <View
      style={[
        styles.traceCard,
        { backgroundColor: theme.bgPanel, borderColor: theme.borderSubtle },
      ]}
    >
      <TouchableOpacity
        onPress={() => setOpen((v) => !v)}
        style={styles.traceHeader}
      >
        {activeCount > 0 ? (
          <ActivityIndicator size="small" color={theme.accent} />
        ) : (
          <Terminal size={14} color={theme.textMuted} />
        )}
        <Text style={[styles.traceTitle, { color: theme.textMuted }]}>
          {activeCount > 0
            ? `Running ${activeCount} step${activeCount > 1 ? 's' : ''} (${tools.length} total)`
            : `${tools.length} tool step${tools.length > 1 ? 's' : ''}`}
        </Text>
        {open ? (
          <CaretDown size={14} color={theme.textDim} />
        ) : (
          <CaretRight size={14} color={theme.textDim} />
        )}
      </TouchableOpacity>

      {open ? (
        <View style={styles.traceList}>
          {tools.map((t, i) => {
            const label = toolLabel(t.name, t.arguments || t.input);
            const running = isActiveRunStatus(t.status);
            const errored = Boolean(t.error) || String(t.status || '').toLowerCase() === 'error';
            const diagram = t.output ? diagramSummaryFromText(t.output) : null;
            return (
              <View key={t.id || t.call_id || `${t.name}-${i}`} style={styles.toolRow}>
                <View style={styles.toolHead}>
                  {running ? (
                    <ActivityIndicator size="small" color={theme.accent} />
                  ) : errored ? (
                    <WarningCircle size={13} color={theme.error} />
                  ) : (
                    <CheckCircle size={13} color={theme.success} />
                  )}
                  <Text style={[styles.toolName, { color: theme.textMain }]} numberOfLines={2}>
                    {label}
                  </Text>
                </View>
                {t.error ? (
                  <Text style={[styles.toolPreview, { color: theme.error }]} numberOfLines={3}>
                    {t.error}
                  </Text>
                ) : diagram ? (
                  <Text style={[styles.toolPreview, { color: theme.textDim }]} numberOfLines={1}>
                    {`Diagram · ${diagram.title} · open on desktop`}
                  </Text>
                ) : t.output ? (
                  <Text style={[styles.toolPreview, { color: theme.textDim }]} numberOfLines={3}>
                    {t.output}
                  </Text>
                ) : null}
              </View>
            );
          })}
        </View>
      ) : null}
    </View>
  );
}

function ReasoningBlock({
  text,
  theme,
  defaultOpen = false,
}: {
  text: string;
  theme: HaruTheme;
  defaultOpen?: boolean;
}) {
  const [open, setOpen] = useState(defaultOpen);
  if (!text.trim()) return null;

  return (
    <View
      style={[
        styles.traceCard,
        { backgroundColor: theme.bgSurface, borderColor: theme.borderSubtle },
      ]}
    >
      <TouchableOpacity onPress={() => setOpen((v) => !v)} style={styles.traceHeader}>
        <Brain size={14} color={theme.accent} />
        <Text style={[styles.traceTitle, { color: theme.textMuted }]}>Thinking</Text>
        {open ? (
          <CaretDown size={14} color={theme.textDim} />
        ) : (
          <CaretRight size={14} color={theme.textDim} />
        )}
      </TouchableOpacity>
      {open ? (
        <Text style={[styles.reasoningText, { color: theme.textDim }]}>{text}</Text>
      ) : null}
    </View>
  );
}

function AssistantMessage({
  msg,
  theme,
}: {
  msg: ThreadMessage;
  theme: HaruTheme;
}) {
  const [copied, setCopied] = useState(false);

  const handleCopy = async () => {
    await Clipboard.setStringAsync(msg.content || '');
    void Haptics.selectionAsync().catch(() => {});
    setCopied(true);
    setTimeout(() => setCopied(false), 1400);
  };

  return (
    <View style={styles.assistantWrap}>
      {msg.parts?.notice_title ? (
        <View style={[styles.noticeCard, { backgroundColor: theme.infoSoft, borderColor: theme.info }]}>
          <Text style={[styles.noticeTitle, { color: theme.info }]}>{msg.parts.notice_title}</Text>
          {msg.parts.notice_detail ? (
            <Text style={[styles.noticeDetail, { color: theme.textMain }]}>
              {msg.parts.notice_detail}
            </Text>
          ) : null}
        </View>
      ) : null}

      {msg.parts?.reasoning ? (
        <ReasoningBlock text={msg.parts.reasoning} theme={theme} />
      ) : null}

      {msg.parts?.tools && msg.parts.tools.length > 0 ? (
        <ToolTraceCard tools={msg.parts.tools} theme={theme} />
      ) : null}

      {msg.content?.trim() ? (
        <MarkdownBody content={msg.content} theme={theme} />
      ) : null}

      {msg.content?.trim() ? (
        <TouchableOpacity onPress={() => void handleCopy()} style={styles.msgActionBtn}>
          {copied ? (
            <Check size={13} color={theme.success} weight="bold" />
          ) : (
            <Copy size={13} color={theme.textDim} />
          )}
          <Text style={[styles.msgActionText, { color: copied ? theme.success : theme.textDim }]}>
            {copied ? 'Copied' : 'Copy'}
          </Text>
        </TouchableOpacity>
      ) : null}
    </View>
  );
}

export function ThreadBody({
  theme,
  thread,
}: {
  theme: HaruTheme;
  thread: ThreadDetail;
}) {
  const scrollRef = useRef<React.ComponentRef<typeof ScrollView>>(null);
  const liveText = useAppStore((s) => s.liveText);
  const liveReasoning = useAppStore((s) => s.liveReasoning);
  const liveTools = useAppStore((s) => s.liveTools);
  const pendingApprovals = useAppStore((s) => s.pendingApprovals);
  const pendingPlan = useAppStore((s) => s.pendingPlan);
  const pendingQuestion = useAppStore((s) => s.pendingQuestion);
  const queue = useAppStore((s) => s.queue);

  const resolveApproval = useAppStore((s) => s.resolveApproval);
  const approvePlan = useAppStore((s) => s.approvePlan);
  const rejectPlan = useAppStore((s) => s.rejectPlan);
  const answerQuestion = useAppStore((s) => s.answerQuestion);
  const cancelQueuedItem = useAppStore((s) => s.cancelQueuedItem);

  const [questionText, setQuestionText] = useState('');
  const [selectedOptions, setSelectedOptions] = useState<string[]>([]);

  const isRunning = isActiveRunStatus(thread.status);
  const threadQueue = queue.filter((q) => !q.thread_id || q.thread_id === thread.thread_id);

  useEffect(() => {
    setSelectedOptions([]);
    setQuestionText('');
  }, [pendingQuestion?.question_id]);

  useEffect(() => {
    const timer = setTimeout(() => {
      scrollRef.current?.scrollToEnd({ animated: true });
    }, 60);
    return () => clearTimeout(timer);
  }, [
    thread.runs.length,
    liveText,
    liveTools.length,
    pendingApprovals.length,
    pendingPlan,
    pendingQuestion,
  ]);

  const submitQuestion = () => {
    const answer =
      questionText.trim() ||
      selectedOptions.join(', ') ||
      pendingQuestion?.questions[0]?.options?.[0] ||
      '';
    if (!answer) return;
    void answerQuestion(answer, pendingQuestion?.question_id);
    setQuestionText('');
    setSelectedOptions([]);
  };

  return (
    <ScrollView
      ref={scrollRef}
      style={styles.scroll}
      contentContainerStyle={styles.content}
      keyboardShouldPersistTaps="handled"
    >
      {/* Run badges */}
      {thread.worktree ? (
        <View style={[styles.worktreePill, { backgroundColor: theme.bgSurface, borderColor: theme.borderSubtle }]}>
          <GitBranch size={13} color={theme.accent} />
          <Text style={[styles.worktreeText, { color: theme.textMuted }]} numberOfLines={1}>
            Worktree: {thread.worktree.branch}
          </Text>
        </View>
      ) : null}

      {thread.runs.map((run, rIdx) => (
        <View key={run.session_id || `${rIdx}`} style={styles.runGroup}>
          {run.messages.map((msg, mIdx) => {
            if (msg.role === 'user') {
              return (
                <View key={`${rIdx}-${mIdx}`} style={styles.userRow}>
                  <View style={[styles.userBubble, { backgroundColor: theme.bgUserBubble }]}>
                    <Text style={[styles.userText, { color: theme.textMain }]}>
                      {msg.content}
                    </Text>
                  </View>
                </View>
              );
            }
            if (msg.role === 'system') return null;
            return <AssistantMessage key={`${rIdx}-${mIdx}`} msg={msg} theme={theme} />;
          })}

          {run.error && !isActiveRunStatus(run.status) ? (
            <View style={[styles.errorCard, { backgroundColor: theme.errorSoft, borderColor: theme.error }]}>
              <WarningCircle size={16} color={theme.error} />
              <Text style={[styles.errorText, { color: theme.error }]}>{run.error}</Text>
            </View>
          ) : null}
        </View>
      ))}

      {/* Live stream section */}
      {(isRunning || liveText || liveReasoning || liveTools.length > 0) ? (
        <View style={styles.liveWrap}>
          {liveReasoning ? (
            <ReasoningBlock text={liveReasoning} theme={theme} defaultOpen />
          ) : null}
          {liveTools.length > 0 ? <ToolTraceCard tools={liveTools} theme={theme} /> : null}
          {liveText ? <MarkdownBody content={liveText} theme={theme} /> : null}
          {isRunning ? (
            <View style={styles.thinkingRow}>
              <ActivityIndicator size="small" color={theme.accent} />
              <Text style={[styles.thinkingLabel, { color: theme.textDim }]}>
                Aleph is working…
              </Text>
            </View>
          ) : null}
        </View>
      ) : null}

      {/* Pending Approvals */}
      {pendingApprovals.map((a) => (
        <View
          key={a.approval_id}
          style={[styles.gateCard, { backgroundColor: theme.bgSurface, borderColor: theme.warning }]}
        >
          <View style={styles.gateHead}>
            <WarningCircle size={18} color={theme.warning} weight="fill" />
            <Text style={[styles.gateTitle, { color: theme.textMain }]}>
              Permission required · {a.tool}
            </Text>
          </View>
          <Text style={[styles.gateBody, { color: theme.textMuted }]}>
            {a.sentence || a.reason || `Approve executing ${a.tool}`}
          </Text>
          {a.resource ? (
            <Text style={[styles.gateResource, { color: theme.accent }]} numberOfLines={2}>
              {a.resource}
            </Text>
          ) : null}
          {a.preview ? (
            <View style={[styles.previewBox, { backgroundColor: theme.bgDeep, borderColor: theme.borderSubtle }]}>
              <Text style={[styles.previewCode, { color: theme.textMuted }]} numberOfLines={6}>
                {a.preview}
              </Text>
            </View>
          ) : null}
          <View style={styles.gateActions}>
            <TouchableOpacity
              onPress={() => void resolveApproval(a.approval_id, false)}
              style={[styles.gateBtnSecondary, { backgroundColor: theme.bgElevated, borderColor: theme.borderStrong }]}
            >
              <Text style={[styles.gateBtnSecondaryText, { color: theme.textMain }]}>Deny</Text>
            </TouchableOpacity>
            <TouchableOpacity
              onPress={() => void resolveApproval(a.approval_id, true)}
              style={[styles.gateBtnPrimary, { backgroundColor: theme.accentFill }]}
            >
              <Text style={styles.gateBtnPrimaryText}>Allow</Text>
            </TouchableOpacity>
          </View>
        </View>
      ))}

      {/* Pending Plan */}
      {pendingPlan ? (
        <View style={[styles.gateCard, { backgroundColor: theme.bgSurface, borderColor: theme.accentBorder }]}>
          <View style={styles.gateHead}>
            <ListChecks size={18} color={theme.accent} weight="bold" />
            <Text style={[styles.gateTitle, { color: theme.textMain }]}>Plan ready for review</Text>
          </View>
          {pendingPlan.goal ? (
            <Text style={[styles.gateBody, { color: theme.textMain, fontWeight: '600' }]}>
              {pendingPlan.goal}
            </Text>
          ) : null}
          {(pendingPlan.tasks || []).map((t, idx) => (
            <View key={idx} style={styles.planTaskRow}>
              <Text style={[styles.planIndex, { color: theme.accent }]}>{idx + 1}.</Text>
              <Text style={[styles.planTaskText, { color: theme.textMuted }]}>
                {t.title || t.goal || t.description}
              </Text>
            </View>
          ))}
          <View style={styles.gateActions}>
            <TouchableOpacity
              onPress={() => void rejectPlan()}
              style={[styles.gateBtnSecondary, { backgroundColor: theme.bgElevated, borderColor: theme.borderStrong }]}
            >
              <Text style={[styles.gateBtnSecondaryText, { color: theme.textMain }]}>Reject</Text>
            </TouchableOpacity>
            <TouchableOpacity
              onPress={() => void approvePlan()}
              style={[styles.gateBtnPrimary, { backgroundColor: theme.accentFill }]}
            >
              <Text style={styles.gateBtnPrimaryText}>Approve & Execute</Text>
            </TouchableOpacity>
          </View>
        </View>
      ) : null}

      {/* Pending Question */}
      {pendingQuestion ? (
        <View style={[styles.gateCard, { backgroundColor: theme.bgSurface, borderColor: theme.accentBorder }]}>
          <Text style={[styles.gateTitle, { color: theme.textMain }]}>
            {pendingQuestion.header || 'Aleph needs your input'}
          </Text>
          {(pendingQuestion.questions || []).map((q, qi) => (
            <View key={qi} style={{ gap: 8 }}>
              <Text style={[styles.gateBody, { color: theme.textMuted }]}>{q.question}</Text>
              <View style={styles.qOptionsWrap}>
                {(q.options || []).map((opt) => {
                  const chosen = selectedOptions.includes(opt);
                  return (
                    <TouchableOpacity
                      key={opt}
                      onPress={() => {
                        if (q.multiSelect) {
                          setSelectedOptions((prev) =>
                            prev.includes(opt) ? prev.filter((x) => x !== opt) : [...prev, opt]
                          );
                        } else {
                          setSelectedOptions([opt]);
                        }
                      }}
                      style={[
                        styles.qOptChip,
                        {
                          backgroundColor: chosen ? theme.accentSoft : theme.bgPanel,
                          borderColor: chosen ? theme.accent : theme.borderSubtle,
                        },
                      ]}
                    >
                      <Text style={[styles.qOptText, { color: chosen ? theme.accent : theme.textMain }]}>
                        {opt}
                      </Text>
                    </TouchableOpacity>
                  );
                })}
              </View>
            </View>
          ))}
          <TextInput
            value={questionText}
            onChangeText={setQuestionText}
            placeholder="Custom answer…"
            placeholderTextColor={theme.textDim}
            style={[
              styles.qInput,
              {
                color: theme.textMain,
                backgroundColor: theme.bgPanel,
                borderColor: theme.borderSubtle,
              },
            ]}
          />
          <TouchableOpacity
            onPress={submitQuestion}
            style={[styles.gateBtnPrimary, { backgroundColor: theme.accentFill }]}
          >
            <Text style={styles.gateBtnPrimaryText}>Send Answer</Text>
          </TouchableOpacity>
        </View>
      ) : null}

      {/* Queued follow-ups */}
      {threadQueue.length > 0 ? (
        <View style={[styles.queueBox, { backgroundColor: theme.bgSurface, borderColor: theme.borderSubtle }]}>
          <Text style={[styles.queueLabel, { color: theme.textDim }]}>
            Queued ({threadQueue.length})
          </Text>
          {threadQueue.map((q) => (
            <View key={q.id} style={styles.queueRow}>
              <Text style={[styles.queuePrompt, { color: theme.textMain }]} numberOfLines={2}>
                {q.prompt}
              </Text>
              <Text style={[styles.queueTime, { color: theme.textDim }]}>{relTime(q.queued_at_ms)}</Text>
              <TouchableOpacity onPress={() => void cancelQueuedItem(q.id)} style={{ padding: 4 }}>
                <X size={14} color={theme.textMuted} />
              </TouchableOpacity>
            </View>
          ))}
        </View>
      ) : null}
    </ScrollView>
  );
}

const styles = StyleSheet.create({
  scroll: {
    flex: 1,
  },
  content: {
    paddingHorizontal: 16,
    paddingTop: 4,
    paddingBottom: 24,
    gap: 14,
  },
  worktreePill: {
    flexDirection: 'row',
    alignItems: 'center',
    alignSelf: 'flex-start',
    gap: 6,
    borderWidth: 1,
    borderRadius: 999,
    paddingHorizontal: 10,
    paddingVertical: 5,
  },
  worktreeText: {
    fontSize: 12,
    fontWeight: '600',
  },
  runGroup: {
    gap: 12,
  },
  userRow: {
    alignItems: 'flex-end',
  },
  userBubble: {
    maxWidth: '84%',
    borderRadius: 20,
    paddingHorizontal: 15,
    paddingVertical: 11,
  },
  userText: {
    fontSize: 15,
    lineHeight: 21,
  },
  assistantWrap: {
    gap: 8,
  },
  traceCard: {
    borderWidth: 1,
    borderRadius: 14,
    paddingHorizontal: 12,
    paddingVertical: 9,
    gap: 8,
  },
  traceHeader: {
    flexDirection: 'row',
    alignItems: 'center',
    gap: 8,
  },
  traceTitle: {
    flex: 1,
    fontSize: 12.5,
    fontWeight: '600',
  },
  traceList: {
    gap: 8,
    paddingTop: 2,
  },
  toolRow: {
    gap: 3,
  },
  toolHead: {
    flexDirection: 'row',
    alignItems: 'center',
    gap: 7,
  },
  toolName: {
    flex: 1,
    fontSize: 12.5,
    fontWeight: '500',
  },
  toolPreview: {
    fontSize: 11.5,
    marginLeft: 20,
    fontFamily: 'monospace',
  },
  reasoningText: {
    fontSize: 13,
    lineHeight: 19,
  },
  noticeCard: {
    borderWidth: 1,
    borderRadius: 12,
    padding: 10,
    gap: 3,
  },
  noticeTitle: {
    fontSize: 12.5,
    fontWeight: '700',
  },
  noticeDetail: {
    fontSize: 13,
    lineHeight: 18,
  },
  msgActionBtn: {
    flexDirection: 'row',
    alignItems: 'center',
    alignSelf: 'flex-start',
    gap: 5,
    paddingVertical: 3,
    paddingHorizontal: 2,
  },
  msgActionText: {
    fontSize: 12,
    fontWeight: '600',
  },
  errorCard: {
    flexDirection: 'row',
    alignItems: 'center',
    gap: 8,
    borderWidth: 1,
    borderRadius: 12,
    padding: 11,
  },
  errorText: {
    flex: 1,
    fontSize: 13,
    lineHeight: 18,
  },
  liveWrap: {
    gap: 10,
  },
  thinkingRow: {
    flexDirection: 'row',
    alignItems: 'center',
    gap: 8,
    paddingVertical: 4,
  },
  thinkingLabel: {
    fontSize: 13,
    fontWeight: '500',
  },
  gateCard: {
    borderWidth: 1,
    borderRadius: 18,
    padding: 14,
    gap: 10,
  },
  gateHead: {
    flexDirection: 'row',
    alignItems: 'center',
    gap: 8,
  },
  gateTitle: {
    flex: 1,
    fontSize: 15,
    fontWeight: '700',
  },
  gateBody: {
    fontSize: 13.5,
    lineHeight: 19,
  },
  gateResource: {
    fontSize: 12,
    fontFamily: 'monospace',
  },
  previewBox: {
    borderWidth: 1,
    borderRadius: 10,
    padding: 10,
  },
  previewCode: {
    fontSize: 11.5,
    fontFamily: 'monospace',
  },
  gateActions: {
    flexDirection: 'row',
    gap: 10,
    marginTop: 2,
  },
  gateBtnSecondary: {
    flex: 1,
    borderWidth: 1,
    borderRadius: 999,
    paddingVertical: 11,
    alignItems: 'center',
  },
  gateBtnSecondaryText: {
    fontSize: 14,
    fontWeight: '700',
  },
  gateBtnPrimary: {
    flex: 1.4,
    borderRadius: 999,
    paddingVertical: 11,
    alignItems: 'center',
  },
  gateBtnPrimaryText: {
    color: '#FFFFFF',
    fontSize: 14,
    fontWeight: '700',
  },
  planTaskRow: {
    flexDirection: 'row',
    gap: 7,
  },
  planIndex: {
    fontSize: 13,
    fontWeight: '700',
  },
  planTaskText: {
    flex: 1,
    fontSize: 13.5,
    lineHeight: 19,
  },
  qOptionsWrap: {
    flexDirection: 'row',
    flexWrap: 'wrap',
    gap: 7,
  },
  qOptChip: {
    borderWidth: 1,
    borderRadius: 999,
    paddingHorizontal: 12,
    paddingVertical: 7,
  },
  qOptText: {
    fontSize: 13,
    fontWeight: '600',
  },
  qInput: {
    borderWidth: 1,
    borderRadius: 12,
    paddingHorizontal: 12,
    paddingVertical: 10,
    fontSize: 14,
  },
  queueBox: {
    borderWidth: 1,
    borderRadius: 14,
    padding: 12,
    gap: 8,
  },
  queueLabel: {
    fontSize: 11.5,
    fontWeight: '700',
    textTransform: 'uppercase',
    letterSpacing: 0.5,
  },
  queueRow: {
    flexDirection: 'row',
    alignItems: 'center',
    gap: 8,
  },
  queuePrompt: {
    flex: 1,
    fontSize: 13.5,
  },
  queueTime: {
    fontSize: 11.5,
  },
});
