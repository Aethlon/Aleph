import React, { useState } from 'react';
import {
  ActivityIndicator,
  KeyboardAvoidingView,
  Platform,
  ScrollView,
  StyleSheet,
  Text,
  TextInput,
  TouchableOpacity,
  View,
} from 'react-native';
import { useSafeAreaInsets } from 'react-native-safe-area-context';
import {
  Eye,
  EyeSlash,
  Key,
  Link as LinkIcon,
  WarningCircle,
} from 'phosphor-react-native';
import { HaruWordmark } from '../components/HaruWordmark';
import { formatLinkCode } from '../lib/alephConfig';
import { useAlephStore } from '../store/useAlephStore';
import type { HaruTheme } from '../theme/tokens';

const TEST_ACCOUNTS = [
  { label: 'Test account', email: 'test@aleph.dev', password: 'AlephTest123!' },
  { label: 'Demo account', email: 'demo@aleph.dev', password: 'AlephDemo123!' },
];

export function AuthScreen({ theme }: { theme: HaruTheme }) {
  const insets = useSafeAreaInsets();
  const signIn = useAlephStore((s) => s.signIn);
  const signUp = useAlephStore((s) => s.signUp);
  const authBusy = useAlephStore((s) => s.authBusy);
  const authError = useAlephStore((s) => s.authError);
  const clearAuthError = useAlephStore((s) => s.clearAuthError);
  const pendingLinkCode = useAlephStore((s) => s.pendingLinkCode);
  const setPendingLinkCode = useAlephStore((s) => s.setPendingLinkCode);

  const [mode, setMode] = useState<'signin' | 'signup'>('signin');
  const [email, setEmail] = useState('');
  const [password, setPassword] = useState('');
  const [showPassword, setShowPassword] = useState(false);
  const [localError, setLocalError] = useState<string | null>(null);
  const [notice, setNotice] = useState<string | null>(null);

  const isSignUp = mode === 'signup';
  const errorText = localError || authError;

  const resetMessages = () => {
    setLocalError(null);
    setNotice(null);
    clearAuthError();
  };

  const switchMode = () => {
    setMode((m) => (m === 'signin' ? 'signup' : 'signin'));
    resetMessages();
  };

  const fillAccount = (account: (typeof TEST_ACCOUNTS)[number]) => {
    setMode('signin');
    setEmail(account.email);
    setPassword(account.password);
    setShowPassword(false);
    resetMessages();
  };

  const submit = async () => {
    if (authBusy) return;
    const cleanEmail = email.trim();
    resetMessages();

    if (!cleanEmail || !/^\S+@\S+\.\S+$/.test(cleanEmail)) {
      setLocalError('Enter a valid email address.');
      return;
    }
    if (!password) {
      setLocalError('Enter your password.');
      return;
    }
    if (isSignUp && password.length < 6) {
      setLocalError('Password must be at least 6 characters.');
      return;
    }

    if (isSignUp) {
      const result = await signUp(cleanEmail, password);
      if (!result.ok) {
        setLocalError(result.error);
        return;
      }
      if (result.notice) {
        setNotice(result.notice);
        setMode('signin');
        setPassword('');
      }
      return;
    }

    const result = await signIn(cleanEmail, password);
    if (!result.ok) {
      setLocalError(result.error);
    }
  };

  return (
    <KeyboardAvoidingView
      style={[styles.flex, { backgroundColor: theme.bgDeep }]}
      behavior={Platform.OS === 'ios' ? 'padding' : undefined}
    >
      <ScrollView
        contentContainerStyle={[
          styles.scroll,
          {
            paddingTop: Math.max(24, insets.top + 18),
            paddingBottom: Math.max(28, insets.bottom + 24),
          },
        ]}
        keyboardShouldPersistTaps="handled"
        showsVerticalScrollIndicator={false}
      >
        <View style={styles.hero}>
          <HaruWordmark theme={theme} size={34} subtitle="Remote" />
          <Text style={[styles.title, { color: theme.textMain }]}>
            {isSignUp ? 'Create your Aleph account' : 'Sign in to Aleph'}
          </Text>
          <Text style={[styles.subtitle, { color: theme.textDim }]}>
            {isSignUp
              ? 'Use your Aleph account to link desktops and open remote sessions.'
              : 'Access your linked devices and remote sessions from this phone.'}
          </Text>
        </View>

        {pendingLinkCode ? (
          <View
            style={[
              styles.linkBanner,
              { backgroundColor: theme.accentSoft, borderColor: theme.accentBorder },
            ]}
          >
            <LinkIcon size={18} color={theme.accent} weight="bold" />
            <View style={{ flex: 1 }}>
              <Text style={[styles.linkBannerTitle, { color: theme.textMain }]}>
                Linking code {formatLinkCode(pendingLinkCode)}
              </Text>
              <Text style={[styles.linkBannerSub, { color: theme.textMuted }]}>
                Sign in to review and approve this desktop.
              </Text>
            </View>
            <TouchableOpacity
              onPress={() => setPendingLinkCode(null)}
              hitSlop={10}
              accessibilityLabel="Dismiss pending linking code"
            >
              <Text style={[styles.dismissText, { color: theme.accent }]}>Dismiss</Text>
            </TouchableOpacity>
          </View>
        ) : null}

        <View
          style={[
            styles.card,
            { backgroundColor: theme.bgSurface, borderColor: theme.borderSubtle },
          ]}
        >
          <Text style={[styles.fieldLabel, { color: theme.textDim }]}>Email</Text>
          <TextInput
            value={email}
            onChangeText={(value) => {
              setEmail(value);
              resetMessages();
            }}
            placeholder="you@example.com"
            placeholderTextColor={theme.textFaint}
            autoCapitalize="none"
            autoCorrect={false}
            keyboardType="email-address"
            autoComplete="email"
            textContentType="emailAddress"
            editable={!authBusy}
            style={[
              styles.input,
              {
                color: theme.textMain,
                backgroundColor: theme.bgPanel,
                borderColor: theme.borderSubtle,
              },
            ]}
          />

          <Text style={[styles.fieldLabel, { color: theme.textDim }]}>Password</Text>
          <View
            style={[
              styles.passwordRow,
              {
                backgroundColor: theme.bgPanel,
                borderColor: theme.borderSubtle,
              },
            ]}
          >
            <TextInput
              value={password}
              onChangeText={(value) => {
                setPassword(value);
                resetMessages();
              }}
              placeholder={isSignUp ? 'At least 6 characters' : 'Your password'}
              placeholderTextColor={theme.textFaint}
              autoCapitalize="none"
              autoCorrect={false}
              secureTextEntry={!showPassword}
              autoComplete={isSignUp ? 'new-password' : 'current-password'}
              textContentType={isSignUp ? 'newPassword' : 'password'}
              editable={!authBusy}
              onSubmitEditing={() => void submit()}
              returnKeyType="go"
              style={[styles.passwordInput, { color: theme.textMain }]}
            />
            <TouchableOpacity
              onPress={() => setShowPassword((v) => !v)}
              hitSlop={10}
              accessibilityLabel={showPassword ? 'Hide password' : 'Show password'}
            >
              {showPassword ? (
                <EyeSlash size={19} color={theme.textMuted} />
              ) : (
                <Eye size={19} color={theme.textMuted} />
              )}
            </TouchableOpacity>
          </View>

          {errorText ? (
            <View
              style={[
                styles.messageBox,
                { backgroundColor: theme.errorSoft, borderColor: theme.error },
              ]}
            >
              <WarningCircle size={17} color={theme.error} weight="fill" />
              <Text style={[styles.messageText, { color: theme.error }]}>{errorText}</Text>
            </View>
          ) : null}

          {notice ? (
            <View
              style={[
                styles.messageBox,
                { backgroundColor: theme.successSoft, borderColor: theme.success },
              ]}
            >
              <Text style={[styles.messageText, { color: theme.success }]}>{notice}</Text>
            </View>
          ) : null}

          <TouchableOpacity
            onPress={() => void submit()}
            disabled={authBusy}
            style={[
              styles.primaryBtn,
              { backgroundColor: theme.accentFill, opacity: authBusy ? 0.65 : 1 },
            ]}
            accessibilityRole="button"
          >
            {authBusy ? (
              <ActivityIndicator size="small" color="#FFFFFF" />
            ) : (
              <>
                <Key size={17} color="#FFFFFF" weight="bold" />
                <Text style={styles.primaryBtnText}>
                  {isSignUp ? 'Create account' : 'Sign in'}
                </Text>
              </>
            )}
          </TouchableOpacity>

          <TouchableOpacity onPress={switchMode} disabled={authBusy} style={styles.switchBtn}>
            <Text style={[styles.switchText, { color: theme.textDim }]}>
              {isSignUp ? 'Already have an account? ' : "Don't have an account? "}
              <Text style={{ color: theme.accent, fontWeight: '700' }}>
                {isSignUp ? 'Sign in' : 'Create one'}
              </Text>
            </Text>
          </TouchableOpacity>
        </View>

        <View
          style={[
            styles.helperCard,
            { backgroundColor: theme.bgSurface, borderColor: theme.borderSubtle },
          ]}
        >
          <Text style={[styles.helperTitle, { color: theme.textDim }]}>Test accounts</Text>
          <Text style={[styles.helperSub, { color: theme.textMuted }]}>
            Tap to fill demo credentials from the Aleph dashboard.
          </Text>
          <View style={styles.helperRow}>
            {TEST_ACCOUNTS.map((account) => (
              <TouchableOpacity
                key={account.email}
                onPress={() => fillAccount(account)}
                disabled={authBusy}
                style={[
                  styles.helperChip,
                  { backgroundColor: theme.bgPanel, borderColor: theme.borderSubtle },
                ]}
              >
                <Text style={[styles.helperChipText, { color: theme.textMain }]}>
                  {account.label}
                </Text>
                <Text style={[styles.helperChipSub, { color: theme.textDim }]} numberOfLines={1}>
                  {account.email}
                </Text>
              </TouchableOpacity>
            ))}
          </View>
        </View>
      </ScrollView>
    </KeyboardAvoidingView>
  );
}

const styles = StyleSheet.create({
  flex: { flex: 1 },
  scroll: {
    flexGrow: 1,
    justifyContent: 'center',
    paddingHorizontal: 20,
    gap: 16,
  },
  hero: {
    alignItems: 'center',
    gap: 8,
    paddingHorizontal: 10,
    marginBottom: 4,
  },
  title: {
    fontSize: 25,
    fontWeight: '700',
    letterSpacing: -0.4,
    textAlign: 'center',
    marginTop: 8,
  },
  subtitle: {
    fontSize: 14.5,
    lineHeight: 20,
    textAlign: 'center',
    maxWidth: 320,
  },
  linkBanner: {
    flexDirection: 'row',
    alignItems: 'center',
    gap: 10,
    borderWidth: 1,
    borderRadius: 16,
    paddingHorizontal: 13,
    paddingVertical: 11,
  },
  linkBannerTitle: {
    fontSize: 14,
    fontWeight: '700',
  },
  linkBannerSub: {
    fontSize: 12,
    marginTop: 1,
  },
  dismissText: {
    fontSize: 12,
    fontWeight: '700',
  },
  card: {
    borderWidth: 1,
    borderRadius: 22,
    padding: 16,
    gap: 9,
  },
  fieldLabel: {
    fontSize: 11.5,
    fontWeight: '700',
    textTransform: 'uppercase',
    letterSpacing: 0.55,
    marginTop: 2,
  },
  input: {
    borderWidth: 1,
    borderRadius: 13,
    paddingHorizontal: 13,
    paddingVertical: 12,
    fontSize: 15,
  },
  passwordRow: {
    flexDirection: 'row',
    alignItems: 'center',
    borderWidth: 1,
    borderRadius: 13,
    paddingHorizontal: 13,
  },
  passwordInput: {
    flex: 1,
    paddingVertical: 12,
    fontSize: 15,
  },
  messageBox: {
    flexDirection: 'row',
    alignItems: 'flex-start',
    gap: 8,
    borderWidth: 1,
    borderRadius: 12,
    paddingHorizontal: 11,
    paddingVertical: 10,
    marginTop: 2,
  },
  messageText: {
    flex: 1,
    fontSize: 13,
    lineHeight: 18,
    fontWeight: '600',
  },
  primaryBtn: {
    flexDirection: 'row',
    alignItems: 'center',
    justifyContent: 'center',
    gap: 8,
    borderRadius: 999,
    paddingVertical: 14,
    marginTop: 6,
  },
  primaryBtnText: {
    color: '#FFFFFF',
    fontSize: 15.5,
    fontWeight: '700',
  },
  switchBtn: {
    alignItems: 'center',
    paddingVertical: 4,
  },
  switchText: {
    fontSize: 13,
  },
  helperCard: {
    borderWidth: 1,
    borderRadius: 18,
    padding: 13,
    gap: 6,
  },
  helperTitle: {
    fontSize: 11.5,
    fontWeight: '700',
    textTransform: 'uppercase',
    letterSpacing: 0.55,
  },
  helperSub: {
    fontSize: 12.5,
    lineHeight: 17,
  },
  helperRow: {
    flexDirection: 'row',
    gap: 8,
    marginTop: 4,
  },
  helperChip: {
    flex: 1,
    borderWidth: 1,
    borderRadius: 13,
    paddingHorizontal: 10,
    paddingVertical: 9,
  },
  helperChipText: {
    fontSize: 12.5,
    fontWeight: '700',
  },
  helperChipSub: {
    fontSize: 11,
    marginTop: 2,
  },
});
