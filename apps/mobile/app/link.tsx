import { CameraView, useCameraPermissions } from 'expo-camera';
import * as Clipboard from 'expo-clipboard';
import * as Haptics from 'expo-haptics';
import * as ExpoLinking from 'expo-linking';
import { useLocalSearchParams, useRouter } from 'expo-router';
import React, { useCallback, useEffect, useRef, useState } from 'react';
import {
  ActivityIndicator,
  Alert,
  ScrollView,
  StyleSheet,
  Text,
  TextInput,
  TouchableOpacity,
  View,
} from 'react-native';
import { useSafeAreaInsets } from 'react-native-safe-area-context';
import {
  ArrowLeft,
  ArrowSquareOut,
  Camera,
  CheckCircle,
  ClipboardText,
  Desktop,
  QrCode,
  ShieldCheck,
  WarningCircle,
} from 'phosphor-react-native';
import {
  ALEPH_DASHBOARD_URL,
  buildDashboardLinkUrl,
  formatLinkCode,
  isValidLinkCode,
  parseDashboardLinkQr,
  parseLinkCodeInput,
} from '../src/lib/alephConfig';
import type { AlephPendingLink } from '../src/lib/alephApi';
import { useAlephStore } from '../src/store/useAlephStore';
import { useAppStore } from '../src/store/useAppStore';
import { useThemePreference } from '../src/theme/tokens';

type Stage = 'input' | 'confirm' | 'approved' | 'denied';
type BusyAction = 'lookup' | 'approve' | 'deny' | null;

function formatCountdown(seconds: number): string {
  const clamped = Math.max(0, Math.floor(seconds));
  const minutes = Math.floor(clamped / 60);
  const rest = clamped % 60;
  return `${minutes}:${String(rest).padStart(2, '0')}`;
}

export default function LinkDeviceScreen() {
  const router = useRouter();
  const params = useLocalSearchParams<{ code?: string; scan?: string }>();
  const insets = useSafeAreaInsets();
  const themeMode = useAppStore((s) => s.themeMode);
  const theme = useThemePreference(themeMode);

  const lookupLink = useAlephStore((s) => s.lookupLink);
  const approveLink = useAlephStore((s) => s.approveLink);
  const denyLink = useAlephStore((s) => s.denyLink);

  const [permission, requestPermission] = useCameraPermissions();
  const [scannerOpen, setScannerOpen] = useState(false);
  const [scannerError, setScannerError] = useState<string | null>(null);
  const [manualCode, setManualCode] = useState('');
  const [stage, setStage] = useState<Stage>('input');
  const [busyAction, setBusyAction] = useState<BusyAction>(null);
  const [pending, setPending] = useState<AlephPendingLink | null>(null);
  const [approvedName, setApprovedName] = useState<string>('');
  const [error, setError] = useState<string | null>(null);
  const [now, setNow] = useState(() => Date.now());

  const scannedLockRef = useRef(false);
  const lastAutoLookupRef = useRef<string | null>(null);

  const routeCode = Array.isArray(params.code) ? params.code[0] : params.code;

  useEffect(() => {
    if (stage !== 'confirm' || !pending) return;
    setNow(Date.now());
    const timer = setInterval(() => setNow(Date.now()), 1000);
    return () => clearInterval(timer);
  }, [stage, pending]);

  const lookupCode = useCallback(
    async (raw: string) => {
      const parsed = parseLinkCodeInput(raw);
      if (!parsed) {
        setError(
          'That is not a valid Aleph linking code. Scan the QR from Aleph Desktop or enter the XXXX-XXXX code.',
        );
        return;
      }
      setError(null);
      setScannerError(null);
      setPending(null);
      setStage('input');
      setBusyAction('lookup');
      const res = await lookupLink(parsed.code);
      if (!res.ok) {
        setError(res.error);
        setBusyAction(null);
        setStage('input');
        return;
      }
      setPending(res.link);
      setManualCode(formatLinkCode(res.link.code || parsed.code));
      setStage('confirm');
      setBusyAction(null);
    },
    [lookupLink],
  );

  const openScanner = useCallback(async () => {
    if (busyAction) return;
    setScannerError(null);
    if (!permission?.granted) {
      const res = await requestPermission();
      if (!res.granted) {
        Alert.alert(
          'Camera permission denied',
          'Allow camera access or enter the linking code below.',
        );
        return;
      }
    }
    scannedLockRef.current = false;
    setScannerOpen(true);
  }, [busyAction, permission?.granted, requestPermission]);

  useEffect(() => {
    if (params.scan === '1') {
      void openScanner();
    }
    // Only react to the initial route param; openScanner changes with permission state.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [params.scan]);

  useEffect(() => {
    if (!routeCode) return;
    const normalized = formatLinkCode(routeCode);
    if (!isValidLinkCode(routeCode)) {
      setError('This linking link does not contain a valid code.');
      return;
    }
    if (lastAutoLookupRef.current === normalized) return;
    lastAutoLookupRef.current = normalized;
    setManualCode(normalized);
    void lookupCode(routeCode);
  }, [routeCode, lookupCode]);

  const handlePaste = async () => {
    try {
      const text = await Clipboard.getStringAsync();
      if (!text.trim()) return;
      setManualCode(text.trim());
      setError(null);
    } catch {
      // ignore clipboard failures
    }
  };

  const submitManual = () => {
    if (!manualCode.trim() || busyAction) return;
    setScannerOpen(false);
    setScannerError(null);
    void lookupCode(manualCode);
  };

  const handleBarcodeScanned = (result: { data: string }) => {
    if (scannedLockRef.current || busyAction) return;
    const parsed = parseDashboardLinkQr(result.data || '');
    if (!parsed) {
      setScannerError(
        `This QR is not an Aleph linking code for ${ALEPH_DASHBOARD_URL}. Open Aleph Desktop → Settings → Remote and scan its linking QR.`,
      );
      void Haptics.notificationAsync(Haptics.NotificationFeedbackType.Error).catch(() => {});
      return;
    }
    scannedLockRef.current = true;
    setScannerOpen(false);
    setScannerError(null);
    void Haptics.impactAsync(Haptics.ImpactFeedbackStyle.Medium).catch(() => {});
    setManualCode(formatLinkCode(parsed.code));
    void lookupCode(parsed.code);
  };

  const handleApprove = async () => {
    if (!pending || busyAction) return;
    setBusyAction('approve');
    setError(null);
    const res = await approveLink(pending.code);
    if (res.ok) {
      setApprovedName(res.device?.name || pending.device_name);
      setStage('approved');
      void Haptics.notificationAsync(Haptics.NotificationFeedbackType.Success).catch(() => {});
    } else {
      setError(res.error);
    }
    setBusyAction(null);
  };

  const handleDeny = async () => {
    if (!pending || busyAction) return;
    setBusyAction('deny');
    setError(null);
    const res = await denyLink(pending.code);
    if (res.ok) {
      setPending(null);
      setStage('denied');
      void Haptics.notificationAsync(Haptics.NotificationFeedbackType.Warning).catch(() => {});
    } else {
      setError(res.error);
    }
    setBusyAction(null);
  };

  const resetToInput = () => {
    setStage('input');
    setPending(null);
    setApprovedName('');
    setError(null);
    setScannerError(null);
    setManualCode('');
    setBusyAction(null);
    lastAutoLookupRef.current = null;
  };

  const openDashboard = async () => {
    const parsed =
      (manualCode.trim() ? parseLinkCodeInput(manualCode) : null) ||
      (pending ? { url: buildDashboardLinkUrl(pending.code) } : null);
    if (!parsed) {
      setError('Enter a valid linking code first.');
      return;
    }
    try {
      await ExpoLinking.openURL(parsed.url);
    } catch {
      setError('Could not open the Aleph dashboard in a browser.');
    }
  };

  const goBack = () => {
    if (router.canGoBack()) router.back();
    else router.replace('/remote-devices');
  };

  const expiresMs = pending ? Date.parse(pending.expires_at) : NaN;
  const remainingSeconds = Number.isFinite(expiresMs)
    ? Math.max(0, Math.floor((expiresMs - now) / 1000))
    : 0;
  const expired = Boolean(pending) && remainingSeconds <= 0;

  return (
    <View
      style={[
        styles.container,
        { backgroundColor: theme.bgDeep, paddingTop: Math.max(10, insets.top + 6) },
      ]}
    >
      <View style={styles.header}>
        <TouchableOpacity
          onPress={goBack}
          style={[
            styles.circleBtn,
            { backgroundColor: theme.bgElevated, borderColor: theme.borderSubtle },
          ]}
          accessibilityLabel="Back to devices"
        >
          <ArrowLeft size={18} color={theme.textMain} />
        </TouchableOpacity>
        <Text style={[styles.headerTitle, { color: theme.textMain }]}>Link a device</Text>
        <TouchableOpacity
          onPress={() => void openDashboard()}
          style={[
            styles.circleBtn,
            { backgroundColor: theme.bgElevated, borderColor: theme.borderSubtle },
          ]}
          accessibilityLabel="Open dashboard link in browser"
        >
          <ArrowSquareOut size={18} color={theme.textMuted} />
        </TouchableOpacity>
      </View>

      <ScrollView
        contentContainerStyle={[
          styles.scroll,
          { paddingBottom: Math.max(28, insets.bottom + 24) },
        ]}
        keyboardShouldPersistTaps="handled"
        showsVerticalScrollIndicator={false}
      >
        {stage === 'input' ? (
          <>
            {scannerOpen ? (
              <View style={[styles.cameraCard, { borderColor: theme.accentBorder }]}>
                <CameraView
                  style={styles.camera}
                  facing="back"
                  barcodeScannerSettings={{ barcodeTypes: ['qr'] }}
                  onBarcodeScanned={handleBarcodeScanned}
                />
                <View style={styles.cameraFrameHint} pointerEvents="none" />
                <TouchableOpacity
                  onPress={() => {
                    setScannerOpen(false);
                    setScannerError(null);
                  }}
                  style={[styles.closeCamBtn, { backgroundColor: 'rgba(0,0,0,0.72)' }]}
                >
                  <Text style={styles.closeCamText}>Cancel scanner</Text>
                </TouchableOpacity>
              </View>
            ) : (
              <TouchableOpacity
                onPress={() => void openScanner()}
                disabled={busyAction === 'lookup'}
                style={[
                  styles.qrHero,
                  { backgroundColor: theme.bgSurface, borderColor: theme.borderSubtle },
                ]}
                accessibilityRole="button"
                accessibilityLabel="Scan desktop linking QR"
              >
                <View style={[styles.qrIconWrap, { backgroundColor: theme.accentSoft }]}>
                  <QrCode size={30} color={theme.accent} weight="bold" />
                </View>
                <View style={{ flex: 1 }}>
                  <Text style={[styles.qrTitle, { color: theme.textMain }]}>
                    Scan desktop linking QR
                  </Text>
                  <Text style={[styles.qrSub, { color: theme.textDim }]}>
                    Open Aleph Desktop → Settings → Remote → Link to Aleph account and show its
                    linking QR.
                  </Text>
                </View>
                <Camera size={20} color={theme.textMuted} />
              </TouchableOpacity>
            )}

            {scannerError ? (
              <View
                style={[
                  styles.banner,
                  { backgroundColor: theme.errorSoft, borderColor: theme.error },
                ]}
              >
                <WarningCircle size={17} color={theme.error} weight="fill" />
                <Text style={[styles.bannerText, { color: theme.error }]}>{scannerError}</Text>
              </View>
            ) : null}

            {busyAction === 'lookup' ? (
              <View
                style={[
                  styles.loadingRow,
                  { backgroundColor: theme.bgSurface, borderColor: theme.borderSubtle },
                ]}
              >
                <ActivityIndicator size="small" color={theme.accent} />
                <Text style={[styles.loadingRowText, { color: theme.textMuted }]}>
                  Looking up linking code…
                </Text>
              </View>
            ) : null}

            <View
              style={[
                styles.card,
                { backgroundColor: theme.bgSurface, borderColor: theme.borderSubtle },
              ]}
            >
              <View style={styles.cardHead}>
                <Text style={[styles.cardLabel, { color: theme.textDim }]}>Linking code</Text>
                <TouchableOpacity onPress={() => void handlePaste()} style={styles.pastePill}>
                  <ClipboardText size={14} color={theme.accent} />
                  <Text style={[styles.pasteText, { color: theme.accent }]}>Paste</Text>
                </TouchableOpacity>
              </View>
              <TextInput
                value={manualCode}
                onChangeText={(value) => {
                  setManualCode(value);
                  setError(null);
                }}
                placeholder="XXXX-XXXX or paste dashboard link"
                placeholderTextColor={theme.textFaint}
                autoCapitalize="none"
                autoCorrect={false}
                editable={!busyAction}
                onSubmitEditing={submitManual}
                returnKeyType="go"
                style={[
                  styles.input,
                  {
                    color: theme.textMain,
                    backgroundColor: theme.bgPanel,
                    borderColor: theme.borderSubtle,
                  },
                ]}
              />
              <TouchableOpacity
                onPress={submitManual}
                disabled={!manualCode.trim() || Boolean(busyAction)}
                style={[
                  styles.primaryBtn,
                  {
                    backgroundColor: theme.accentFill,
                    opacity: !manualCode.trim() || busyAction ? 0.5 : 1,
                  },
                ]}
              >
                {busyAction === 'lookup' ? (
                  <ActivityIndicator size="small" color="#FFFFFF" />
                ) : (
                  <Text style={styles.primaryBtnText}>Continue</Text>
                )}
              </TouchableOpacity>
              <TouchableOpacity
                onPress={() => void openDashboard()}
                style={styles.dashboardLinkBtn}
              >
                <ArrowSquareOut size={14} color={theme.textMuted} />
                <Text style={[styles.dashboardLinkText, { color: theme.textMuted }]}>
                  Open dashboard link in browser
                </Text>
              </TouchableOpacity>
            </View>

            {error ? (
              <View
                style={[
                  styles.banner,
                  { backgroundColor: theme.errorSoft, borderColor: theme.error },
                ]}
              >
                <WarningCircle size={17} color={theme.error} weight="fill" />
                <Text style={[styles.bannerText, { color: theme.error }]}>{error}</Text>
              </View>
            ) : null}

            <View
              style={[
                styles.infoCard,
                { backgroundColor: theme.bgSurface, borderColor: theme.borderSubtle },
              ]}
            >
              <ShieldCheck size={17} color={theme.textMuted} />
              <Text style={[styles.infoText, { color: theme.textDim }]}>
                Only linking QR codes on {ALEPH_DASHBOARD_URL} are accepted. Codes are one-time and
                expire after 10 minutes.
              </Text>
            </View>
          </>
        ) : null}

        {stage === 'confirm' && pending ? (
          <>
            <View
              style={[
                styles.card,
                { backgroundColor: theme.bgSurface, borderColor: theme.borderSubtle },
              ]}
            >
              <Text style={[styles.cardLabel, { color: theme.textDim }]}>Device request</Text>
              <View style={styles.pendingHead}>
                <View style={[styles.pendingIcon, { backgroundColor: theme.accentSoft }]}>
                  <Desktop size={23} color={theme.accent} weight="fill" />
                </View>
                <View style={{ flex: 1 }}>
                  <Text style={[styles.pendingName, { color: theme.textMain }]} numberOfLines={1}>
                    {pending.device_name}
                  </Text>
                  <Text style={[styles.pendingSub, { color: theme.textDim }]} numberOfLines={1}>
                    {[pending.os, pending.arch].filter(Boolean).join(' · ') || 'Unknown platform'}
                    {pending.connector_version ? ` · connector ${pending.connector_version}` : ''}
                  </Text>
                </View>
                <View style={[styles.codeBadge, { backgroundColor: theme.bgPanel }]}>
                  <Text style={[styles.codeBadgeText, { color: theme.textMain }]}>
                    {pending.code}
                  </Text>
                </View>
              </View>

              <View style={styles.detailRows}>
                <View style={styles.detailRow}>
                  <Text style={[styles.detailKey, { color: theme.textDim }]}>Device ID</Text>
                  <Text
                    style={[styles.detailValue, styles.mono, { color: theme.textMuted }]}
                    numberOfLines={1}
                  >
                    {pending.device_id}
                  </Text>
                </View>
                <View style={styles.detailRow}>
                  <Text style={[styles.detailKey, { color: theme.textDim }]}>Expires in</Text>
                  <Text
                    style={[
                      styles.detailValue,
                      { color: expired ? theme.error : theme.textMain, fontWeight: '700' },
                    ]}
                  >
                    {expired ? 'Expired' : formatCountdown(remainingSeconds)}
                  </Text>
                </View>
              </View>
            </View>

            {error ? (
              <View
                style={[
                  styles.banner,
                  { backgroundColor: theme.errorSoft, borderColor: theme.error },
                ]}
              >
                <WarningCircle size={17} color={theme.error} weight="fill" />
                <Text style={[styles.bannerText, { color: theme.error }]}>{error}</Text>
              </View>
            ) : null}

            {expired ? (
              <View
                style={[
                  styles.banner,
                  { backgroundColor: theme.warningSoft, borderColor: theme.warning },
                ]}
              >
                <WarningCircle size={17} color={theme.warning} weight="fill" />
                <Text style={[styles.bannerText, { color: theme.warning }]}>
                  This code expired. Create a new linking code in Aleph Desktop and try again.
                </Text>
              </View>
            ) : (
              <View
                style={[
                  styles.infoCard,
                  { backgroundColor: theme.bgSurface, borderColor: theme.borderSubtle },
                ]}
              >
                <ShieldCheck size={17} color={theme.textMuted} />
                <Text style={[styles.infoText, { color: theme.textDim }]}>
                  Approving registers this machine with Aethlon Connect and lets Aleph Desktop
                  finish linking automatically.
                </Text>
              </View>
            )}

            <TouchableOpacity
              onPress={() => void handleApprove()}
              disabled={expired || Boolean(busyAction)}
              style={[
                styles.primaryBtn,
                {
                  backgroundColor: theme.accentFill,
                  opacity: expired || busyAction ? 0.5 : 1,
                },
              ]}
            >
              {busyAction === 'approve' ? (
                <ActivityIndicator size="small" color="#FFFFFF" />
              ) : (
                <>
                  <CheckCircle size={17} color="#FFFFFF" weight="fill" />
                  <Text style={styles.primaryBtnText}>Approve & link</Text>
                </>
              )}
            </TouchableOpacity>

            <TouchableOpacity
              onPress={() => void handleDeny()}
              disabled={Boolean(busyAction)}
              style={[
                styles.secondaryBtn,
                {
                  backgroundColor: theme.bgPanel,
                  borderColor: theme.borderSubtle,
                  opacity: busyAction ? 0.5 : 1,
                },
              ]}
            >
              {busyAction === 'deny' ? (
                <ActivityIndicator size="small" color={theme.textMain} />
              ) : (
                <Text style={[styles.secondaryBtnText, { color: theme.textMain }]}>Deny</Text>
              )}
            </TouchableOpacity>

            <TouchableOpacity
              onPress={() => void openDashboard()}
              style={styles.dashboardLinkBtn}
            >
              <ArrowSquareOut size={14} color={theme.textMuted} />
              <Text style={[styles.dashboardLinkText, { color: theme.textMuted }]}>
                Open dashboard link in browser
              </Text>
            </TouchableOpacity>

            <TouchableOpacity onPress={resetToInput} disabled={Boolean(busyAction)}>
              <Text style={[styles.useDifferentText, { color: theme.textDim }]}>
                Use a different code
              </Text>
            </TouchableOpacity>
          </>
        ) : null}

        {stage === 'approved' ? (
          <View
            style={[
              styles.resultCard,
              { backgroundColor: theme.successSoft, borderColor: theme.success },
            ]}
          >
            <CheckCircle size={34} color={theme.success} weight="fill" />
            <Text style={[styles.resultTitle, { color: theme.textMain }]}>Device linked</Text>
            <Text style={[styles.resultSub, { color: theme.textMuted }]}>
              {approvedName || pending?.device_name || 'This device'} is now linked to your Aleph
              account. Aleph Desktop finishes connecting automatically.
            </Text>
            <TouchableOpacity
              onPress={() => router.replace('/remote-devices')}
              style={[styles.primaryBtn, { backgroundColor: theme.accentFill, alignSelf: 'stretch' }]}
            >
              <Text style={styles.primaryBtnText}>Go to devices</Text>
            </TouchableOpacity>
            <TouchableOpacity onPress={resetToInput}>
              <Text style={[styles.useDifferentText, { color: theme.accent }]}>
                Link another device
              </Text>
            </TouchableOpacity>
          </View>
        ) : null}

        {stage === 'denied' ? (
          <View
            style={[
              styles.resultCard,
              { backgroundColor: theme.bgSurface, borderColor: theme.borderSubtle },
            ]}
          >
            <WarningCircle size={32} color={theme.warning} />
            <Text style={[styles.resultTitle, { color: theme.textMain }]}>
              Link request denied
            </Text>
            <Text style={[styles.resultSub, { color: theme.textMuted }]}>
              The device was not linked. Create a new code in Aleph Desktop whenever you are ready.
            </Text>
            <TouchableOpacity
              onPress={resetToInput}
              style={[styles.primaryBtn, { backgroundColor: theme.accentFill, alignSelf: 'stretch' }]}
            >
              <Text style={styles.primaryBtnText}>Enter another code</Text>
            </TouchableOpacity>
            <TouchableOpacity onPress={() => router.replace('/remote-devices')}>
              <Text style={[styles.useDifferentText, { color: theme.accent }]}>
                Back to devices
              </Text>
            </TouchableOpacity>
          </View>
        ) : null}
      </ScrollView>
    </View>
  );
}

const styles = StyleSheet.create({
  container: { flex: 1 },
  header: {
    flexDirection: 'row',
    alignItems: 'center',
    justifyContent: 'space-between',
    paddingHorizontal: 16,
    paddingBottom: 12,
    gap: 10,
  },
  circleBtn: {
    width: 40,
    height: 40,
    borderRadius: 20,
    borderWidth: 1,
    alignItems: 'center',
    justifyContent: 'center',
  },
  headerTitle: {
    flex: 1,
    fontSize: 18,
    fontWeight: '700',
    textAlign: 'center',
  },
  scroll: {
    paddingHorizontal: 16,
    gap: 12,
  },
  cameraCard: {
    height: 290,
    borderWidth: 1.5,
    borderRadius: 22,
    overflow: 'hidden',
  },
  camera: { flex: 1 },
  cameraFrameHint: {
    position: 'absolute',
    left: '22%',
    right: '22%',
    top: '24%',
    bottom: '24%',
    borderWidth: 2,
    borderColor: 'rgba(255,255,255,0.75)',
    borderRadius: 18,
  },
  closeCamBtn: {
    position: 'absolute',
    bottom: 14,
    alignSelf: 'center',
    borderRadius: 999,
    paddingHorizontal: 18,
    paddingVertical: 9,
  },
  closeCamText: {
    color: '#FFFFFF',
    fontWeight: '700',
  },
  qrHero: {
    flexDirection: 'row',
    alignItems: 'center',
    borderWidth: 1,
    borderRadius: 20,
    padding: 15,
    gap: 13,
  },
  qrIconWrap: {
    width: 52,
    height: 52,
    borderRadius: 16,
    alignItems: 'center',
    justifyContent: 'center',
  },
  qrTitle: {
    fontSize: 15.5,
    fontWeight: '700',
  },
  qrSub: {
    fontSize: 12.5,
    lineHeight: 17,
    marginTop: 3,
  },
  banner: {
    flexDirection: 'row',
    alignItems: 'flex-start',
    gap: 8,
    borderWidth: 1,
    borderRadius: 14,
    paddingHorizontal: 12,
    paddingVertical: 10,
  },
  bannerText: {
    flex: 1,
    fontSize: 12.5,
    lineHeight: 17,
    fontWeight: '600',
  },
  loadingRow: {
    flexDirection: 'row',
    alignItems: 'center',
    gap: 9,
    borderWidth: 1,
    borderRadius: 14,
    paddingHorizontal: 13,
    paddingVertical: 11,
  },
  loadingRowText: {
    fontSize: 13,
    fontWeight: '600',
  },
  card: {
    borderWidth: 1,
    borderRadius: 20,
    padding: 14,
    gap: 10,
  },
  cardHead: {
    flexDirection: 'row',
    alignItems: 'center',
    justifyContent: 'space-between',
  },
  cardLabel: {
    fontSize: 11.5,
    fontWeight: '700',
    textTransform: 'uppercase',
    letterSpacing: 0.55,
  },
  pastePill: {
    flexDirection: 'row',
    alignItems: 'center',
    gap: 4,
  },
  pasteText: {
    fontSize: 12.5,
    fontWeight: '700',
  },
  input: {
    borderWidth: 1,
    borderRadius: 13,
    paddingHorizontal: 13,
    paddingVertical: 12,
    fontSize: 15,
  },
  primaryBtn: {
    flexDirection: 'row',
    alignItems: 'center',
    justifyContent: 'center',
    gap: 8,
    borderRadius: 999,
    paddingVertical: 13,
    paddingHorizontal: 18,
  },
  primaryBtnText: {
    color: '#FFFFFF',
    fontSize: 15,
    fontWeight: '700',
  },
  secondaryBtn: {
    alignItems: 'center',
    justifyContent: 'center',
    borderWidth: 1,
    borderRadius: 999,
    paddingVertical: 13,
  },
  secondaryBtnText: {
    fontSize: 15,
    fontWeight: '700',
  },
  dashboardLinkBtn: {
    flexDirection: 'row',
    alignItems: 'center',
    justifyContent: 'center',
    gap: 5,
    paddingVertical: 4,
  },
  dashboardLinkText: {
    fontSize: 12.5,
    fontWeight: '600',
  },
  infoCard: {
    flexDirection: 'row',
    alignItems: 'flex-start',
    gap: 8,
    borderWidth: 1,
    borderRadius: 15,
    paddingHorizontal: 12,
    paddingVertical: 10,
  },
  infoText: {
    flex: 1,
    fontSize: 12,
    lineHeight: 17,
  },
  pendingHead: {
    flexDirection: 'row',
    alignItems: 'center',
    gap: 10,
  },
  pendingIcon: {
    width: 44,
    height: 44,
    borderRadius: 14,
    alignItems: 'center',
    justifyContent: 'center',
  },
  pendingName: {
    fontSize: 15.5,
    fontWeight: '700',
  },
  pendingSub: {
    fontSize: 12,
    marginTop: 2,
  },
  codeBadge: {
    borderRadius: 8,
    paddingHorizontal: 8,
    paddingVertical: 5,
  },
  codeBadgeText: {
    fontSize: 11.5,
    fontWeight: '700',
    fontFamily: 'monospace',
  },
  detailRows: {
    gap: 7,
    marginTop: 2,
  },
  detailRow: {
    flexDirection: 'row',
    alignItems: 'center',
    justifyContent: 'space-between',
    gap: 10,
  },
  detailKey: {
    fontSize: 11.5,
    fontWeight: '700',
  },
  detailValue: {
    flex: 1,
    fontSize: 12.5,
    textAlign: 'right',
  },
  mono: {
    fontFamily: 'monospace',
  },
  useDifferentText: {
    fontSize: 12.5,
    fontWeight: '600',
    textAlign: 'center',
    paddingVertical: 4,
  },
  resultCard: {
    alignItems: 'center',
    borderWidth: 1,
    borderRadius: 20,
    padding: 18,
    gap: 10,
  },
  resultTitle: {
    fontSize: 18,
    fontWeight: '700',
  },
  resultSub: {
    fontSize: 13.5,
    lineHeight: 19,
    textAlign: 'center',
  },
});
