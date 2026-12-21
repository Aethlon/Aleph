/**
 * Structured interview engine for requirements gathering.
 * The agent asks a sequence of questions to build a complete project brief.
 * Answers are persisted as knowledge facts.
 */
import { storeRequirement, getAllRequirements } from './knowledge-store';

export interface InterviewQuestion {
  id: string;
  category: string;
  question: string;
  options?: string[];
  placeholder?: string;
  required: boolean;
  dependsOn?: string[]; // Other question IDs that must be answered first
}

export interface InterviewState {
  questions: InterviewQuestion[];
  currentIndex: number;
  answered: Map<string, string>;
  isComplete: boolean;
}

const PROJECT_QUESTIONS: InterviewQuestion[] = [
  {
    id: 'purpose',
    category: 'overview',
    question: 'What is the primary purpose of this website?',
    options: ['Portfolio', 'E-commerce', 'Blog', 'SaaS Dashboard', 'Landing Page', 'Documentation', 'Other'],
    required: true,
  },
  {
    id: 'audience',
    category: 'overview',
    question: 'Who is the target audience?',
    options: ['General consumers', 'Enterprise/B2B', 'Developers', 'Internal team', 'Mixed'],
    required: true,
  },
  {
    id: 'design_system',
    category: 'frontend',
    question: 'What design system or UI framework would you like to use?',
    options: ['shadcn/ui (Radix + Tailwind)', 'Material UI', 'Tailwind CSS only', 'Bootstrap', 'Ant Design', 'Chakra UI', 'Custom/None'],
    required: false,
  },
  {
    id: 'backend',
    category: 'backend',
    question: 'Do you need a backend? If so, what type?',
    options: ['No backend needed (static site)', 'Serverless functions', 'Node.js/Express', 'Python/FastAPI', 'Go', 'Other'],
    required: true,
  },
  {
    id: 'database',
    category: 'backend',
    question: 'What database do you need?',
    options: ['None', 'PostgreSQL', 'SQLite', 'MongoDB', 'MySQL', 'PlanetScale/Neon (serverless)', 'Supabase'],
    required: false,
    dependsOn: ['backend'],
  },
  {
    id: 'auth',
    category: 'backend',
    question: 'Do you need authentication?',
    options: ['None', 'Clerk', 'NextAuth/Auth.js', 'Firebase Auth', 'Supabase Auth', 'Custom JWT'],
    required: false,
  },
  {
    id: 'deployment',
    category: 'deployment',
    question: 'Where would you like to deploy?',
    options: ['Vercel', 'Netlify', 'Docker', 'Cloudflare Pages', 'Self-hosted', 'Not sure yet'],
    required: false,
  },
  {
    id: 'features',
    category: 'scope',
    question: 'What key pages or features do you need? (comma-separated)',
    placeholder: 'e.g. Home, About, Blog, Contact form, Dashboard, User profiles',
    required: false,
  },
  {
    id: 'timeline',
    category: 'scope',
    question: 'What is the timeline for this project?',
    options: ['ASAP (days)', 'Standard (1-2 weeks)', 'Relaxed (a month)', 'Just exploring'],
    required: false,
  },
  {
    id: 'styling_preference',
    category: 'design',
    question: 'Any specific visual style or color preferences?',
    options: ['Dark theme', 'Light theme', 'Minimal/clean', 'Bold/colorful', 'Glassmorphism', 'No preference'],
    required: false,
  },
];

export async function createInterview(dir: string): Promise<InterviewState> {
  const existingReqs = await getAllRequirements(dir);
  const answered = new Map<string, string>();

  const questions = PROJECT_QUESTIONS.filter((q) => {
    if (q.dependsOn) {
      for (const dep of q.dependsOn) {
        const ans = existingReqs[dep];
        if (!ans || ans === '' || ans === 'None') return false;
      }
    }
    return true;
  });

  let currentIndex = 0;

  for (const q of questions) {
    if (existingReqs[q.id]) {
      answered.set(q.id, existingReqs[q.id]);
    }
  }

  if (answered.size > 0) {
    for (let i = 0; i < questions.length; i++) {
      if (!answered.has(questions[i].id)) {
        currentIndex = i;
        break;
      }
    }
    if (currentIndex >= questions.length) {
      currentIndex = questions.length;
    }
  }

  return { questions, currentIndex, answered, isComplete: currentIndex >= questions.length };
}

export async function answerQuestion(
  dir: string,
  state: InterviewState,
  questionId: string,
  answer: string,
): Promise<InterviewState> {
  state.answered.set(questionId, answer);
  await storeRequirement(dir, questionId, answer, 'user');

  let nextIndex = state.currentIndex + 1;
  while (nextIndex < state.questions.length) {
    const nextQ = state.questions[nextIndex];
    if (nextQ.dependsOn) {
      const depsMet = nextQ.dependsOn.every((dep) => {
        const ans = state.answered.get(dep);
        return ans && ans !== '' && ans !== 'None' && ans !== 'No backend needed (static site)';
      });
      if (!depsMet) {
        nextIndex++;
        continue;
      }
    }
    break;
  }

  return {
    ...state,
    currentIndex: nextIndex,
    isComplete: nextIndex >= state.questions.length,
  };
}

export function getCurrentQuestion(state: InterviewState): InterviewQuestion | null {
  if (state.isComplete || state.currentIndex >= state.questions.length) {
    return null;
  }
  return state.questions[state.currentIndex];
}

export function getProgress(state: InterviewState): { answered: number; total: number; percent: number } {
  const total = state.questions.length;
  const answered = state.answered.size;
  return { answered, total, percent: total > 0 ? Math.round((answered / total) * 100) : 100 };
}

export function generateBrief(state: InterviewState): string {
  const lines: string[] = ['# Project Brief\n'];
  for (const [id, answer] of state.answered) {
    const q = PROJECT_QUESTIONS.find((q) => q.id === id);
    if (q) {
      lines.push(`**${q.question}**: ${answer}`);
    }
  }
  return lines.join('\n');
}
