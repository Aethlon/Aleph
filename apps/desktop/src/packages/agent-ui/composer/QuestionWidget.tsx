import { useState } from 'react';
import { motion, AnimatePresence } from 'framer-motion';
import { PhosphorIcon } from '../../../components/PhosphorIcon';
import {
  CheckIcon as Tick01Icon,
} from '@phosphor-icons/react';
import { useStore } from '../../../store';
import { useAgentRunStore } from '../../../store/agentRunStore';
import { FONTS } from '../../../components/agentic/constants';
import { ToolApprovalQueue } from '../approval/ToolApproval';

export default function QuestionWidget() {
  const pendingQuestion = useStore((s) => s.pendingQuestion);
  const setPendingQuestion = useStore((s) => s.setPendingQuestion);
  const approvalCount = useAgentRunStore((s) => s.approvals.length);
  const [customAnswer, setCustomAnswer] = useState('');

  const handleSelect = (answerText: string) => {
    if (!answerText.trim()) return;
    pendingQuestion?.resolve(answerText);
    setPendingQuestion(null);
    setCustomAnswer('');
  };

  const handleCustomSubmit = (e: React.FormEvent) => {
    e.preventDefault();
    if (customAnswer.trim()) handleSelect(customAnswer.trim());
  };

  const handleKeyDown = (e: React.KeyboardEvent) => {
    const options = pendingQuestion?.options;
    if (!options) return;
    const num = parseInt(e.key, 10);
    if (num >= 1 && num <= options.length) handleSelect(options[num - 1]);
    if (e.key === 'Escape') { setPendingQuestion(null); setCustomAnswer(''); }
  };

  return (
    <>
      {/* Tool approvals: the backend gate blocks the call until one of these is
          answered, so they take precedence over the question prompt. The queue
          is shared with the agentic window - see `ToolApproval.tsx` for why a
          window without it times out its own tool calls. The wrapper is only
          mounted when there is something to show, so the composer stays flat
          at rest. */}
      {approvalCount > 0 && (
        <div style={{ padding: '10px 12px', borderBottom: '1px solid var(--border)' }}>
          <ToolApprovalQueue />
        </div>
      )}

      <AnimatePresence>
      {pendingQuestion && (
        <motion.div
          key="qw"
          initial={{ opacity: 0, height: 0 }}
          animate={{ opacity: 1, height: 'auto' }}
          exit={{ opacity: 0, height: 0 }}
          transition={{ duration: 0.2, ease: [0.16, 1, 0.3, 1] }}
          onKeyDown={handleKeyDown}
          style={{ overflow: 'hidden' }}
        >
          <div style={{
            padding: '12px 14px',
            borderBottom: '1px solid var(--border)',
            display: 'flex',
            flexDirection: 'column',
            gap: 10,
          }}>
            {/* Label + question */}
            <div style={{ display: 'flex', flexDirection: 'column', gap: 3 }}>
              <span style={{
                fontSize: 'var(--font-3xs)',
                fontFamily: FONTS.mono,
                color: 'var(--accent-purple)',
                textTransform: 'uppercase',
                letterSpacing: '0.1em',
                opacity: 0.6,
              }}>
                haru needs clarification
              </span>
              <span style={{
                fontSize: 'var(--font-md)',
                fontFamily: FONTS.sans,
                fontWeight: 400,
                color: 'var(--text-main)',
                lineHeight: 1.55,
              }}>
                {pendingQuestion.question}
              </span>
            </div>

            {/* Numbered options — flat, no borders */}
            {pendingQuestion.options && pendingQuestion.options.length > 0 && (
              <div style={{ display: 'flex', flexDirection: 'column', gap: 2 }}>
                {pendingQuestion.options.map((opt, idx) => (
                  <motion.button
                    key={idx}
                    type="button"
                    onClick={() => handleSelect(opt)}
                    whileHover={{ x: 3 }}
                    transition={{ duration: 0.1 }}
                    style={{
                      display: 'flex',
                      alignItems: 'center',
                      gap: 10,
                      width: '100%',
                      padding: '7px 10px',
                      borderRadius: 'var(--radius-input)',
                      background: 'var(--overlay-hover)',
                      border: 'none',
                      color: 'var(--text-muted)',
                      fontFamily: FONTS.sans,
                      fontSize: 'var(--font-sm)',
                      fontWeight: 300,
                      textAlign: 'left',
                      cursor: 'pointer',
                      transition: 'background 0.1s, color 0.1s',
                    }}
                    onMouseEnter={(e) => {
                      e.currentTarget.style.background = 'var(--overlay-active)';
                      e.currentTarget.style.color = 'var(--text-main)';
                    }}
                    onMouseLeave={(e) => {
                      e.currentTarget.style.background = 'var(--overlay-hover)';
                      e.currentTarget.style.color = 'var(--text-muted)';
                    }}
                  >
                    <span style={{
                      flexShrink: 0,
                      width: 18, height: 18,
                      borderRadius: 'var(--radius-sm)',
                      background: 'var(--overlay-active)',
                      fontSize: 'var(--font-3xs)',
                      fontFamily: FONTS.mono,
                      color: 'var(--text-dim)',
                      display: 'flex', alignItems: 'center', justifyContent: 'center',
                      fontWeight: 600,
                    }}>
                      {idx + 1}
                    </span>
                    <span style={{ overflow: 'hidden', textOverflow: 'ellipsis', whiteSpace: 'nowrap', flex: 1 }}>
                      {opt}
                    </span>
                  </motion.button>
                ))}
              </div>
            )}

            {/* Suggestion pills */}
            {pendingQuestion.suggestions && pendingQuestion.suggestions.length > 0 && (
              <div style={{ display: 'flex', flexWrap: 'wrap', gap: 5 }}>
                {pendingQuestion.suggestions.map((sug, i) => (
                  <button
                    key={i}
                    type="button"
                    onClick={() => handleSelect(sug)}
                    style={{
                      padding: '4px 12px',
                      borderRadius: 'var(--radius-container)',
                      background: 'var(--accent-soft)',
                      border: 'none',
                      color: 'var(--accent-purple)',
                      fontFamily: FONTS.sans,
                      fontSize: 'var(--font-xs)',
                      fontWeight: 300,
                      cursor: 'pointer',
                      opacity: 0.85,
                      transition: 'background 0.1s, opacity 0.1s',
                    }}
                    onMouseEnter={(e) => {
                      e.currentTarget.style.background = 'var(--overlay-active)';
                      e.currentTarget.style.opacity = '1';
                    }}
                    onMouseLeave={(e) => {
                      e.currentTarget.style.background = 'var(--accent-soft)';
                      e.currentTarget.style.opacity = '0.85';
                    }}
                  >
                    {sug}
                  </button>
                ))}
              </div>
            )}

            {/* Custom answer — borderless input */}
            <form onSubmit={handleCustomSubmit} style={{ display: 'flex', gap: 6 }}>
              <input
                type="text"
                value={customAnswer}
                onChange={(e) => setCustomAnswer(e.target.value)}
                placeholder="Or type a custom answer…"
                autoFocus
                style={{
                  flex: 1,
                  padding: '7px 11px',
                  borderRadius: 'var(--radius-input)',
                  background: 'var(--overlay-hover)',
                  border: 'none',
                  color: 'var(--text-main)',
                  fontSize: 'var(--font-sm)',
                  fontFamily: FONTS.sans,
                  fontWeight: 300,
                }}
              />
              <button
                type="submit"
                disabled={!customAnswer.trim()}
                style={{
                  width: 32, height: 32,
                  borderRadius: 'var(--radius-input)',
                  border: 'none',
                  background: customAnswer.trim() ? 'var(--accent-purple)' : 'var(--overlay-hover)',
                  color: customAnswer.trim() ? 'var(--accent-fg)' : 'var(--text-faint)',
                  cursor: customAnswer.trim() ? 'pointer' : 'not-allowed',
                  display: 'flex', alignItems: 'center', justifyContent: 'center',
                  flexShrink: 0,
                  transition: 'all 0.15s',
                  boxShadow: customAnswer.trim() ? 'var(--accent-glow)' : 'none',
                }}
              >
                <PhosphorIcon icon={Tick01Icon} size={14} strokeWidth={2.5} color="currentColor" />
              </button>
            </form>
          </div>
        </motion.div>
      )}
      </AnimatePresence>
    </>
  );
}
