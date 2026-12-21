import { useColorScheme } from 'react-native';

export type ThemeMode = 'dark' | 'light' | 'system';

export interface HaruTheme {
  mode: 'dark' | 'light';
  bgDeep: string;
  bgBase: string;
  bgSurface: string;
  bgPanel: string;
  bgElevated: string;
  bgGlass: string;
  bgUserBubble: string;
  textMain: string;
  textMuted: string;
  textDim: string;
  textFaint: string;
  accent: string;
  accentFill: string;
  accentFg: string;
  accentSoft: string;
  accentBorder: string;
  borderSubtle: string;
  borderStrong: string;
  overlayHover: string;
  overlayActive: string;
  success: string;
  successSoft: string;
  warning: string;
  warningSoft: string;
  error: string;
  errorSoft: string;
  info: string;
  infoSoft: string;
  tiles: {
    projects: string;
    devices: string;
    scheduled: string;
    artifacts: string;
    supervisor: string;
    plugins: string;
    memory: string;
    settings: string;
  };
}

export const DARK_THEME: HaruTheme = {
  mode: 'dark',
  bgDeep: '#0B0C0E',
  bgBase: '#111215',
  bgSurface: '#17181C',
  bgPanel: '#1D1E24',
  bgElevated: '#24262D',
  bgGlass: 'rgba(23, 24, 28, 0.88)',
  bgUserBubble: 'rgba(255, 255, 255, 0.08)',
  textMain: '#F4F4F6',
  textMuted: '#A8AAB3',
  textDim: '#767982',
  textFaint: '#52555E',
  accent: '#7C93FF',
  accentFill: '#3D5AF1',
  accentFg: '#FFFFFF',
  accentSoft: 'rgba(124, 147, 255, 0.13)',
  accentBorder: 'rgba(124, 147, 255, 0.34)',
  borderSubtle: 'rgba(255, 255, 255, 0.065)',
  borderStrong: 'rgba(255, 255, 255, 0.13)',
  overlayHover: 'rgba(255, 255, 255, 0.05)',
  overlayActive: 'rgba(255, 255, 255, 0.09)',
  success: '#63C79B',
  successSoft: 'rgba(99, 199, 155, 0.14)',
  warning: '#E5B45B',
  warningSoft: 'rgba(229, 180, 91, 0.14)',
  error: '#F87171',
  errorSoft: 'rgba(248, 113, 113, 0.14)',
  info: '#60A5FA',
  infoSoft: 'rgba(96, 165, 250, 0.14)',
  tiles: {
    projects: '#38BDF8',
    devices: '#34D399',
    scheduled: '#60A5FA',
    artifacts: '#A78BFA',
    supervisor: '#FB7185',
    plugins: '#2DD4BF',
    memory: '#FBBF24',
    settings: '#94A3B8',
  },
};

export const LIGHT_THEME: HaruTheme = {
  mode: 'light',
  bgDeep: '#F5F4F0',
  bgBase: '#FAF9F6',
  bgSurface: '#FFFFFF',
  bgPanel: '#EFEDE7',
  bgElevated: '#FFFFFF',
  bgGlass: 'rgba(250, 249, 246, 0.90)',
  bgUserBubble: 'rgba(22, 22, 24, 0.065)',
  textMain: '#161618',
  textMuted: '#4A4B52',
  textDim: '#71727A',
  textFaint: '#9A9BA3',
  accent: '#2B46C8',
  accentFill: '#2B46C8',
  accentFg: '#FFFFFF',
  accentSoft: 'rgba(43, 70, 200, 0.09)',
  accentBorder: 'rgba(43, 70, 200, 0.28)',
  borderSubtle: 'rgba(22, 22, 24, 0.075)',
  borderStrong: 'rgba(22, 22, 24, 0.14)',
  overlayHover: 'rgba(22, 22, 24, 0.045)',
  overlayActive: 'rgba(22, 22, 24, 0.085)',
  success: '#2F6B4F',
  successSoft: 'rgba(47, 107, 79, 0.10)',
  warning: '#9A6300',
  warningSoft: 'rgba(154, 99, 0, 0.10)',
  error: '#B42318',
  errorSoft: 'rgba(180, 35, 24, 0.10)',
  info: '#1D4ED8',
  infoSoft: 'rgba(29, 78, 216, 0.10)',
  tiles: {
    projects: '#0284C7',
    devices: '#059669',
    scheduled: '#2563EB',
    artifacts: '#7C3AED',
    supervisor: '#E11D48',
    plugins: '#0D9488',
    memory: '#D97706',
    settings: '#475569',
  },
};

export function resolveTheme(pref: ThemeMode, systemScheme: 'light' | 'dark' | null | undefined): HaruTheme {
  const effective = pref === 'system' ? (systemScheme === 'light' ? 'light' : 'dark') : pref;
  return effective === 'light' ? LIGHT_THEME : DARK_THEME;
}

export function useThemePreference(pref: ThemeMode): HaruTheme {
  const sys = useColorScheme();
  return resolveTheme(pref, sys);
}
