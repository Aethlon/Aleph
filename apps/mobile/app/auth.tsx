import React from 'react';
import { AuthScreen } from '../src/screens/AuthScreen';
import { useAppStore } from '../src/store/useAppStore';
import { useThemePreference } from '../src/theme/tokens';

export default function AuthRoute() {
  const themeMode = useAppStore((s) => s.themeMode);
  const theme = useThemePreference(themeMode);
  return <AuthScreen theme={theme} />;
}
